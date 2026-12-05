use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, HeaderName, HeaderValue};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use dmsender_core::model::unix_timestamp_secs;
use dmsender_core::validate::{
    validate_bvid, validate_cid, validate_danmaku_patch, validate_page, validate_pool,
};
use dmsender_core::{
    AutoRetry, DanmakuPatch, DanmakuStatus, DanmakuTask, EngineState, InteractionMode,
    InteractionReply, SendFrom, SendOptions, StopReason, VideoTarget, parse_danmaku_xml,
};
use futures_util::stream::{self, Stream, StreamExt};
use serde::{Deserialize, Serialize};
use tokio_stream::wrappers::BroadcastStream;
use uuid::Uuid;

use crate::auth::{AuthUser, SseAuthUser};
use crate::db::{BiliAccountRow, TaskItemRow, TaskRow, status_state_label};
use crate::error::{ApiError, ApiResult};
use crate::jobs::{JobRuntimeSnapshot, SseInitialSnapshot};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_tasks).post(create_task))
        .route(
            "/{id}",
            get(get_task).patch(update_task).delete(delete_task),
        )
        .route("/{id}/items", get(list_task_items))
        .route("/{id}/items/{item_id}", patch(update_task_item))
        .route("/{id}/start", post(start_task))
        .route("/{id}/pause", post(pause_task))
        .route("/{id}/resume", post(resume_task))
        .route("/{id}/stop", post(stop_task))
        .route("/{id}/interval", patch(update_task_interval))
        .route("/{id}/action", post(submit_task_action))
        .route("/{id}/events", get(task_events_sse))
}

fn default_remove_modes() -> Vec<u8> {
    vec![8, 9]
}

