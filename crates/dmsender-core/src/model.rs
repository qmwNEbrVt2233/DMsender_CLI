use std::fmt;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::error::AppResult;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

/// 当前 Unix 时间戳（秒）
pub fn unix_timestamp_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// B 站账号凭据（Debug 自动脱敏，防止写入日志泄露）
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    pub sessdata: String,
    pub csrf: String,
}

impl Credentials {
    pub fn new(sessdata: impl Into<String>, csrf: impl Into<String>) -> Self {
        Self {
            sessdata: sessdata.into(),
            csrf: csrf.into(),
        }
    }

    pub fn is_complete(&self) -> bool {
        !self.sessdata.trim().is_empty() && !self.csrf.trim().is_empty()
    }
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sess_hint = if self.sessdata.is_empty() {
            "<empty>"
        } else {
            "<redacted>"
        };
        let csrf_hint = if self.csrf.is_empty() {
            "<empty>"
        } else {
            "<redacted>"
        };
        f.debug_struct("Credentials")
            .field("sessdata", &sess_hint)
            .field("csrf", &csrf_hint)
            .finish()
    }
}

/// B 站账号校验信息
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountProfile {
    pub mid: u64,
    pub uname: String,
    pub face: String,
    pub vip_status: u8,
}

/// 视频分页信息
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageInfo {
    /// 分页 cid
    pub cid: u64,
    /// 分页号
    pub page: u32,
    /// 分页标题
    pub part: String,
}

/// 视频信息
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoInfo {
    pub bvid: String,
    pub title: String,
    pub pages: Vec<PageInfo>,
}

/// 创建任务时的视频目标输入
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum VideoTarget {
    BvidPage { bvid: String, page: u32 },
    Cid { cid: u64 },
}

/// 弹幕发送目标（不含凭据）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DanmakuTarget {
    pub bvid: String,
    pub cid: u64,
    pub pool: u8,
}

/// 高级弹幕权限原始数据
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvStateData {
    /// 需要的硬币数
    #[serde(default)]
    pub coins: u64,
    /// 是否同意（1:同意 2:未同意）
    #[serde(default)]
    pub confirm: u8,
    /// 是否允许申请
    #[serde(default)]
    pub accept: bool,
    /// 是否已购买
    #[serde(default, rename = "hasBuy")]
    pub has_buy: bool,
}

/// 高级弹幕权限检查结果
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AdvPermissionResult {
    /// 有权限
    Granted { data: AdvStateData },
    /// 无权限
    Denied { data: AdvStateData },
    /// 需要重新认证（-101/-102/-111/-400）
    NeedReAuth,
    /// 其他错误
    Error { message: String },
}

/// 单条弹幕发送成功回执
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DanmakuReceipt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmid: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dmid_str: Option<String>,
}

/// 单条弹幕的发送状态
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DanmakuStatus {
    #[default]
    Pending,
    Sent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dmid: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dmid_str: Option<String>,
        sent_at: u64,
    },
    Skipped {
        reason: String,
    },
    Failed {
        code: i32,
        message: String,
    },
}

impl DanmakuStatus {
    pub fn is_pending(&self) -> bool {
        matches!(self, DanmakuStatus::Pending)
    }
}

/// 单条弹幕任务
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DanmakuTask {
    /// 任务 ID（严格按序发送与断点续传）
    pub id: u64,
    /// 弹幕模式
    pub mode: u8,
    /// 弹幕内容（原始文本）
    pub msg: String,
    /// 弹幕出现时间（毫秒）
    pub progress: u64,
    /// 弹幕颜色（十进制 RGB888）
    pub color: u32,
    /// 弹幕字号
    pub fontsize: u8,
    /// 单条弹幕发送状态（兼容旧版任务文件，缺失时默认为 Pending）
    #[serde(default, skip_serializing_if = "DanmakuStatus::is_pending")]
    pub status: DanmakuStatus,
}

impl DanmakuTask {
    pub fn apply_patch(&mut self, patch: DanmakuPatch) {
        self.mode = patch.mode;
        self.msg = patch.msg;
        self.progress = patch.progress;
        self.color = patch.color;
        self.fontsize = patch.fontsize;
    }
}

/// 弹幕修改补丁（用于 Modify 交互与 WebUI 在线编辑）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DanmakuPatch {
    pub mode: u8,
    pub msg: String,
    pub progress: u64,
    pub color: u32,
    pub fontsize: u8,
}

impl DanmakuPatch {
    pub fn from_task(dm: &DanmakuTask) -> Self {
        Self {
            mode: dm.mode,
            msg: dm.msg.clone(),
            progress: dm.progress,
            color: dm.color,
            fontsize: dm.fontsize,
        }
    }
}

/// 起始发送位置策略
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SendFrom {
    /// 从上次记录的断点继续
    Last,
    /// 重置进度并从头发送
    Beginning,
    /// 从指定弹幕 ID（含）开始按序发送
    Id { id: u64 },
}

