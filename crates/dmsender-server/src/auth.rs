use axum::extract::{FromRef, FromRequestParts, Query};
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use dmsender_core::model::unix_timestamp_secs;
use jsonwebtoken::{DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};

use crate::error::ApiError;
use crate::state::AppState;

/// JWT Claims
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    /// 用户 ID
    pub sub: String,
    /// 用户名
    pub username: String,
    /// 角色（admin / user）
    pub role: String,
    /// 签发时间（秒）
    pub iat: u64,
    /// 过期时间（秒）
    pub exp: u64,
}

/// JWT 签发与校验服务
#[derive(Clone)]
pub struct JwtService {
    encoding_key: EncodingKey,
    decoding_key: DecodingKey,
    ttl_secs: u64,
}

impl JwtService {
    pub fn new(secret: &str, ttl_secs: u64) -> Self {
        Self {
            encoding_key: EncodingKey::from_secret(secret.as_bytes()),
            decoding_key: DecodingKey::from_secret(secret.as_bytes()),
            ttl_secs,
        }
    }

    pub fn issue(
        &self,
        user_id: &str,
        username: &str,
        role: &str,
    ) -> Result<(String, u64), ApiError> {
        let now = unix_timestamp_secs();
        let exp = now.saturating_add(self.ttl_secs);
        let claims = Claims {
            sub: user_id.to_string(),
            username: username.to_string(),
            role: role.to_string(),
            iat: now,
            exp,
        };
        let token = encode(&Header::default(), &claims, &self.encoding_key)
            .map_err(|e| ApiError::internal(format!("签发 JWT 失败: {e}")))?;
        Ok((token, exp))
    }

    pub fn verify(&self, token: &str) -> Result<Claims, ApiError> {
        let data = decode::<Claims>(token, &self.decoding_key, &Validation::default())
            .map_err(|_| ApiError::unauthorized("登录态无效或已过期，请重新登录"))?;
        Ok(data.claims)
    }
}

/// 标准接口已认证用户提取器（读取 `Authorization: Bearer <token>`）
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub user_id: String,
    pub username: String,
    pub role: String,
}

impl<S> FromRequestParts<S> for AuthUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let app_state = AppState::from_ref(state);
        let auth_header = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| ApiError::unauthorized("缺少 Authorization 请求头"))?;

        let token = auth_header
            .strip_prefix("Bearer ")
            .or_else(|| auth_header.strip_prefix("bearer "))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ApiError::unauthorized("Authorization 头格式应为 Bearer <token>"))?;

        let claims = app_state.jwt.verify(token)?;
        Ok(AuthUser {
            user_id: claims.sub,
            username: claims.username,
            role: claims.role,
        })
    }
}

#[derive(Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

/// SSE 专用认证提取器：同时支持 `Authorization: Bearer <token>` 与 `?token=<jwt>`（兼容浏览器原生 EventSource）
#[derive(Debug, Clone)]
pub struct SseAuthUser {
    pub user_id: String,
}

impl<S> FromRequestParts<S> for SseAuthUser
where
    AppState: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let app_state = AppState::from_ref(state);

        let header_token = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| {
                v.strip_prefix("Bearer ")
                    .or_else(|| v.strip_prefix("bearer "))
            })
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let token = if let Some(t) = header_token {
            t
        } else {
            let Query(q) = Query::<TokenQuery>::from_request_parts(parts, state)
                .await
                .map_err(|_| ApiError::unauthorized("缺少认证令牌"))?;
            q.token
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| ApiError::unauthorized("缺少认证令牌（Header 或 ?token=）"))?
        };

        let claims = app_state.jwt.verify(&token)?;
        Ok(SseAuthUser {
            user_id: claims.sub,
        })
    }
}
