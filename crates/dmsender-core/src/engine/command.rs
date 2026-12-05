use serde::{Deserialize, Serialize};

use crate::model::{Credentials, DanmakuPatch, DanmakuTask};

/// 挂起等待人工决策的异常类型
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InteractionKind {
    /// 凭据过期或无效，需要更新凭据或停止
    ReAuth { code: i32, message: String },
    /// 弹幕内容或参数异常，需要修改后重试、跳过或停止
    Modify {
        code: i32,
        message: String,
        danmaku: DanmakuTask,
    },
    /// 自动重试次数耗尽，询问继续新一轮重试、跳过或停止
    RetryExhausted {
        attempts: u32,
        last_code: i32,
        last_message: String,
    },
    /// 致命错误（如当日超限、视频关闭弹幕），询问停止还是继续下一条
    Fatal { code: i32, message: String },
}

/// 引擎发出的挂起交互请求（发往 CLI 或 WebUI 前端）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InteractionPrompt {
    /// 单调递增的请求 ID，用于防重复提交与防过期回复
    pub request_id: u64,
    /// 当前卡住的弹幕 ID
    pub danmaku_id: u64,
    /// 具体交互类型与上下文
    pub kind: InteractionKind,
    /// 本次挂起的超时时间（毫秒）；None 表示不自动超时
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

/// 用户（经由 CLI 或 WebUI）提交给挂起引擎的决策回复
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum InteractionReply {
    /// 跳过当前弹幕并推进进度（适用于 Modify / RetryExhausted）
    Skip,
    /// 停止发送任务并保留断点（适用于所有交互类型）
    Stop,
    /// 修改当前弹幕参数并立即重试（适用于 Modify）
    ModifyDanmaku { patch: DanmakuPatch },
    /// 提交新凭据并更新存储后重试当前弹幕（适用于 ReAuth）
    UpdateCredentials { credentials: Credentials },
    /// 从存储重新加载最新凭据后重试当前弹幕（适用于 ReAuth，例如在账号管理页刷新 Cookie 后）
    ReloadCredentialsAndRetry,
    /// 再执行一轮自动重试（适用于 RetryExhausted）
    ContinueRetry,
    /// 记录当前弹幕失败并继续发送下一条（适用于 Fatal）
    ContinueAfterFatal,
}

/// 发送给运行中引擎的控制指令
#[derive(Debug, Clone)]
pub enum SendCommand {
    /// 暂停发送（当前请求完成后生效）
    Pause,
    /// 恢复发送
    Resume,
    /// 停止发送并保留断点
    Stop,
    /// 运行中动态调整发送间隔（毫秒）
    UpdateInterval { interval_ms: u64 },
    /// 回复挂起中的人工交互请求
    ResolveInteraction {
        request_id: u64,
        reply: InteractionReply,
    },
}
