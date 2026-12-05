use std::env;
use std::path::PathBuf;

use rand::RngCore;
use tracing::warn;

/// 服务端运行配置（优先从环境变量读取，提供本地开发安全默认值）
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// HTTP 监听地址，如 `0.0.0.0:8080`
    pub bind_addr: String,
    /// SQLite 连接串，如 `sqlite://dmsender.db?mode=rwc` 或 `sqlite::memory:`
    pub database_url: String,
    /// JWT 签名密钥
    pub jwt_secret: String,
    /// 用于加密 B 站 Cookie 凭据的主密钥（会经 SHA-256 派生 256 位 AES 密钥）
    pub master_key: String,
    /// JWT 有效期（秒）
    pub jwt_ttl_secs: u64,
    /// 是否开放新用户注册（首个用户始终可注册并成为 admin）
    pub allow_registration: bool,
    /// 允许的前端跨域来源列表（空或包含 `*` 表示允许任意来源）
    pub cors_origins: Vec<String>,
    /// 任务交互挂起的默认超时时间（毫秒，默认 15 分钟）
    pub default_action_timeout_ms: u64,
    /// 上传/提交 XML 的最大字节数（默认 16 MiB）
    pub max_xml_bytes: usize,
    /// 可选 B 站请求代理地址
    pub proxy_url: Option<String>,
    /// 可选静态 WebUI 目录（配置后服务端将同时托管非 /api 路径静态文件与 SPA fallback）
    pub static_dir: Option<PathBuf>,
}

impl ServerConfig {
    pub fn from_env() -> Self {
        let bind_addr = env::var("DMSENDER_BIND").unwrap_or_else(|_| "0.0.0.0:8080".to_string());
        let database_url = env::var("DMSENDER_DB_URL")
            .unwrap_or_else(|_| "sqlite://dmsender.db?mode=rwc".to_string());

        let jwt_secret = match env::var("DMSENDER_JWT_SECRET") {
            Ok(s) if !s.trim().is_empty() => s,
            _ => {
                warn!(
                    "未设置环境变量 DMSENDER_JWT_SECRET，已生成临时随机密钥（重启后所有已签发 Token 将失效，生产环境请务必配置）"
                );
                random_hex_secret()
            }
        };

        let master_key = match env::var("DMSENDER_MASTER_KEY") {
            Ok(s) if !s.trim().is_empty() => s,
            _ => {
                warn!(
                    "未设置环境变量 DMSENDER_MASTER_KEY，将临时回退使用 JWT 密钥派生加密密钥（生产环境请务必固定配置 DMSENDER_MASTER_KEY，否则重启后无法解密已有账号 Cookie）"
                );
                jwt_secret.clone()
            }
        };

        let jwt_ttl_secs = env::var("DMSENDER_JWT_TTL_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(7 * 24 * 3600);

        let allow_registration = env::var("DMSENDER_ALLOW_REGISTRATION")
            .ok()
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no"))
            .unwrap_or(true);

        let cors_origins = env::var("DMSENDER_CORS_ORIGINS")
            .ok()
            .map(|v| {
                v.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| vec!["*".to_string()]);

        let default_action_timeout_ms = env::var("DMSENDER_DEFAULT_ACTION_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(15 * 60 * 1000);

        let max_xml_bytes = env::var("DMSENDER_MAX_XML_BYTES")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(16 * 1024 * 1024);

        let proxy_url = env::var("DMSENDER_PROXY_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());

        let static_dir = env::var("DMSENDER_STATIC_DIR")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);

        Self {
            bind_addr,
            database_url,
            jwt_secret,
            master_key,
            jwt_ttl_secs,
            allow_registration,
            cors_origins,
            default_action_timeout_ms,
            max_xml_bytes,
            proxy_url,
            static_dir,
        }
    }
}

fn random_hex_secret() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
