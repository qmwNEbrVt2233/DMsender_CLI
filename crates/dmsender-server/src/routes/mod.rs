pub mod accounts;
pub mod auth;
pub mod tasks;
pub mod tools;

use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderValue, Method};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::error::ApiError;
use crate::state::AppState;

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    version: &'static str,
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
    })
}

async fn api_not_found() -> ApiError {
    ApiError::not_found("接口不存在")
}

/// 组装完整的 REST + SSE Axum 路由（含 CORS、请求体大小保护与可选静态 WebUI 托管）
pub fn build_router(state: AppState) -> Router {
    let cors = build_cors(&state.config.cors_origins);
    let body_limit = state.config.max_xml_bytes.saturating_add(1024 * 1024);
    let static_dir = state.config.static_dir.clone();

    let api_router = Router::new()
        .route("/health", get(health))
        .nest("/auth", auth::router())
        .nest("/accounts", accounts::router())
        .nest("/tools", tools::router())
        .nest("/tasks", tasks::router())
        .fallback(api_not_found);

    let mut router = Router::new().nest("/api", api_router);

    if let Some(dir) = static_dir {
        let index_file = dir.join("index.html");
        let serve_dir = ServeDir::new(dir).fallback(ServeFile::new(index_file));
        router = router.fallback_service(serve_dir);
    }

    router
        .layer(DefaultBodyLimit::max(body_limit))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

fn build_cors(origins: &[String]) -> CorsLayer {
    let base = CorsLayer::new()
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PATCH,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers(Any);

    if origins.is_empty() || origins.iter().any(|o| o == "*") {
        base.allow_origin(Any)
    } else {
        let parsed: Vec<HeaderValue> = origins
            .iter()
            .filter_map(|o| HeaderValue::from_str(o).ok())
            .collect();
        if parsed.is_empty() {
            base.allow_origin(Any)
        } else {
            base.allow_origin(parsed)
        }
    }
}
