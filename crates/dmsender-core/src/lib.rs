pub mod bili;
pub mod engine;
pub mod error;
pub mod model;
pub mod store;
pub mod validate;
pub mod xml_parser;

pub use bili::{BiliClient, BiliClientConfig, DanmakuGateway, SendError, WbiCache, WbiKeys};
pub use engine::command::{InteractionKind, InteractionPrompt, InteractionReply, SendCommand};
pub use engine::event::{EngineState, RunSummary, SendEvent, StopReason};
pub use engine::{RunningSendTask, SendEngine, SendHandle};
pub use error::{AppError, AppResult, ErrorCode};
pub use model::{
    AccountProfile, AdvPermissionResult, AdvStateData, AutoRetry, Credentials, DanmakuPatch,
    DanmakuReceipt, DanmakuStatus, DanmakuTarget, DanmakuTask, InteractionMode, PageInfo, SendFrom,
    SendOptions, TaskFile, TaskSnapshot, VideoInfo, VideoTarget,
};
pub use store::{InMemoryTaskStore, JsonFileTaskStore, TaskStore};
pub use xml_parser::{ParseResult, parse_danmaku_xml};
