use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use dmsender_core::model::unix_timestamp_secs;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::crypto::CryptoService;
use crate::db::UserRow;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/status", get(status))
        .route("/register", post(register))
        .route("/login", post(login))
        .route("/me", get(me))
        .route("/password", post(change_password))
}

#[derive(Debug, Serialize)]
pub struct AuthStatusResponse {
    pub initialized: bool,
    pub allow_registration: bool,
    pub can_register: bool,
}

#[derive(Debug, Deserialize)]
pub struct ChangePasswordPayload {
    pub current_password: String,
    pub new_password: String,
}

#[derive(Debug, Deserialize)]
pub struct AuthPayload {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct UserInfo {
    pub id: String,
    pub username: String,
    pub role: String,
    pub created_at: i64,
}

impl From<UserRow> for UserInfo {
    fn from(r: UserRow) -> Self {
        Self {
            id: r.id,
            username: r.username,
            role: r.role,
            created_at: r.created_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AuthResponse {
    pub token: String,
    pub expires_at: u64,
    pub user: UserInfo,
}

fn validate_username(raw: &str) -> ApiResult<String> {
    let u = raw.trim();
    if u.len() < 3 || u.len() > 32 {
        return Err(ApiError::invalid_input("用户名长度需在 3~32 个字符之间"));
    }
    if !u
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(ApiError::invalid_input(
            "用户名只能包含字母、数字、下划线或连字符",
        ));
    }
    Ok(u.to_string())
}

fn validate_password(raw: &str) -> ApiResult<()> {
    if raw.len() < 6 || raw.len() > 128 {
        return Err(ApiError::invalid_input("密码长度需在 6~128 个字符之间"));
    }
    Ok(())
}

async fn register(
    State(state): State<AppState>,
    Json(payload): Json<AuthPayload>,
) -> ApiResult<(StatusCode, Json<AuthResponse>)> {
    let username = validate_username(&payload.username)?;
    validate_password(&payload.password)?;

    let user_count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&state.db)
        .await?;

    if user_count.0 > 0 && !state.config.allow_registration {
        return Err(ApiError::forbidden("当前服务器已关闭新用户注册"));
    }

    let role = if user_count.0 == 0 { "admin" } else { "user" };
    let password = payload.password;
    let password_hash =
        tokio::task::spawn_blocking(move || CryptoService::hash_password(&password))
            .await
            .map_err(|_| ApiError::internal("密码处理线程异常"))??;

    let user_id = Uuid::new_v4().to_string();
    let now = unix_timestamp_secs() as i64;

    let insert_res = sqlx::query(
        r#"
        INSERT INTO users (id, username, password_hash, role, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5)
        "#,
    )
    .bind(&user_id)
    .bind(&username)
    .bind(&password_hash)
    .bind(role)
    .bind(now)
    .execute(&state.db)
    .await;

    if let Err(e) = insert_res {
        if let sqlx::Error::Database(ref db_err) = e
            && db_err.is_unique_violation()
        {
            return Err(ApiError::conflict("该用户名已被注册"));
        }
        return Err(e.into());
    }

    let (token, expires_at) = state.jwt.issue(&user_id, &username, role)?;
    Ok((
        StatusCode::CREATED,
        Json(AuthResponse {
            token,
            expires_at,
            user: UserInfo {
                id: user_id,
                username,
                role: role.to_string(),
                created_at: now,
            },
        }),
    ))
}

async fn login(
    State(state): State<AppState>,
    Json(payload): Json<AuthPayload>,
) -> ApiResult<Json<AuthResponse>> {
    let username = payload.username.trim();
    if username.is_empty() || payload.password.is_empty() {
        return Err(ApiError::invalid_input("用户名和密码不能为空"));
    }

    let user: Option<UserRow> = sqlx::query_as("SELECT * FROM users WHERE username = ?1")
        .bind(username)
        .fetch_optional(&state.db)
        .await?;

    let user = user.ok_or_else(|| ApiError::unauthorized("用户名或密码错误"))?;

    let pw = payload.password;
    let stored_hash = user.password_hash.clone();
    let ok = tokio::task::spawn_blocking(move || CryptoService::verify_password(&pw, &stored_hash))
        .await
        .map_err(|_| ApiError::internal("密码校验线程异常"))?;

    if !ok {
        return Err(ApiError::unauthorized("用户名或密码错误"));
    }

    let (token, expires_at) = state.jwt.issue(&user.id, &user.username, &user.role)?;
    Ok(Json(AuthResponse {
        token,
        expires_at,
        user: user.into(),
    }))
}

async fn status(State(state): State<AppState>) -> ApiResult<Json<AuthStatusResponse>> {
    let user_count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&state.db)
        .await?;
    let initialized = user_count.0 > 0;
    let allow_registration = state.config.allow_registration;
    Ok(Json(AuthStatusResponse {
        initialized,
        allow_registration,
        can_register: !initialized || allow_registration,
    }))
}

async fn me(State(state): State<AppState>, auth: AuthUser) -> ApiResult<Json<UserInfo>> {
    let user: UserRow = sqlx::query_as("SELECT * FROM users WHERE id = ?1")
        .bind(&auth.user_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| ApiError::unauthorized("用户不存在或已被删除"))?;

    Ok(Json(user.into()))
}

async fn change_password(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(payload): Json<ChangePasswordPayload>,
) -> ApiResult<StatusCode> {
    if payload.current_password.is_empty() {
        return Err(ApiError::invalid_input("当前密码不能为空"));
    }
    validate_password(&payload.new_password)?;

    let user: UserRow = sqlx::query_as("SELECT * FROM users WHERE id = ?1")
        .bind(&auth.user_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| ApiError::unauthorized("用户不存在或已被删除"))?;

    let current_pw = payload.current_password;
    let stored_hash = user.password_hash;
    let ok = tokio::task::spawn_blocking(move || {
        CryptoService::verify_password(&current_pw, &stored_hash)
    })
    .await
    .map_err(|_| ApiError::internal("密码校验线程异常"))?;

    if !ok {
        return Err(ApiError::invalid_input("当前密码不正确"));
    }

    let new_pw = payload.new_password;
    let new_hash = tokio::task::spawn_blocking(move || CryptoService::hash_password(&new_pw))
        .await
        .map_err(|_| ApiError::internal("密码处理线程异常"))??;

    sqlx::query("UPDATE users SET password_hash = ?1 WHERE id = ?2")
        .bind(&new_hash)
        .bind(&auth.user_id)
        .execute(&state.db)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}
