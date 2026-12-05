use std::str::FromStr;

use dmsender_core::bili::BoxFuture;
use dmsender_core::model::unix_timestamp_secs;
use dmsender_core::{
    AppError, AppResult, Credentials, DanmakuStatus, DanmakuTask, StopReason, TaskSnapshot,
    TaskStore,
};
use serde::Serialize;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions};
use sqlx::{FromRow, SqlitePool};

use crate::crypto::CryptoService;

/// 初始化 SQLite 连接池、执行表结构迁移，并将异常退出遗留的运行中任务标记为 interrupted
pub async fn init_db(database_url: &str) -> Result<SqlitePool, sqlx::Error> {
    let options = SqliteConnectOptions::from_str(database_url)?
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(std::time::Duration::from_secs(5));

    if !database_url.contains(":memory:") && !database_url.contains("mode=memory") {
        let filename = options.get_filename();
        if let Some(parent) = filename.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(sqlx::Error::Io)?;
        }
    }

    // sqlite::memory: 若多连接会得到不同库，内存模式限制 max_connections=1；文件模式允许并发连接
    let max_conns = if database_url.contains(":memory:") {
        1
    } else {
        8
    };

    let pool = SqlitePoolOptions::new()
        .max_connections(max_conns)
        .connect_with(options)
        .await?;

    run_migrations(&pool).await?;
    recover_interrupted_tasks(&pool).await?;
    Ok(pool)
}

async fn run_migrations(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS users (
            id TEXT PRIMARY KEY,
            username TEXT NOT NULL UNIQUE,
            password_hash TEXT NOT NULL,
            role TEXT NOT NULL DEFAULT 'user',
            created_at INTEGER NOT NULL
        );
        "#,
    )
    .execute(pool)
    .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS bili_accounts (
            id TEXT PRIMARY KEY,
            owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            label TEXT NOT NULL,
            credentials_enc TEXT NOT NULL,
            sessdata_hint TEXT NOT NULL,
            bili_mid INTEGER,
            bili_uname TEXT,
            bili_face TEXT,
            bili_vip_status INTEGER,
            last_verified_at INTEGER,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        "#,
    )
    .execute(pool)
    .await?;

    sqlx::query("CREATE INDEX IF NOT EXISTS idx_bili_accounts_owner ON bili_accounts(owner_id);")
        .execute(pool)
        .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS tasks (
            id TEXT PRIMARY KEY,
            owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            account_id TEXT NOT NULL REFERENCES bili_accounts(id) ON DELETE RESTRICT,
            bvid TEXT NOT NULL,
            cid INTEGER NOT NULL,
            title TEXT NOT NULL,
            pool INTEGER NOT NULL,
            total_count INTEGER NOT NULL,
            sent_count INTEGER NOT NULL DEFAULT 0,
            skipped_count INTEGER NOT NULL DEFAULT 0,
            failed_count INTEGER NOT NULL DEFAULT 0,
            last_progress_id INTEGER,
            status TEXT NOT NULL DEFAULT 'idle',
            last_stop_reason TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        "#,
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_tasks_owner_created ON tasks(owner_id, created_at DESC);",
    )
    .execute(pool)
    .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_tasks_account ON tasks(account_id);")
        .execute(pool)
        .await?;

    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS task_items (
            task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
            item_id INTEGER NOT NULL,
            mode INTEGER NOT NULL,
            msg TEXT NOT NULL,
            progress INTEGER NOT NULL,
            color INTEGER NOT NULL,
            fontsize INTEGER NOT NULL,
            status_state TEXT NOT NULL DEFAULT 'pending',
            status_json TEXT NOT NULL,
            PRIMARY KEY (task_id, item_id)
        );
        "#,
    )
    .execute(pool)
    .await?;

    sqlx::query(
        "CREATE INDEX IF NOT EXISTS idx_task_items_status ON task_items(task_id, status_state, item_id);",
    )
    .execute(pool)
    .await?;

    Ok(())
}

async fn recover_interrupted_tasks(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let now = unix_timestamp_secs() as i64;
    sqlx::query(
        r#"
        UPDATE tasks
        SET status = 'interrupted', updated_at = ?1
        WHERE status IN ('running', 'paused', 'waiting_for_action')
        "#,
    )
    .bind(now)
    .execute(pool)
    .await?;
    Ok(())
}

// ═══════════════════════════════════════════════════════════════
//  数据库行结构
// ═══════════════════════════════════════════════════════════════

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct UserRow {
    pub id: String,
    pub username: String,
    #[serde(skip_serializing)]
    pub password_hash: String,
    pub role: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, FromRow)]
