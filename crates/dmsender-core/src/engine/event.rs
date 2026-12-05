use serde::{Deserialize, Serialize};

use crate::bili::SendError;
use crate::engine::command::InteractionPrompt;
use crate::model::{AutoRetry, DanmakuReceipt};

/// 发送引擎运行状态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineState {
    Idle,
    Running,
    Paused,
    WaitingForAction,
    Finished,
    Stopped,
}

/// 发送任务结束原因
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum StopReason {
    /// 所有待发送弹幕处理完毕
    Completed,
    /// 没有需要发送的弹幕
    NoPendingItems,
    /// 用户主动停止
    UserStopped,
    /// 挂起等待人工决策超时自动退出（断点已保留）
    ActionTimeout,
    /// 遇到致命错误停止
    FatalError { code: i32, message: String },
    /// 自动模式下遇到凭据失效停止
    ReAuthRequired { code: i32, message: String },
    /// 控制通道已关闭且无法继续等待恢复/决策
    CommandChannelClosed,
}

/// 发送任务汇总统计
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub total: usize,
    pub sent: u64,
    pub skipped: u64,
    pub failed: u64,
    pub stop_reason: StopReason,
}

/// 引擎向外发射的结构化事件流（可直接序列化为 SSE / WebSocket 推送）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SendEvent {
    /// 状态机状态变更
    StateChanged { state: EngineState },
    /// 发送任务启动
    Started {
        total: usize,
        interval_ms: u64,
        retry_interval_ms: u64,
        auto_retry: AutoRetry,
    },
    /// 即将发送某条弹幕
    ItemSending {
        id: u64,
        index: usize,
        total: usize,
        mode: u8,
        msg: String,
    },
    /// 弹幕发送成功
    ItemSent {
        id: u64,
        receipt: DanmakuReceipt,
        was_retried: bool,
    },
    /// 弹幕进入重试等待
    ItemRetrying {
        id: u64,
        attempt: u64,
        max_attempts: Option<u32>,
        code: i32,
        message: String,
        wait_ms: u64,
    },
    /// 重试期间错误类型发生变化
    ErrorReclassified { id: u64, error: SendError },
    /// 弹幕被跳过
    ItemSkipped { id: u64, reason: String },
    /// 弹幕发送失败
    ItemFailed { id: u64, code: i32, message: String },
    /// 凭据已更新
    CredentialsUpdated,
    /// 发送间隔已动态更新
    IntervalUpdated { interval_ms: u64 },
    /// 已进入暂停状态
    Paused,
    /// 已从暂停状态恢复
    Resumed,
    /// 实时挂起等待人工回复（严格保序，在收到回复/停止/超时前不会发送后续弹幕）
    WaitingForAction { prompt: InteractionPrompt },
    /// 人工交互已收到合法回复
    InteractionResolved { request_id: u64, danmaku_id: u64 },
    /// 挂起等待人工回复超时，将自动退出并保留断点
    ActionTimedOut { request_id: u64, danmaku_id: u64 },
    /// 非致命告警信息（如忽略了过期的交互回复）
    Warning { message: String },
    /// 任务结束及统计汇总
    Finished { summary: RunSummary },
}