/// 自动重试策略
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AutoRetry {
    Finite { attempts: u32 },
    Infinite,
}

impl Default for AutoRetry {
    fn default() -> Self {
        AutoRetry::Finite { attempts: 5 }
    }
}

/// 异常交互策略
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InteractionMode {
    /// 遇到需要人工决策的异常时，原地挂起并等待回复（保证发送顺序）
    #[default]
    Interactive,
    /// 自动模式：Modify/RetryExhausted 跳过，ReAuth/Fatal 停止退出
    Auto,
}

/// 发送引擎运行选项
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendOptions {
    /// 交互模式（实时挂起 vs 自动）
    #[serde(default)]
    pub mode: InteractionMode,
    /// 发送间隔（毫秒）
    pub interval_ms: u64,
    /// 起始位置（None 等价于 Last）
    #[serde(default)]
    pub send_from: Option<SendFrom>,
    /// 重试间隔（毫秒）
    pub retry_interval_ms: u64,
    /// 自动重试次数配置
    #[serde(default)]
    pub auto_retry: AutoRetry,
    /// 挂起等待人工回复的超时时间（毫秒）；None 表示无限等待，Some(ms) 超时后优雅退出并保留断点
    #[serde(default)]
    pub action_timeout_ms: Option<u64>,
}

impl Default for SendOptions {
    fn default() -> Self {
        Self {
            mode: InteractionMode::Interactive,
            interval_ms: 10_000,
            send_from: None,
            retry_interval_ms: 10_000,
            auto_retry: AutoRetry::default(),
            action_timeout_ms: None,
        }
    }
}

/// 不含凭据的任务快照（供发送引擎和服务端安全序列化使用）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSnapshot {
    pub created_at: u64,
    pub last_progress_id: Option<u64>,
    pub bvid: String,
    pub cid: u64,
    pub title: String,
    pub pool: u8,
    pub danmakus: Vec<DanmakuTask>,
}

impl TaskSnapshot {
    pub fn target(&self) -> DanmakuTarget {
        DanmakuTarget {
            bvid: self.bvid.clone(),
            cid: self.cid,
            pool: self.pool,
        }
    }

    /// 检查任务是否超过一周
    pub fn is_expired(&self) -> bool {
        let one_week_secs: u64 = 7 * 24 * 60 * 60;
        unix_timestamp_secs().saturating_sub(self.created_at) > one_week_secs
    }

    /// 获取按 ID 升序排列的待发送弹幕（从 last_progress_id 之后）
    pub fn pending_danmakus(&self) -> Vec<DanmakuTask> {
        self.pending_danmakus_for(None)
    }

    /// 根据起始位置策略计算按 ID 升序排列的待发送弹幕
    pub fn pending_danmakus_for(&self, send_from: Option<&SendFrom>) -> Vec<DanmakuTask> {
        let mut items: Vec<DanmakuTask> = match send_from {
            Some(SendFrom::Beginning) => self.danmakus.clone(),
            Some(SendFrom::Id { id }) => self
                .danmakus
                .iter()
                .filter(|d| d.id >= *id)
                .cloned()
                .collect(),
            Some(SendFrom::Last) | None => {
                let start_after = self.last_progress_id.unwrap_or(0);
                self.danmakus
                    .iter()
                    .filter(|d| d.id > start_after)
                    .cloned()
                    .collect()
            }
        };
        items.sort_by_key(|d| d.id);
        items
    }
}

/// CLI 本地 JSON 任务文件结构（向后兼容旧版任务文件格式，Debug 自动脱敏凭据）
#[derive(Clone, Serialize, Deserialize)]
pub struct TaskFile {
    /// 任务文件创建时的 Unix 时间戳（秒）
    pub created_at: u64,
    /// 上次发送进度 — 记录最后已处理的弹幕 ID
    pub last_progress_id: Option<u64>,
    /// 稿件 bvid
    pub bvid: String,
    /// 视频 cid
    pub cid: u64,
    /// 视频标题
    pub title: String,
    /// SESSDATA
    pub sessdata: String,
    /// CSRF Token（bili_jct）
    pub csrf: String,
    /// 目标弹幕池
    pub pool: u8,
    /// 弹幕任务列表（按 date 排序后分配 ID）
    pub danmakus: Vec<DanmakuTask>,
}

impl fmt::Debug for TaskFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskFile")
            .field("created_at", &self.created_at)
            .field("last_progress_id", &self.last_progress_id)
            .field("bvid", &self.bvid)
            .field("cid", &self.cid)
            .field("title", &self.title)
            .field("sessdata", &"<redacted>")
            .field("csrf", &"<redacted>")
            .field("pool", &self.pool)
            .field("danmakus_len", &self.danmakus.len())
            .finish()
    }
}