pub struct BiliAccountRow {
    pub id: String,
    pub owner_id: String,
    pub label: String,
    pub credentials_enc: String,
    pub sessdata_hint: String,
    pub bili_mid: Option<i64>,
    pub bili_uname: Option<String>,
    pub bili_face: Option<String>,
    pub bili_vip_status: Option<i64>,
    pub last_verified_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, FromRow)]
pub struct TaskRow {
    pub id: String,
    pub owner_id: String,
    pub account_id: String,
    pub bvid: String,
    pub cid: i64,
    pub title: String,
    pub pool: i64,
    pub total_count: i64,
    pub sent_count: i64,
    pub skipped_count: i64,
    pub failed_count: i64,
    pub last_progress_id: Option<i64>,
    pub status: String,
    pub last_stop_reason: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, FromRow)]
pub struct TaskItemRow {
    pub item_id: i64,
    pub mode: i64,
    pub msg: String,
    pub progress: i64,
    pub color: i64,
    pub fontsize: i64,
    pub status_json: String,
}

impl TaskItemRow {
    pub fn into_danmaku(self) -> AppResult<DanmakuTask> {
        let status: DanmakuStatus = serde_json::from_str(&self.status_json)?;
        Ok(DanmakuTask {
            id: self.item_id as u64,
            mode: self.mode as u8,
            msg: self.msg,
            progress: self.progress as u64,
            color: self.color as u32,
            fontsize: self.fontsize as u8,
            status,
        })
    }
}

pub fn status_state_label(status: &DanmakuStatus) -> &'static str {
    match status {
        DanmakuStatus::Pending => "pending",
        DanmakuStatus::Sent { .. } => "sent",
        DanmakuStatus::Skipped { .. } => "skipped",
        DanmakuStatus::Failed { .. } => "failed",
    }
}

