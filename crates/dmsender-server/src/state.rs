use std::sync::Arc;

use dmsender_core::{BiliClient, BiliClientConfig, DanmakuGateway};
use sqlx::SqlitePool;

use crate::auth::JwtService;
use crate::config::ServerConfig;
use crate::crypto::CryptoService;
use crate::jobs::JobManager;

/// Axum 全局共享状态
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<ServerConfig>,
    pub db: SqlitePool,
    pub crypto: CryptoService,
    pub jwt: JwtService,
    pub bili: Arc<BiliClient>,
    pub gateway: Arc<dyn DanmakuGateway>,
    pub jobs: Arc<JobManager>,
}

impl AppState {
    pub fn new(
        config: ServerConfig,
        db: SqlitePool,
        bili: Arc<BiliClient>,
        gateway: Arc<dyn DanmakuGateway>,
    ) -> Self {
        let crypto = CryptoService::new(&config.master_key);
        let jwt = JwtService::new(&config.jwt_secret, config.jwt_ttl_secs);
        Self {
            config: Arc::new(config),
            db,
            crypto,
            jwt,
            bili,
            gateway,
            jobs: Arc::new(JobManager::new()),
        }
    }

    pub async fn from_config(config: ServerConfig) -> Result<Self, Box<dyn std::error::Error>> {
        let db = crate::db::init_db(&config.database_url).await?;
        let bili_cfg = BiliClientConfig {
            proxy_url: config.proxy_url.clone(),
            ..Default::default()
        };
        let bili = Arc::new(BiliClient::with_config(bili_cfg)?);
        let gateway: Arc<dyn DanmakuGateway> = bili.clone();
        Ok(Self::new(config, db, bili, gateway))
    }
}
