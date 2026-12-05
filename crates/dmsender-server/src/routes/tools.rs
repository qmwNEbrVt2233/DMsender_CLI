use axum::Json;
use axum::Router;
use axum::extract::{Multipart, Query, State};
use axum::routing::{get, post};
use dmsender_core::validate::{validate_bvid, validate_cid};
use dmsender_core::{AdvPermissionResult, DanmakuTask, VideoInfo, parse_danmaku_xml};
use serde::{Deserialize, Serialize};

use crate::auth::AuthUser;
use crate::db::BiliAccountRow;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/parse-xml", post(parse_xml_json))
        .route("/parse-xml/upload", post(parse_xml_upload))
        .route("/video", get(query_video))
        .route("/adv-permission", post(check_adv_permission))
}

fn default_remove_modes() -> Vec<u8> {
    vec![8, 9]
}

fn default_preview_limit() -> usize {
    50
}

#[derive(Debug, Deserialize)]
pub struct ParseXmlRequest {
    pub xml_content: String,
    #[serde(default)]
    pub rigor: bool,
    #[serde(default)]
    pub time_offset_ms: Option<i64>,
    #[serde(default = "default_remove_modes")]
    pub remove_modes: Vec<u8>,
    #[serde(default = "default_preview_limit")]
    pub preview_limit: usize,
}

#[derive(Debug, Serialize)]
pub struct ParseXmlPreviewResponse {
    pub total_count: usize,
    pub has_mode7: bool,
    pub removed_modes: Vec<(u8, usize)>,
    pub rigor_removed_count: usize,
    pub preview_items: Vec<DanmakuTask>,
}

fn run_parse_preview(
    xml_content: &str,
    max_bytes: usize,
    rigor: bool,
    time_offset_ms: Option<i64>,
    remove_modes: &[u8],
    preview_limit: usize,
) -> ApiResult<ParseXmlPreviewResponse> {
    if xml_content.len() > max_bytes {
        return Err(ApiError::invalid_input(format!(
            "XML 内容体积 ({} 字节) 超出上限 ({max_bytes} 字节)",
            xml_content.len()
        )));
    }
    let parsed = parse_danmaku_xml(xml_content, rigor, time_offset_ms, remove_modes)?;
    let total_count = parsed.tasks.len();
    let limit = preview_limit.min(500);
    let preview_items = parsed.tasks.into_iter().take(limit).collect();

    Ok(ParseXmlPreviewResponse {
        total_count,
        has_mode7: parsed.has_mode7,
        removed_modes: parsed.removed_modes,
        rigor_removed_count: parsed.rigor_removed_count,
        preview_items,
    })
}

async fn parse_xml_json(
    State(state): State<AppState>,
    _auth: AuthUser,
    Json(req): Json<ParseXmlRequest>,
) -> ApiResult<Json<ParseXmlPreviewResponse>> {
    let resp = run_parse_preview(
        &req.xml_content,
        state.config.max_xml_bytes,
        req.rigor,
        req.time_offset_ms,
        &req.remove_modes,
        req.preview_limit,
    )?;
    Ok(Json(resp))
}

async fn parse_xml_upload(
    State(state): State<AppState>,
    _auth: AuthUser,
    mut multipart: Multipart,
) -> ApiResult<Json<ParseXmlPreviewResponse>> {
    let mut xml_content: Option<String> = None;
    let mut rigor = false;
    let mut time_offset_ms: Option<i64> = None;
    let mut remove_modes = default_remove_modes();
    let mut preview_limit = default_preview_limit();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::invalid_input(format!("解析表单上传失败: {e}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "file" | "xml" => {
                let bytes = field
                    .bytes()
                    .await
                    .map_err(|e| ApiError::invalid_input(format!("读取上传文件失败: {e}")))?;
                if bytes.len() > state.config.max_xml_bytes {
                    return Err(ApiError::invalid_input(format!(
                        "上传 XML 文件体积超出上限 ({} 字节)",
                        state.config.max_xml_bytes
                    )));
                }
                let text = String::from_utf8(bytes.to_vec())
                    .map_err(|_| ApiError::invalid_input("上传的 XML 文件必须是有效 UTF-8 编码"))?;
                xml_content = Some(text);
            }
            "rigor" => {
                let val = field.text().await.unwrap_or_default();
                rigor = matches!(
                    val.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes"
                );
            }
            "time_offset_ms" => {
                let val = field.text().await.unwrap_or_default();
                if !val.trim().is_empty() {
                    time_offset_ms = dmsender_core::validate::parse_timeoffset(Some(&val))?;
                }
            }
            "remove_modes" => {
                let val = field.text().await.unwrap_or_default();
                let trimmed = val.trim();
                if trimmed.is_empty() {
                    remove_modes = Vec::new();
                } else if trimmed.starts_with("mode=") {
                    remove_modes =
                        dmsender_core::validate::parse_remove_modes(Some(Some(trimmed)))?;
                } else {
                    remove_modes = trimmed
                        .split(',')
                        .map(|s| {
                            s.trim().parse::<u8>().map_err(|_| {
                                ApiError::invalid_input(format!("无效的 remove_modes 项: {s}"))
                            })
                        })
                        .collect::<ApiResult<Vec<u8>>>()?;
                }
            }
            "preview_limit" => {
                let val = field.text().await.unwrap_or_default();
                if let Ok(n) = val.trim().parse::<usize>() {
                    preview_limit = n;
                }
            }
            _ => {}
        }
    }

    let xml_content =
        xml_content.ok_or_else(|| ApiError::invalid_input("缺少上传文件字段 file"))?;
    let resp = run_parse_preview(
        &xml_content,
        state.config.max_xml_bytes,
        rigor,
        time_offset_ms,
        &remove_modes,
        preview_limit,
    )?;
    Ok(Json(resp))
}

#[derive(Debug, Deserialize)]
pub struct QueryVideoParams {
    pub bvid: String,
    pub account_id: Option<String>,
}

async fn query_video(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(params): Query<QueryVideoParams>,
) -> ApiResult<Json<VideoInfo>> {
    let bvid = validate_bvid(&params.bvid)?;
    let sessdata = match params.account_id {
        Some(ref acc_id) if !acc_id.trim().is_empty() => {
            let row: BiliAccountRow =
                sqlx::query_as("SELECT * FROM bili_accounts WHERE id = ?1 AND owner_id = ?2")
                    .bind(acc_id.trim())
                    .bind(&auth.user_id)
                    .fetch_optional(&state.db)
                    .await?
                    .ok_or_else(|| ApiError::not_found("指定的账号不存在"))?;
            let creds = state.crypto.decrypt_credentials(&row.credentials_enc)?;
            Some(creds.sessdata)
        }
        _ => None,
    };

    let info = state
        .bili
        .query_video_info(&bvid, sessdata.as_deref())
        .await?;
    Ok(Json(info))
}

#[derive(Debug, Deserialize)]
pub struct AdvPermissionRequest {
    pub account_id: String,
    pub cid: u64,
}

async fn check_adv_permission(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<AdvPermissionRequest>,
) -> ApiResult<Json<AdvPermissionResult>> {
    let cid = validate_cid(req.cid)?;
    let row: BiliAccountRow =
        sqlx::query_as("SELECT * FROM bili_accounts WHERE id = ?1 AND owner_id = ?2")
            .bind(&req.account_id)
            .bind(&auth.user_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or_else(|| ApiError::not_found("指定的账号不存在"))?;

    let creds = state.crypto.decrypt_credentials(&row.credentials_enc)?;
    let result = state.bili.check_advanced_permission(&creds, cid).await;
    Ok(Json(result))
}
