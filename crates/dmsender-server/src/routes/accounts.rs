use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use dmsender_core::model::unix_timestamp_secs;
use dmsender_core::validate::validate_credentials;
use dmsender_core::{AccountProfile, Credentials};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::crypto::CryptoService;
use crate::db::BiliAccountRow;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list_accounts).post(create_account))
        .route(
            "/{id}",
            get(get_account)
                .patch(update_account)
                .delete(delete_account),
        )
        .route("/{id}/verify", post(verify_account))
}

/// 面向前端的账号脱敏视图（永不返回明文 SESSDATA / bili_jct）
#[derive(Debug, Serialize)]
pub struct AccountView {
    pub id: String,
    pub label: String,
    pub sessdata_hint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bili_mid: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bili_uname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bili_face: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bili_vip_status: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_verified_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub busy_task_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl AccountView {
    fn from_row(row: BiliAccountRow, busy_task_id: Option<String>) -> Self {
        Self {
            id: row.id,
            label: row.label,
            sessdata_hint: row.sessdata_hint,
            bili_mid: row.bili_mid,
            bili_uname: row.bili_uname,
            bili_face: row.bili_face,
            bili_vip_status: row.bili_vip_status,
            last_verified_at: row.last_verified_at,
            busy_task_id,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateAccountRequest {
    pub label: String,
    pub sessdata: String,
    pub csrf: String,
    /// 是否在添加时立即请求 B 站接口校验凭据并拉取昵称/UID
    #[serde(default)]
    pub verify: bool,
}

#[derive(Debug, Deserialize)]
pub struct UpdateAccountRequest {
    pub label: Option<String>,
    pub sessdata: Option<String>,
    pub csrf: Option<String>,
    #[serde(default)]
    pub verify: bool,
}

#[derive(Debug, Serialize)]
pub struct VerifyAccountResponse {
    pub account: AccountView,
    pub profile: AccountProfile,
}

fn validate_label(raw: &str) -> ApiResult<String> {
    let s = raw.trim();
    if s.is_empty() || s.chars().count() > 64 {
        return Err(ApiError::invalid_input(
            "账号备注名称长度需在 1~64 个字符之间",
        ));
    }
    Ok(s.to_string())
}

async fn list_accounts(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<Json<Vec<AccountView>>> {
    let rows: Vec<BiliAccountRow> =
        sqlx::query_as("SELECT * FROM bili_accounts WHERE owner_id = ?1 ORDER BY created_at DESC")
            .bind(&auth.user_id)
            .fetch_all(&state.db)
            .await?;

    let mut views = Vec::with_capacity(rows.len());
    for row in rows {
        let busy = state.jobs.account_busy_task(&row.id).await;
        views.push(AccountView::from_row(row, busy));
    }
    Ok(Json(views))
}

async fn get_account(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<AccountView>> {
    let row: BiliAccountRow =
        sqlx::query_as("SELECT * FROM bili_accounts WHERE id = ?1 AND owner_id = ?2")
            .bind(&id)
            .bind(&auth.user_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(|| ApiError::not_found("账号不存在"))?;

    let busy = state.jobs.account_busy_task(&row.id).await;
    Ok(Json(AccountView::from_row(row, busy)))
}

async fn create_account(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateAccountRequest>,
) -> ApiResult<(StatusCode, Json<AccountView>)> {
    let label = validate_label(&req.label)?;
    let creds = Credentials::new(req.sessdata.trim(), req.csrf.trim());
    validate_credentials(&creds)?;

    let verified_profile = if req.verify {
        Some(state.bili.verify_credentials(&creds).await?)
    } else {
        None
    };

    let encrypted = state.crypto.encrypt_credentials(&creds)?;
    let hint = CryptoService::mask_sessdata(&creds.sessdata);
    let account_id = Uuid::new_v4().to_string();
    let now = unix_timestamp_secs() as i64;

    let (mid, uname, face, vip_status, last_verified_at) = match verified_profile {
        Some(p) => (
            Some(p.mid as i64),
            Some(p.uname),
            Some(p.face),
            Some(i64::from(p.vip_status)),
            Some(now),
        ),
        None => (None, None, None, None, None),
    };

    sqlx::query(
        r#"
        INSERT INTO bili_accounts (
            id, owner_id, label, credentials_enc, sessdata_hint,
            bili_mid, bili_uname, bili_face, bili_vip_status, last_verified_at,
            created_at, updated_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
        "#,
    )
    .bind(&account_id)
    .bind(&auth.user_id)
    .bind(&label)
    .bind(&encrypted)
    .bind(&hint)
    .bind(mid)
    .bind(&uname)
    .bind(&face)
    .bind(vip_status)
    .bind(last_verified_at)
    .bind(now)
    .bind(now)
    .execute(&state.db)
    .await?;

    let view = AccountView {
        id: account_id,
        label,
        sessdata_hint: hint,
        bili_mid: mid,
        bili_uname: uname,
        bili_face: face,
        bili_vip_status: vip_status,
        last_verified_at,
        busy_task_id: None,
        created_at: now,
        updated_at: now,
    };

    Ok((StatusCode::CREATED, Json(view)))
}

async fn update_account(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<UpdateAccountRequest>,
) -> ApiResult<Json<AccountView>> {
    let existing: BiliAccountRow =
        sqlx::query_as("SELECT * FROM bili_accounts WHERE id = ?1 AND owner_id = ?2")
            .bind(&id)
            .bind(&auth.user_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(|| ApiError::not_found("账号不存在"))?;

    let new_label = match req.label {
        Some(ref l) => validate_label(l)?,
        None => existing.label.clone(),
    };

    let creds_changed = req.sessdata.is_some() || req.csrf.is_some();
    let (new_enc, new_hint, new_creds_opt) = if creds_changed {
        let mut current = state
            .crypto
            .decrypt_credentials(&existing.credentials_enc)?;
        if let Some(s) = req.sessdata {
            current.sessdata = s.trim().to_string();
        }
        if let Some(c) = req.csrf {
            current.csrf = c.trim().to_string();
        }
        validate_credentials(&current)?;
        let enc = state.crypto.encrypt_credentials(&current)?;
        let hint = CryptoService::mask_sessdata(&current.sessdata);
        (enc, hint, Some(current))
    } else {
        (
            existing.credentials_enc.clone(),
            existing.sessdata_hint.clone(),
            None,
        )
    };

    let now = unix_timestamp_secs() as i64;
    let (mid, uname, face, vip_status, last_verified_at) = if req.verify {
        let creds_to_verify = match new_creds_opt {
            Some(c) => c,
            None => state
                .crypto
                .decrypt_credentials(&existing.credentials_enc)?,
        };
        let p = state.bili.verify_credentials(&creds_to_verify).await?;
        (
            Some(p.mid as i64),
            Some(p.uname),
            Some(p.face),
            Some(i64::from(p.vip_status)),
            Some(now),
        )
    } else if creds_changed {
        (None, None, None, None, None)
    } else {
        (
            existing.bili_mid,
            existing.bili_uname,
            existing.bili_face,
            existing.bili_vip_status,
            existing.last_verified_at,
        )
    };

    sqlx::query(
        r#"
        UPDATE bili_accounts
        SET label = ?1,
            credentials_enc = ?2,
            sessdata_hint = ?3,
            bili_mid = ?4,
            bili_uname = ?5,
            bili_face = ?6,
            bili_vip_status = ?7,
            last_verified_at = ?8,
            updated_at = ?9
        WHERE id = ?10 AND owner_id = ?11
        "#,
    )
    .bind(&new_label)
    .bind(&new_enc)
    .bind(&new_hint)
    .bind(mid)
    .bind(&uname)
    .bind(&face)
    .bind(vip_status)
    .bind(last_verified_at)
    .bind(now)
    .bind(&id)
    .bind(&auth.user_id)
    .execute(&state.db)
    .await?;

    let busy = state.jobs.account_busy_task(&id).await;
    Ok(Json(AccountView {
        id,
        label: new_label,
        sessdata_hint: new_hint,
        bili_mid: mid,
        bili_uname: uname,
        bili_face: face,
        bili_vip_status: vip_status,
        last_verified_at,
        busy_task_id: busy,
        created_at: existing.created_at,
        updated_at: now,
    }))
}

async fn delete_account(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    if state.jobs.account_busy_task(&id).await.is_some() {
        return Err(ApiError::conflict("该账号正有运行中的发送任务，无法删除"));
    }

    let ref_count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM tasks WHERE account_id = ?1 AND owner_id = ?2")
            .bind(&id)
            .bind(&auth.user_id)
            .fetch_one(&state.db)
            .await?;

    if ref_count.0 > 0 {
        return Err(ApiError::conflict(format!(
            "仍有 {} 个任务关联此账号，请先删除对应任务或更换任务账号",
            ref_count.0
        )));
    }

    let res = sqlx::query("DELETE FROM bili_accounts WHERE id = ?1 AND owner_id = ?2")
        .bind(&id)
        .bind(&auth.user_id)
        .execute(&state.db)
        .await?;

    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("账号不存在"));
    }

    Ok(StatusCode::NO_CONTENT)
}

async fn verify_account(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<VerifyAccountResponse>> {
    let row: BiliAccountRow =
        sqlx::query_as("SELECT * FROM bili_accounts WHERE id = ?1 AND owner_id = ?2")
            .bind(&id)
            .bind(&auth.user_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(|| ApiError::not_found("账号不存在"))?;

    let creds = state.crypto.decrypt_credentials(&row.credentials_enc)?;
    let profile = state.bili.verify_credentials(&creds).await?;
    let now = unix_timestamp_secs() as i64;

    sqlx::query(
        r#"
        UPDATE bili_accounts
        SET bili_mid = ?1,
            bili_uname = ?2,
            bili_face = ?3,
            bili_vip_status = ?4,
            last_verified_at = ?5,
            updated_at = ?6
        WHERE id = ?7 AND owner_id = ?8
        "#,
    )
    .bind(profile.mid as i64)
    .bind(&profile.uname)
    .bind(&profile.face)
    .bind(i64::from(profile.vip_status))
    .bind(now)
    .bind(now)
    .bind(&id)
    .bind(&auth.user_id)
    .execute(&state.db)
    .await?;

    let busy = state.jobs.account_busy_task(&id).await;
    let account = AccountView {
        id,
        label: row.label,
        sessdata_hint: row.sessdata_hint,
        bili_mid: Some(profile.mid as i64),
        bili_uname: Some(profile.uname.clone()),
        bili_face: Some(profile.face.clone()),
        bili_vip_status: Some(i64::from(profile.vip_status)),
        last_verified_at: Some(now),
        busy_task_id: busy,
        created_at: row.created_at,
        updated_at: now,
    };

    Ok(Json(VerifyAccountResponse { account, profile }))
}
