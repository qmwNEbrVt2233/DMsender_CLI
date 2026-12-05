use std::path::{Path, PathBuf};

use tokio::sync::Mutex;

use crate::bili::BoxFuture;
use crate::error::AppResult;
use crate::model::{Credentials, DanmakuStatus, DanmakuTask, TaskFile, TaskSnapshot};

/// 任务持久化存储抽象（供 CLI 本地文件与服务端数据库/SQLite 各自实现）
pub trait TaskStore: Send + Sync {
    /// 加载不含凭据的任务快照
    fn load_snapshot(&self) -> BoxFuture<'_, AppResult<TaskSnapshot>>;

    /// 加载任务当前使用的账号凭据
    fn load_credentials(&self) -> BoxFuture<'_, AppResult<Credentials>>;

    /// 重置发送进度与单条状态（从头重发时调用）
    fn reset_progress(&self) -> BoxFuture<'_, AppResult<()>>;

    /// 记录单条弹幕的发送结果，并按需推进断点进度
    fn record_item_result(
        &self,
        danmaku_id: u64,
        status: DanmakuStatus,
        advance_progress: bool,
    ) -> BoxFuture<'_, AppResult<()>>;

    /// 持久化被用户修改后的弹幕参数
    fn update_danmaku(&self, modified: DanmakuTask) -> BoxFuture<'_, AppResult<()>>;

    /// 更新任务关联的凭据（例如 ReAuth 交互输入新 Cookie 后）
    fn update_credentials(&self, creds: Credentials) -> BoxFuture<'_, AppResult<()>>;
}

/// 基于本地 JSON 任务文件的异步存储实现（通过 `spawn_blocking` 避免阻塞 Tokio 线程）
pub struct JsonFileTaskStore {
    path: PathBuf,
    inner: Mutex<TaskFile>,
}

impl JsonFileTaskStore {
    /// 从磁盘路径打开已有 JSON 任务文件
    pub async fn open(path: impl Into<PathBuf>) -> AppResult<Self> {
        let path = path.into();
        let path_for_read = path.clone();
        let task_file = tokio::task::spawn_blocking(move || TaskFile::from_file(&path_for_read))
            .await
            .map_err(|e| std::io::Error::other(format!("读取任务文件线程异常: {e}")))??;

        Ok(Self {
            path,
            inner: Mutex::new(task_file),
        })
    }

    /// 用已加载的 `TaskFile` 构造存储实例
    pub fn from_loaded(path: impl Into<PathBuf>, task_file: TaskFile) -> Self {
        Self {
            path: path.into(),
            inner: Mutex::new(task_file),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    async fn flush_snapshot(path: PathBuf, snapshot: TaskFile) -> AppResult<()> {
        tokio::task::spawn_blocking(move || snapshot.to_file(&path))
            .await
            .map_err(|e| std::io::Error::other(format!("写入任务文件线程异常: {e}")))?
    }
}

impl TaskStore for JsonFileTaskStore {
    fn load_snapshot(&self) -> BoxFuture<'_, AppResult<TaskSnapshot>> {
        Box::pin(async move {
            let guard = self.inner.lock().await;
            Ok(guard.to_snapshot())
        })
    }

    fn load_credentials(&self) -> BoxFuture<'_, AppResult<Credentials>> {
        Box::pin(async move {
            let guard = self.inner.lock().await;
            Ok(guard.credentials())
        })
    }

    fn reset_progress(&self) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let snapshot = {
                let mut guard = self.inner.lock().await;
                guard.last_progress_id = None;
                for item in &mut guard.danmakus {
                    item.status = DanmakuStatus::Pending;
                }
                guard.clone()
            };
            Self::flush_snapshot(self.path.clone(), snapshot).await
        })
    }

    fn record_item_result(
        &self,
        danmaku_id: u64,
        status: DanmakuStatus,
        advance_progress: bool,
    ) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let snapshot = {
                let mut guard = self.inner.lock().await;
                if let Some(item) = guard.danmakus.iter_mut().find(|d| d.id == danmaku_id) {
                    item.status = status;
                }
                if advance_progress {
                    guard.last_progress_id = Some(danmaku_id);
                }
                guard.clone()
            };
            Self::flush_snapshot(self.path.clone(), snapshot).await
        })
    }

    fn update_danmaku(&self, modified: DanmakuTask) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let snapshot = {
                let mut guard = self.inner.lock().await;
                if let Some(existing) = guard.danmakus.iter_mut().find(|d| d.id == modified.id) {
                    existing.mode = modified.mode;
                    existing.msg = modified.msg;
                    existing.progress = modified.progress;
                    existing.color = modified.color;
                    existing.fontsize = modified.fontsize;
                }
                guard.clone()
            };
            Self::flush_snapshot(self.path.clone(), snapshot).await
        })
    }

    fn update_credentials(&self, creds: Credentials) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let snapshot = {
                let mut guard = self.inner.lock().await;
                guard.sessdata = creds.sessdata;
                guard.csrf = creds.csrf;
                guard.clone()
            };
            Self::flush_snapshot(self.path.clone(), snapshot).await
        })
    }
}

/// 纯内存任务存储实现（适用于单元测试与无盘演示）
pub struct InMemoryTaskStore {
    inner: Mutex<(TaskSnapshot, Credentials)>,
}

impl InMemoryTaskStore {
    pub fn new(snapshot: TaskSnapshot, credentials: Credentials) -> Self {
        Self {
            inner: Mutex::new((snapshot, credentials)),
        }
    }

    pub async fn snapshot(&self) -> TaskSnapshot {
        self.inner.lock().await.0.clone()
    }

    pub async fn credentials(&self) -> Credentials {
        self.inner.lock().await.1.clone()
    }
}

impl TaskStore for InMemoryTaskStore {
    fn load_snapshot(&self) -> BoxFuture<'_, AppResult<TaskSnapshot>> {
        Box::pin(async move { Ok(self.inner.lock().await.0.clone()) })
    }

    fn load_credentials(&self) -> BoxFuture<'_, AppResult<Credentials>> {
        Box::pin(async move { Ok(self.inner.lock().await.1.clone()) })
    }

    fn reset_progress(&self) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let mut guard = self.inner.lock().await;
            guard.0.last_progress_id = None;
            for item in &mut guard.0.danmakus {
                item.status = DanmakuStatus::Pending;
            }
            Ok(())
        })
    }

    fn record_item_result(
        &self,
        danmaku_id: u64,
        status: DanmakuStatus,
        advance_progress: bool,
    ) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let mut guard = self.inner.lock().await;
            if let Some(item) = guard.0.danmakus.iter_mut().find(|d| d.id == danmaku_id) {
                item.status = status;
            }
            if advance_progress {
                guard.0.last_progress_id = Some(danmaku_id);
            }
            Ok(())
        })
    }

    fn update_danmaku(&self, modified: DanmakuTask) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let mut guard = self.inner.lock().await;
            if let Some(existing) = guard.0.danmakus.iter_mut().find(|d| d.id == modified.id) {
                existing.mode = modified.mode;
                existing.msg = modified.msg;
                existing.progress = modified.progress;
                existing.color = modified.color;
                existing.fontsize = modified.fontsize;
            }
            Ok(())
        })
    }

    fn update_credentials(&self, creds: Credentials) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let mut guard = self.inner.lock().await;
            guard.1 = creds;
            Ok(())
        })
    }
}
