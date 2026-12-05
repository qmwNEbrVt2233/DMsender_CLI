use std::fmt;

use serde::{Deserialize, Serialize};

/// 面向 API 与日志的结构化错误码
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    InvalidInput,
    Unauthorized,
    Forbidden,
    NotFound,
    Conflict,
    XmlParse,
    Upstream,
    Http,
    Io,
    Serialization,
    Cancelled,
}

/// 应用统一错误类型
#[derive(Debug)]
pub enum AppError {
    /// 参数或配置校验失败
    InvalidInput(String),
    /// 未登录或凭据失效
    Unauthorized(String),
    /// 无权限访问目标资源
    Forbidden(String),
    /// 目标资源不存在（视频、分 P、任务、弹幕等）
    NotFound(String),
    /// 状态冲突（例如任务已在运行中、同账号并发冲突等）
    Conflict(String),
    /// XML 解析失败
    XmlParse(String),
    /// 上游 B 站 API 返回业务错误
    Upstream { code: i32, message: String },
    /// 网络传输或 HTTP 响应异常
    Http(String),
    /// 文件 I/O 或底层存储错误
    Io(std::io::Error),
    /// JSON 序列化/反序列化错误
    Json(serde_json::Error),
    /// 操作被取消
    Cancelled(String),
}

impl AppError {
    /// 获取机器可读错误码
    pub fn code(&self) -> ErrorCode {
        match self {
            AppError::InvalidInput(_) => ErrorCode::InvalidInput,
            AppError::Unauthorized(_) => ErrorCode::Unauthorized,
            AppError::Forbidden(_) => ErrorCode::Forbidden,
            AppError::NotFound(_) => ErrorCode::NotFound,
            AppError::Conflict(_) => ErrorCode::Conflict,
            AppError::XmlParse(_) => ErrorCode::XmlParse,
            AppError::Upstream { .. } => ErrorCode::Upstream,
            AppError::Http(_) => ErrorCode::Http,
            AppError::Io(_) => ErrorCode::Io,
            AppError::Json(_) => ErrorCode::Serialization,
            AppError::Cancelled(_) => ErrorCode::Cancelled,
        }
    }

    /// 建议映射的 HTTP 状态码（供 Web API 层使用）
    pub fn http_status_code(&self) -> u16 {
        match self {
            AppError::InvalidInput(_) | AppError::XmlParse(_) => 400,
            AppError::Unauthorized(_) => 401,
            AppError::Forbidden(_) => 403,
            AppError::NotFound(_) => 404,
            AppError::Conflict(_) => 409,
            AppError::Upstream { .. } | AppError::Http(_) => 502,
            AppError::Cancelled(_) => 499,
            AppError::Io(_) | AppError::Json(_) => 500,
        }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::InvalidInput(msg) => write!(f, "{msg}"),
            AppError::Unauthorized(msg) => write!(f, "{msg}"),
            AppError::Forbidden(msg) => write!(f, "{msg}"),
            AppError::NotFound(msg) => write!(f, "{msg}"),
            AppError::Conflict(msg) => write!(f, "{msg}"),
            AppError::XmlParse(msg) => write!(f, "XML 解析错误: {msg}"),
            AppError::Upstream { code, message } => {
                write!(f, "上游服务错误 (code={code}): {message}")
            }
            AppError::Http(msg) => write!(f, "HTTP 请求错误: {msg}"),
            AppError::Io(e) => write!(f, "IO 错误: {e}"),
            AppError::Json(e) => write!(f, "JSON 错误: {e}"),
            AppError::Cancelled(msg) => write!(f, "操作已取消: {msg}"),
        }
    }
}

impl std::error::Error for AppError {}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        AppError::Io(e)
    }
}

impl From<serde_json::Error> for AppError {
    fn from(e: serde_json::Error) -> Self {
        AppError::Json(e)
    }
}

impl From<reqwest::Error> for AppError {
    fn from(e: reqwest::Error) -> Self {
        AppError::Http(e.to_string())
    }
}

impl From<quick_xml::Error> for AppError {
    fn from(e: quick_xml::Error) -> Self {
        AppError::XmlParse(e.to_string())
    }
}

/// 统一 Result 类型别名
pub type AppResult<T> = Result<T, AppError>;