impl TaskFile {
    /// 创建新的任务文件
    pub fn new(
        bvid: String,
        cid: u64,
        title: String,
        creds: Credentials,
        pool: u8,
        danmakus: Vec<DanmakuTask>,
    ) -> Self {
        Self {
            created_at: unix_timestamp_secs(),
            last_progress_id: None,
            bvid,
            cid,
            title,
            sessdata: creds.sessdata,
            csrf: creds.csrf,
            pool,
            danmakus,
        }
    }

    pub fn credentials(&self) -> Credentials {
        Credentials::new(self.sessdata.clone(), self.csrf.clone())
    }

    pub fn to_snapshot(&self) -> TaskSnapshot {
        TaskSnapshot {
            created_at: self.created_at,
            last_progress_id: self.last_progress_id,
            bvid: self.bvid.clone(),
            cid: self.cid,
            title: self.title.clone(),
            pool: self.pool,
            danmakus: self.danmakus.clone(),
        }
    }

    pub fn is_expired(&self) -> bool {
        let one_week_secs: u64 = 7 * 24 * 60 * 60;
        unix_timestamp_secs().saturating_sub(self.created_at) > one_week_secs
    }

    /// 从磁盘读取任务文件
    pub fn from_file(path: impl AsRef<Path>) -> AppResult<Self> {
        let content = std::fs::read_to_string(path)?;
        let task_file: TaskFile = serde_json::from_str(&content)?;
        Ok(task_file)
    }

    /// 将任务文件原子写入磁盘（先写临时文件再重命名，避免中断导致文件损坏）
    pub fn to_file(&self, path: impl AsRef<Path>) -> AppResult<()> {
        let path = path.as_ref();
        let json = serde_json::to_string_pretty(self)?;
        let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = format!("{}.tmp.{}.{seq}", path.display(), std::process::id());

        let write_result = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp_path)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp_path, path)?;
            Ok(())
        })();

        if let Err(e) = write_result {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e.into());
        }
        Ok(())
    }

    /// 获取需发送的弹幕列表（从断点开始，按 ID 升序）
    pub fn get_pending_danmakus(&self) -> Vec<DanmakuTask> {
        self.to_snapshot().pending_danmakus()
    }

    /// 更新发送进度并写入文件
    pub fn update_progress(&mut self, path: impl AsRef<Path>, last_id: u64) -> AppResult<()> {
        self.last_progress_id = Some(last_id);
        self.to_file(path)
    }

    /// 更新凭据并写入文件
    pub fn update_credentials(
        &mut self,
        path: impl AsRef<Path>,
        creds: Credentials,
    ) -> AppResult<()> {
        self.sessdata = creds.sessdata;
        self.csrf = creds.csrf;
        self.to_file(path)
    }

    /// 替换指定 ID 的弹幕内容并保存
    pub fn replace_danmaku(
        &mut self,
        path: impl AsRef<Path>,
        modified: &DanmakuTask,
    ) -> AppResult<()> {
        if let Some(existing) = self.danmakus.iter_mut().find(|d| d.id == modified.id) {
            existing.mode = modified.mode;
            existing.msg = modified.msg.clone();
            existing.progress = modified.progress;
            existing.color = modified.color;
            existing.fontsize = modified.fontsize;
            existing.status = modified.status.clone();
        }
        self.to_file(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_task_file_atomic_save_and_backward_compat() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("dmsender_core_task_{}.json", std::process::id()));

        let mut task = TaskFile::new(
            "BV1xx411c7mD".to_string(),
            12345,
            "test".to_string(),
            Credentials::new("sess", "csrf"),
            1,
            vec![DanmakuTask {
                id: 1,
                mode: 1,
                msg: "hello".to_string(),
                progress: 1000,
                color: 16_777_215,
                fontsize: 25,
                status: DanmakuStatus::Pending,
            }],
        );
        task.to_file(&path).unwrap();
        task.update_progress(&path, 1).unwrap();

        let loaded = TaskFile::from_file(&path).unwrap();
        assert_eq!(loaded.last_progress_id, Some(1));
        assert_eq!(loaded.danmakus.len(), 1);
        assert_eq!(loaded.danmakus[0].status, DanmakuStatus::Pending);

        // 验证旧格式 JSON（不含 status 字段）可正常反序列化
        let legacy_json = r#"{
            "created_at": 1700000000,
            "last_progress_id": null,
            "bvid": "BV1xx411c7mD",
            "cid": 12345,
            "title": "legacy",
            "sessdata": "s",
            "csrf": "c",
            "pool": 1,
            "danmakus": [
                {"id": 1, "mode": 1, "msg": "hi", "progress": 100, "color": 16777215, "fontsize": 25}
            ]
        }"#;
        let legacy: TaskFile = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(legacy.danmakus[0].status, DanmakuStatus::Pending);

        // 验证 Debug 输出脱敏
        let debug_str = format!("{:?}", legacy);
        assert!(!debug_str.contains("sessdata: \"s\""));
        assert!(debug_str.contains("<redacted>"));

        let _ = std::fs::remove_file(&path);
    }
}