/// 更新任务运行状态与结束原因
pub async fn update_task_status(
    pool: &SqlitePool,
    task_id: &str,
    status: &str,
    stop_reason: Option<&StopReason>,
) -> Result<(), sqlx::Error> {
    let reason_json = stop_reason.and_then(|r| serde_json::to_string(r).ok());
    let now = unix_timestamp_secs() as i64;
    sqlx::query(
        r#"
        UPDATE tasks
        SET status = ?1,
            last_stop_reason = COALESCE(?2, last_stop_reason),
            updated_at = ?3
        WHERE id = ?4
        "#,
    )
    .bind(status)
    .bind(reason_json)
    .bind(now)
    .bind(task_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// 清空任务上次结束原因（任务重新启动时）
pub async fn mark_task_started(pool: &SqlitePool, task_id: &str) -> Result<(), sqlx::Error> {
    let now = unix_timestamp_secs() as i64;
    sqlx::query(
        r#"
        UPDATE tasks
        SET status = 'running', last_stop_reason = NULL, updated_at = ?1
        WHERE id = ?2
        "#,
    )
    .bind(now)
    .bind(task_id)
    .execute(pool)
    .await?;
    Ok(())
}

// ═══════════════════════════════════════════════════════════════
//  实现 dmsender_core::TaskStore 的 SQLite 存储适配器
// ═══════════════════════════════════════════════════════════════

pub struct SqliteTaskStore {
    pool: SqlitePool,
    crypto: CryptoService,
    task_id: String,
}

impl SqliteTaskStore {
    pub fn new(pool: SqlitePool, crypto: CryptoService, task_id: String) -> Self {
        Self {
            pool,
            crypto,
            task_id,
        }
    }
}

fn map_sqlx_err(e: sqlx::Error) -> AppError {
    match e {
        sqlx::Error::RowNotFound => AppError::NotFound("任务或关联账号不存在".to_string()),
        other => AppError::Io(std::io::Error::other(format!("SQLite 错误: {other}"))),
    }
}

impl TaskStore for SqliteTaskStore {
    fn load_snapshot(&self) -> BoxFuture<'_, AppResult<TaskSnapshot>> {
        Box::pin(async move {
            let task: TaskRow = sqlx::query_as("SELECT * FROM tasks WHERE id = ?1")
                .bind(&self.task_id)
                .fetch_one(&self.pool)
                .await
                .map_err(map_sqlx_err)?;

            let item_rows: Vec<TaskItemRow> = sqlx::query_as(
                r#"
                SELECT item_id, mode, msg, progress, color, fontsize, status_json
                FROM task_items
                WHERE task_id = ?1
                ORDER BY item_id ASC
                "#,
            )
            .bind(&self.task_id)
            .fetch_all(&self.pool)
            .await
            .map_err(map_sqlx_err)?;

            let mut danmakus = Vec::with_capacity(item_rows.len());
            for row in item_rows {
                danmakus.push(row.into_danmaku()?);
            }

            Ok(TaskSnapshot {
                created_at: task.created_at as u64,
                last_progress_id: task.last_progress_id.map(|v| v as u64),
                bvid: task.bvid,
                cid: task.cid as u64,
                title: task.title,
                pool: task.pool as u8,
                danmakus,
            })
        })
    }

    fn load_credentials(&self) -> BoxFuture<'_, AppResult<Credentials>> {
        Box::pin(async move {
            let enc: (String,) = sqlx::query_as(
                r#"
                SELECT a.credentials_enc
                FROM bili_accounts a
                INNER JOIN tasks t ON t.account_id = a.id
                WHERE t.id = ?1
                "#,
            )
            .bind(&self.task_id)
            .fetch_one(&self.pool)
            .await
            .map_err(map_sqlx_err)?;

            self.crypto.decrypt_credentials(&enc.0)
        })
    }

    fn reset_progress(&self) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let pending_json = serde_json::to_string(&DanmakuStatus::Pending)?;
            let now = unix_timestamp_secs() as i64;
            let mut tx = self.pool.begin().await.map_err(map_sqlx_err)?;

            sqlx::query(
                r#"
                UPDATE task_items
                SET status_state = 'pending', status_json = ?1
                WHERE task_id = ?2
                "#,
            )
            .bind(&pending_json)
            .bind(&self.task_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_err)?;

            sqlx::query(
                r#"
                UPDATE tasks
                SET last_progress_id = NULL,
                    sent_count = 0,
                    skipped_count = 0,
                    failed_count = 0,
                    updated_at = ?1
                WHERE id = ?2
                "#,
            )
            .bind(now)
            .bind(&self.task_id)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_err)?;

            tx.commit().await.map_err(map_sqlx_err)?;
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
            let state_label = status_state_label(&status);
            let status_json = serde_json::to_string(&status)?;
            let now = unix_timestamp_secs() as i64;

            let mut tx = self.pool.begin().await.map_err(map_sqlx_err)?;

            sqlx::query(
                r#"
                UPDATE task_items
                SET status_state = ?1, status_json = ?2
                WHERE task_id = ?3 AND item_id = ?4
                "#,
            )
            .bind(state_label)
            .bind(&status_json)
            .bind(&self.task_id)
            .bind(danmaku_id as i64)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_err)?;

            sqlx::query(
                r#"
                UPDATE tasks
                SET sent_count    = (SELECT COUNT(*) FROM task_items WHERE task_id = ?1 AND status_state = 'sent'),
                    skipped_count = (SELECT COUNT(*) FROM task_items WHERE task_id = ?1 AND status_state = 'skipped'),
                    failed_count  = (SELECT COUNT(*) FROM task_items WHERE task_id = ?1 AND status_state = 'failed'),
                    last_progress_id = CASE WHEN ?2 THEN ?3 ELSE last_progress_id END,
                    updated_at = ?4
                WHERE id = ?1
                "#,
            )
            .bind(&self.task_id)
            .bind(advance_progress)
            .bind(danmaku_id as i64)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_err)?;

            tx.commit().await.map_err(map_sqlx_err)?;
            Ok(())
        })
    }

    fn update_danmaku(&self, modified: DanmakuTask) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            sqlx::query(
                r#"
                UPDATE task_items
                SET mode = ?1, msg = ?2, progress = ?3, color = ?4, fontsize = ?5
                WHERE task_id = ?6 AND item_id = ?7
                "#,
            )
            .bind(i64::from(modified.mode))
            .bind(&modified.msg)
            .bind(modified.progress as i64)
            .bind(i64::from(modified.color))
            .bind(i64::from(modified.fontsize))
            .bind(&self.task_id)
            .bind(modified.id as i64)
            .execute(&self.pool)
            .await
            .map_err(map_sqlx_err)?;
            Ok(())
        })
    }

    fn update_credentials(&self, creds: Credentials) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let encrypted = self.crypto.encrypt_credentials(&creds)?;
            let hint = CryptoService::mask_sessdata(&creds.sessdata);
            let now = unix_timestamp_secs() as i64;
            sqlx::query(
                r#"
                UPDATE bili_accounts
                SET credentials_enc = ?1, sessdata_hint = ?2, updated_at = ?3
                WHERE id = (SELECT account_id FROM tasks WHERE id = ?4)
                "#,
            )
            .bind(&encrypted)
            .bind(&hint)
            .bind(now)
            .bind(&self.task_id)
            .execute(&self.pool)
            .await
            .map_err(map_sqlx_err)?;
            Ok(())
        })
    }
}