#[derive(Debug, Serialize)]
pub struct TaskView {
    pub id: String,
    pub account_id: String,
    pub bvid: String,
    pub cid: u64,
    pub title: String,
    pub pool: u8,
    pub total_count: usize,
    pub sent_count: u64,
    pub skipped_count: u64,
    pub failed_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_progress_id: Option<u64>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_stop_reason: Option<StopReason>,
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<JobRuntimeSnapshot>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl TaskView {
    fn from_row(row: TaskRow, runtime: Option<JobRuntimeSnapshot>) -> Self {
        let last_stop_reason = row
            .last_stop_reason
            .as_deref()
            .and_then(|s| serde_json::from_str::<StopReason>(s).ok());
        let active = runtime.is_some();
        Self {
            id: row.id,
            account_id: row.account_id,
            bvid: row.bvid,
            cid: row.cid as u64,
            title: row.title,
            pool: row.pool as u8,
            total_count: row.total_count as usize,
            sent_count: row.sent_count as u64,
            skipped_count: row.skipped_count as u64,
            failed_count: row.failed_count as u64,
            last_progress_id: row.last_progress_id.map(|v| v as u64),
            status: row.status,
            last_stop_reason,
            active,
            runtime,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateTaskRequest {
    pub account_id: String,
    pub video: VideoTarget,
    pub pool: u8,
    #[serde(default)]
    pub title: Option<String>,
    pub xml_content: String,
    #[serde(default)]
    pub rigor: bool,
    #[serde(default)]
    pub time_offset_ms: Option<i64>,
    #[serde(default = "default_remove_modes")]
    pub remove_modes: Vec<u8>,
}

#[derive(Debug, Serialize)]
pub struct CreateTaskResponse {
    pub task: TaskView,
    pub has_mode7: bool,
    pub removed_modes: Vec<(u8, usize)>,
    pub rigor_removed_count: usize,
}

#[derive(Debug, Deserialize)]
pub struct UpdateTaskRequest {
    pub account_id: Option<String>,
    pub pool: Option<u8>,
    pub title: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ListItemsQuery {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub offset: Option<i64>,
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct TaskItemsPage {
    pub total: i64,
    pub offset: i64,
    pub limit: i64,
    pub items: Vec<DanmakuTask>,
}

#[derive(Debug, Deserialize, Default)]
pub struct StartTaskRequest {
    #[serde(default)]
    pub mode: Option<InteractionMode>,
    #[serde(default)]
    pub interval_ms: Option<u64>,
    #[serde(default)]
    pub send_from: Option<SendFrom>,
    #[serde(default)]
    pub retry_interval_ms: Option<u64>,
    #[serde(default)]
    pub auto_retry: Option<AutoRetry>,
    /// 自定义挂起超时时间（毫秒）；未指定时使用服务端默认值；传 `disable_action_timeout: true` 可无限等待
    #[serde(default)]
    pub action_timeout_ms: Option<u64>,
    #[serde(default)]
    pub disable_action_timeout: bool,
}

#[derive(Debug, Deserialize)]
pub struct UpdateIntervalRequest {
    pub interval_ms: u64,
}

#[derive(Debug, Deserialize)]
pub struct SubmitActionRequest {
    pub request_id: u64,
    pub reply: InteractionReply,
}

async fn load_owned_task(state: &AppState, task_id: &str, owner_id: &str) -> ApiResult<TaskRow> {
    sqlx::query_as("SELECT * FROM tasks WHERE id = ?1 AND owner_id = ?2")
        .bind(task_id)
        .bind(owner_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| ApiError::not_found("任务不存在"))
}

async fn list_tasks(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<Json<Vec<TaskView>>> {
    let rows: Vec<TaskRow> =
        sqlx::query_as("SELECT * FROM tasks WHERE owner_id = ?1 ORDER BY created_at DESC")
            .bind(&auth.user_id)
            .fetch_all(&state.db)
            .await?;

    let mut views = Vec::with_capacity(rows.len());
    for row in rows {
        let rt = state
            .jobs
            .get_runtime_snapshot(&row.id, &auth.user_id)
            .await;
        views.push(TaskView::from_row(row, rt));
    }
    Ok(Json(views))
}

async fn create_task(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateTaskRequest>,
) -> ApiResult<(StatusCode, Json<CreateTaskResponse>)> {
    let pool = validate_pool(req.pool)?;
    if req.xml_content.len() > state.config.max_xml_bytes {
        return Err(ApiError::invalid_input(format!(
            "XML 内容体积 ({} 字节) 超出上限 ({} 字节)",
            req.xml_content.len(),
            state.config.max_xml_bytes
        )));
    }

    // 校验用户拥有目标 B 站账号
    let account: BiliAccountRow =
        sqlx::query_as("SELECT * FROM bili_accounts WHERE id = ?1 AND owner_id = ?2")
            .bind(&req.account_id)
            .bind(&auth.user_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(|| ApiError::not_found("指定的 B 站账号不存在"))?;

    // 先解析 XML，若格式非法无需访问外部接口
    let parsed = parse_danmaku_xml(
        &req.xml_content,
        req.rigor,
        req.time_offset_ms,
        &req.remove_modes,
    )?;

    let (bvid, cid, resolved_title) = match req.video {
        VideoTarget::BvidPage { bvid, page } => {
            let bvid = validate_bvid(&bvid)?;
            let page = validate_page(page)?;
            let creds = state.crypto.decrypt_credentials(&account.credentials_enc)?;
            let (page_info, video_title) = state
                .bili
                .get_page_info(&bvid, page, Some(&creds.sessdata))
                .await?;
            let title = if page_info.part.trim().is_empty() {
                video_title
            } else {
                page_info.part
            };
            (bvid, page_info.cid, title)
        }
        VideoTarget::Cid { cid } => {
            let cid = validate_cid(cid)?;
            (String::new(), cid, format!("CID {cid}"))
        }
    };

    let title = req
        .title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or(resolved_title);

    let task_id = Uuid::new_v4().to_string();
    let now = unix_timestamp_secs() as i64;
    let total_count = parsed.tasks.len() as i64;

    let mut tx = state.db.begin().await?;

    sqlx::query(
        r#"
        INSERT INTO tasks (
            id, owner_id, account_id, bvid, cid, title, pool,
            total_count, sent_count, skipped_count, failed_count,
            last_progress_id, status, last_stop_reason, created_at, updated_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, 0, 0, NULL, 'idle', NULL, ?9, ?10)
        "#,
    )
    .bind(&task_id)
    .bind(&auth.user_id)
    .bind(&account.id)
    .bind(&bvid)
    .bind(cid as i64)
    .bind(&title)
    .bind(i64::from(pool))
    .bind(total_count)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    let pending_json = serde_json::to_string(&DanmakuStatus::Pending)
        .map_err(|e| ApiError::internal(format!("序列化初始状态失败: {e}")))?;

    for item in &parsed.tasks {
        sqlx::query(
            r#"
            INSERT INTO task_items (
                task_id, item_id, mode, msg, progress, color, fontsize, status_state, status_json
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            "#,
        )
        .bind(&task_id)
        .bind(item.id as i64)
        .bind(i64::from(item.mode))
        .bind(&item.msg)
        .bind(item.progress as i64)
        .bind(i64::from(item.color))
        .bind(i64::from(item.fontsize))
        .bind(status_state_label(&item.status))
        .bind(&pending_json)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;

    let task = TaskView {
        id: task_id,
        account_id: account.id,
        bvid,
        cid,
        title,
        pool,
        total_count: total_count as usize,
        sent_count: 0,
        skipped_count: 0,
        failed_count: 0,
        last_progress_id: None,
        status: "idle".to_string(),
        last_stop_reason: None,
        active: false,
        runtime: None,
        created_at: now,
        updated_at: now,
    };

    Ok((
        StatusCode::CREATED,
        Json(CreateTaskResponse {
            task,
            has_mode7: parsed.has_mode7,
            removed_modes: parsed.removed_modes,
            rigor_removed_count: parsed.rigor_removed_count,
        }),
    ))
}

async fn get_task(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<TaskView>> {
    let row = load_owned_task(&state, &id, &auth.user_id).await?;
    let rt = state
        .jobs
        .get_runtime_snapshot(&row.id, &auth.user_id)
        .await;
    Ok(Json(TaskView::from_row(row, rt)))
}

async fn update_task(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateTaskRequest>,
) -> ApiResult<Json<TaskView>> {
    if state.jobs.is_task_active(&id).await {
        return Err(ApiError::conflict(
            "任务正在运行中，请先停止后再修改任务配置",
        ));
    }

    let existing = load_owned_task(&state, &id, &auth.user_id).await?;

    let new_account_id = match req.account_id {
        Some(acc_id) => {
            let exists: Option<(String,)> =
                sqlx::query_as("SELECT id FROM bili_accounts WHERE id = ?1 AND owner_id = ?2")
                    .bind(&acc_id)
                    .bind(&auth.user_id)
                    .fetch_optional(&state.db)
                    .await?;
            if exists.is_none() {
                return Err(ApiError::not_found("目标 B 站账号不存在"));
            }
            acc_id
        }
        None => existing.account_id.clone(),
    };

    let new_pool = match req.pool {
        Some(p) => validate_pool(p)?,
        None => existing.pool as u8,
    };

    let new_title = match req.title {
        Some(t) => {
            let t = t.trim().to_string();
            if t.is_empty() || t.chars().count() > 200 {
                return Err(ApiError::invalid_input("任务标题长度需在 1~200 个字符之间"));
            }
            t
        }
        None => existing.title.clone(),
    };

    let now = unix_timestamp_secs() as i64;
    sqlx::query(
        r#"
        UPDATE tasks
        SET account_id = ?1, pool = ?2, title = ?3, updated_at = ?4
        WHERE id = ?5 AND owner_id = ?6
        "#,
    )
    .bind(&new_account_id)
    .bind(i64::from(new_pool))
    .bind(&new_title)
    .bind(now)
    .bind(&id)
    .bind(&auth.user_id)
    .execute(&state.db)
    .await?;

    let updated = load_owned_task(&state, &id, &auth.user_id).await?;
    Ok(Json(TaskView::from_row(updated, None)))
}

async fn delete_task(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    if state.jobs.is_task_active(&id).await {
        return Err(ApiError::conflict("任务正在运行中，请先停止后再删除"));
    }

    let res = sqlx::query("DELETE FROM tasks WHERE id = ?1 AND owner_id = ?2")
        .bind(&id)
        .bind(&auth.user_id)
        .execute(&state.db)
        .await?;

    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("任务不存在"));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn list_task_items(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
    Query(q): Query<ListItemsQuery>,
) -> ApiResult<Json<TaskItemsPage>> {
    let _task = load_owned_task(&state, &id, &auth.user_id).await?;

    let offset = q.offset.unwrap_or(0).max(0);
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let status_filter = q
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));

    if let Some(st) = status_filter
        && !matches!(st, "pending" | "sent" | "skipped" | "failed")
    {
        return Err(ApiError::invalid_input(
            "status 参数仅支持 all / pending / sent / skipped / failed",
        ));
    }

    let (total, rows): ((i64,), Vec<TaskItemRow>) = match status_filter {
        Some(st) => {
            let total = sqlx::query_as(
                "SELECT COUNT(*) FROM task_items WHERE task_id = ?1 AND status_state = ?2",
            )
            .bind(&id)
            .bind(st)
            .fetch_one(&state.db)
            .await?;

            let rows = sqlx::query_as(
                r#"
                SELECT item_id, mode, msg, progress, color, fontsize, status_json
                FROM task_items
                WHERE task_id = ?1 AND status_state = ?2
                ORDER BY item_id ASC
                LIMIT ?3 OFFSET ?4
                "#,
            )
            .bind(&id)
            .bind(st)
            .bind(limit)
            .bind(offset)
            .fetch_all(&state.db)
            .await?;
            (total, rows)
        }
        None => {
            let total = sqlx::query_as("SELECT COUNT(*) FROM task_items WHERE task_id = ?1")
                .bind(&id)
                .fetch_one(&state.db)
                .await?;

            let rows = sqlx::query_as(
                r#"
                SELECT item_id, mode, msg, progress, color, fontsize, status_json
                FROM task_items
                WHERE task_id = ?1
                ORDER BY item_id ASC
                LIMIT ?2 OFFSET ?3
                "#,
            )
            .bind(&id)
            .bind(limit)
            .bind(offset)
            .fetch_all(&state.db)
            .await?;
            (total, rows)
        }
    };

    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        items.push(row.into_danmaku()?);
    }

    Ok(Json(TaskItemsPage {
        total: total.0,
        offset,
        limit,
        items,
    }))
}

async fn update_task_item(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((id, item_id)): Path<(String, u64)>,
    Json(patch): Json<DanmakuPatch>,
) -> ApiResult<Json<DanmakuTask>> {
    if state.jobs.is_task_active(&id).await {
        return Err(ApiError::conflict(
            "任务正在运行中，若需修改当前卡住弹幕请使用 /action 接口，或先停止任务",
        ));
    }

    let _task = load_owned_task(&state, &id, &auth.user_id).await?;
    validate_danmaku_patch(&patch)?;

    let res = sqlx::query(
        r#"
        UPDATE task_items
        SET mode = ?1, msg = ?2, progress = ?3, color = ?4, fontsize = ?5
        WHERE task_id = ?6 AND item_id = ?7
        "#,
    )
    .bind(i64::from(patch.mode))
    .bind(&patch.msg)
    .bind(patch.progress as i64)
    .bind(i64::from(patch.color))
    .bind(i64::from(patch.fontsize))
    .bind(&id)
    .bind(item_id as i64)
    .execute(&state.db)
    .await?;

    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("弹幕条目不存在"));
    }

    let row: TaskItemRow = sqlx::query_as(
        r#"
        SELECT item_id, mode, msg, progress, color, fontsize, status_json
        FROM task_items
        WHERE task_id = ?1 AND item_id = ?2
        "#,
    )
    .bind(&id)
    .bind(item_id as i64)
    .fetch_one(&state.db)
    .await?;

    Ok(Json(row.into_danmaku()?))
}

async fn start_task(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
    body: Option<Json<StartTaskRequest>>,
) -> ApiResult<(StatusCode, Json<JobRuntimeSnapshot>)> {
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let task = load_owned_task(&state, &id, &auth.user_id).await?;
    validate_pool(task.pool as u8)?;

    let account: BiliAccountRow =
        sqlx::query_as("SELECT * FROM bili_accounts WHERE id = ?1 AND owner_id = ?2")
            .bind(&task.account_id)
            .bind(&auth.user_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(|| ApiError::not_found("任务关联的 B 站账号不存在"))?;

    if let Some(AutoRetry::Finite { attempts: 0 }) = req.auto_retry {
        return Err(ApiError::invalid_input("auto_retry.attempts 必须大于 0"));
    }
    if let Some(SendFrom::Id { id: 0 }) = req.send_from {
        return Err(ApiError::invalid_input("send_from.id 必须大于 0"));
    }

    let action_timeout_ms = if req.disable_action_timeout {
        None
    } else {
        Some(
            req.action_timeout_ms
                .unwrap_or(state.config.default_action_timeout_ms),
        )
    };

    let options = SendOptions {
        mode: req.mode.unwrap_or(InteractionMode::Interactive),
        interval_ms: req.interval_ms.unwrap_or(10_000),
        send_from: req.send_from,
        retry_interval_ms: req.retry_interval_ms.unwrap_or(10_000),
        auto_retry: req.auto_retry.unwrap_or_default(),
        action_timeout_ms,
    };

    let snapshot = state
        .jobs
        .start_job(
            state.db.clone(),
            state.crypto.clone(),
            state.gateway.clone(),
            task.id,
            auth.user_id,
            account.id,
            account.bili_mid,
            options,
        )
        .await?;

    Ok((StatusCode::ACCEPTED, Json(snapshot)))
}

async fn pause_task(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let _ = load_owned_task(&state, &id, &auth.user_id).await?;
    state.jobs.pause_job(&id, &auth.user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn resume_task(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let _ = load_owned_task(&state, &id, &auth.user_id).await?;
    state.jobs.resume_job(&id, &auth.user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn stop_task(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let _ = load_owned_task(&state, &id, &auth.user_id).await?;
    state.jobs.stop_job(&id, &auth.user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn update_task_interval(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateIntervalRequest>,
) -> ApiResult<StatusCode> {
    let _ = load_owned_task(&state, &id, &auth.user_id).await?;
    state
        .jobs
        .update_interval(&id, &auth.user_id, req.interval_ms)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn submit_task_action(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<SubmitActionRequest>,
) -> ApiResult<StatusCode> {
    let _ = load_owned_task(&state, &id, &auth.user_id).await?;
    state
        .jobs
        .submit_action(&id, &auth.user_id, req.request_id, req.reply)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn task_events_sse(
    State(state): State<AppState>,
    auth: SseAuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let row = load_owned_task(&state, &id, &auth.user_id).await?;

    let stream: std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>> =
        if let Some((initial, rx)) = state.jobs.subscribe(&id, &auth.user_id).await {
            let initial_seq = initial.runtime.last_seq;
            let initial_json = serde_json::to_string(&initial).unwrap_or_else(|_| "{}".to_string());
            let first = stream::once(async move {
                Ok::<Event, Infallible>(Event::default().event("snapshot").data(initial_json))
            });

            let live = BroadcastStream::new(rx).filter_map(move |item| async move {
                match item {
                    Ok(env) if env.seq > initial_seq => {
                        let data = serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_string());
                        Some(Ok::<Event, Infallible>(
                            Event::default()
                                .id(env.seq.to_string())
                                .event("send_event")
                                .data(data),
                        ))
                    }
                    _ => None,
                }
            });

            Box::pin(first.chain(live))
        } else {
            let db_state = match row.status.as_str() {
                "completed" => EngineState::Finished,
                "stopped" | "interrupted" => EngineState::Stopped,
                _ => EngineState::Idle,
            };
            let initial = SseInitialSnapshot {
                active: false,
                runtime: JobRuntimeSnapshot {
                    task_id: row.id,
                    account_id: row.account_id,
                    state: db_state,
                    total: row.total_count as usize,
                    sent: row.sent_count as u64,
                    skipped: row.skipped_count as u64,
                    failed: row.failed_count as u64,
                    interval_ms: 0,
                    current_item_id: row.last_progress_id.map(|v| v as u64),
                    pending_prompt: None,
                    last_summary: None,
                    last_seq: 0,
                },
                recent_events: Vec::new(),
            };
            let initial_json = serde_json::to_string(&initial).unwrap_or_else(|_| "{}".to_string());
            Box::pin(stream::once(async move {
                Ok::<Event, Infallible>(Event::default().event("snapshot").data(initial_json))
            }))
        };

    let sse = Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    );

    Ok((
        [
            (CACHE_CONTROL, HeaderValue::from_static("no-cache")),
            (
                HeaderName::from_static("x-accel-buffering"),
                HeaderValue::from_static("no"),
            ),
        ],
        sse,
    )
        .into_response())
}
