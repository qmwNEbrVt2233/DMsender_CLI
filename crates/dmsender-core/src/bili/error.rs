use std::fmt;

use serde::{Deserialize, Serialize};

/// 单条弹幕发送错误分类（B 站业务错误规则）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SendError {
    /// 致命错误（如当日上限、视频关闭弹幕、视频状态异常等）
    Fatal { code: i32, message: String },
    /// 凭据失效或账号异常，需要重新认证
    ReAuth { code: i32, message: String },
    /// 可重试错误（网络抖动、频率风控等）
    Retry { code: i32, message: String },
    /// 弹幕参数/内容问题，可通过修改弹幕内容或跳过解决
    Modify { code: i32, message: String },
}

impl SendError {
    pub fn code(&self) -> i32 {
        match self {
            SendError::Fatal { code, .. }
            | SendError::ReAuth { code, .. }
            | SendError::Retry { code, .. }
            | SendError::Modify { code, .. } => *code,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            SendError::Fatal { message, .. }
            | SendError::ReAuth { message, .. }
            | SendError::Retry { message, .. }
            | SendError::Modify { message, .. } => message,
        }
    }
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SendError::Fatal { code, message } => write!(f, "[{code}] {message}"),
            SendError::ReAuth { code, message } => write!(f, "[{code}] {message}"),
            SendError::Retry { code, message } => write!(f, "[{code}] {message}"),
            SendError::Modify { code, message } => write!(f, "[{code}] {message}"),
        }
    }
}

impl std::error::Error for SendError {}

/// 将 B 站弹幕发送接口返回的错误码归类为处理策略
pub fn classify_response(code: i32, message: &str) -> SendError {
    match code {
        // 需要重新认证
        -101 | -102 | -111 | 36705 => SendError::ReAuth {
            code,
            message: format!("需要重新认证 (code={code}): {message}"),
        },
        // 触发风控或临时异常，可间隔重试
        -404 | 36700 | 36703 => SendError::Retry {
            code,
            message: message.to_string(),
        },
        // 36715 当日操作数量超过上限 — 重试无意义，归为致命
        36715 => SendError::Fatal {
            code,
            message: format!("当日操作数量超过上限: {message}"),
        },
        // 弹幕内容/参数/权限问题，允许修改或跳过
        -400 | 36701 | 36702 | 36706 | 36707 | 36708 | 36709 | 36710 | 36712 | 36714 | 36718 => {
            SendError::Modify {
                code,
                message: format!("弹幕内容问题: {message}"),
            }
        }
        // 视频状态异常，归为致命
        36704 | 36711 | 36713 => SendError::Fatal {
            code,
            message: format!("视频状态异常: {message}"),
        },
        _ => SendError::Fatal {
            code,
            message: format!("未知错误: {message}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_classify_response_categories() {
        assert!(matches!(
            classify_response(-101, "未登录"),
            SendError::ReAuth { code: -101, .. }
        ));
        assert!(matches!(
            classify_response(36703, "频率过快"),
            SendError::Retry { code: 36703, .. }
        ));
        assert!(matches!(
            classify_response(36701, "弹幕包含敏感词"),
            SendError::Modify { code: 36701, .. }
        ));
        assert!(matches!(
            classify_response(36715, "超上限"),
            SendError::Fatal { code: 36715, .. }
        ));
        assert!(matches!(
            classify_response(36704, "禁止发送"),
            SendError::Fatal { code: 36704, .. }
        ));
    }
}
