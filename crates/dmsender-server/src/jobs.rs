use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use dmsender_core::model::unix_timestamp_secs;
use dmsender_core::{
    DanmakuGateway, EngineState, InteractionKind, InteractionPrompt, InteractionReply, RunSummary,
    SendEngine, SendEvent, SendHandle, SendOptions, StopReason,
};
use serde::Serialize;
use sqlx::SqlitePool;
use tokio::sync::{Notify, RwLock, broadcast};
use tracing::{error, info, warn};

use crate::crypto::CryptoService;
use crate::db::{SqliteTaskStore, mark_task_started, update_task_status};
use crate::error::{ApiError, ApiResult};

const RECENT_EVENT_BUFFER_SIZE: usize = 200;
const BROADCAST_CAPACITY: usize = 512;

/// SSE 推送的事件信封（带单调序号与时间戳，便于前端去重和断线补齐）
#[derive(Debug, Clone, Serialize)]
pub struct JobEventEnvelope {
    pub seq: u64,
    pub timestamp: u64,
    pub event: SendEvent,
}

/// 单个运行中任务的实时状态快照
#[derive(Debug, Clone, Serialize)]
pub struct JobRuntimeSnapshot {
    pub task_id: String,
    pub account_id: String,
    pub state: EngineState,
    pub total: usize,
    pub sent: u64,
    pub skipped: u64,
    pub failed: u64,
    pub interval_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_item_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_prompt: Option<InteractionPrompt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_summary: Option<RunSummary>,
    pub last_seq: u64,
}

/// SSE 连接建立时首次下发的完整快照（含最近日志，避免断线重连丢状态）
#[derive(Debug, Clone, Serialize)]
pub struct SseInitialSnapshot {
    pub active: bool,
    pub runtime: JobRuntimeSnapshot,
    pub recent_events: Vec<JobEventEnvelope>,
}

struct RuntimeInner {
    snapshot: JobRuntimeSnapshot,
    recent_events: VecDeque<JobEventEnvelope>,
}

struct ActiveJob {
    task_id: String,
    owner_id: String,
    account_id: String,
    bili_mid: Option<i64>,
    handle: SendHandle,
    broadcaster: broadcast::Sender<JobEventEnvelope>,
    runtime: RwLock<RuntimeInner>,
    finished_notify: Arc<Notify>,
}

#[derive(Default)]
struct ManagerRegistry {
    active_jobs: HashMap<String, Arc<ActiveJob>>,
    /// account_id -> task_id
    account_locks: HashMap<String, String>,
    /// bili_mid -> task_id（防止不同账号记录绑定同一 B 站 UID 并发触发风控）
    mid_locks: HashMap<i64, String>,
}

/// 服务端后台任务调度器（严格按账号/UID 互斥、实时状态快照、SSE 扇出与优雅停机）
pub struct JobManager {
    registry: RwLock<ManagerRegistry>,
}

impl Default for JobManager {
    fn default() -> Self {
        Self::new()
    }
}

impl JobManager {
    pub fn new() -> Self {
        Self {
            registry: RwLock::new(ManagerRegistry::default()),
        }
    }

    /// 检查某任务当前是否正在活跃运行/暂停/挂起
    pub async fn is_task_active(&self, task_id: &str) -> bool {
        self.registry.read().await.active_jobs.contains_key(task_id)
    }

    /// 检查某 B 站账号当前被哪个任务占用
    pub async fn account_busy_task(&self, account_id: &str) -> Option<String> {
        self.registry
            .read()
            .await
            .account_locks
            .get(account_id)
            .cloned()
    }

    /// 获取某任务的实时运行快照（若当前未活跃返回 None）
    pub async fn get_runtime_snapshot(
        &self,
        task_id: &str,
        owner_id: &str,
    ) -> Option<JobRuntimeSnapshot> {
        let job = {
            let reg = self.registry.read().await;
            reg.active_jobs.get(task_id).cloned()
        }?;
        if job.owner_id != owner_id {
            return None;
        }
        let guard = job.runtime.read().await;
        Some(guard.snapshot.clone())
    }

    /// 启动任务：原子占用账号锁 -> 启动核心 `SendEngine` -> 启动事件观测与落库协程
    #[allow(clippy::too_many_arguments)]
    pub async fn start_job(
        self: &Arc<Self>,
        pool: SqlitePool,
        crypto: CryptoService,
        gateway: Arc<dyn DanmakuGateway>,
        task_id: String,
        owner_id: String,
        account_id: String,
        bili_mid: Option<i64>,
        options: SendOptions,
    ) -> ApiResult<JobRuntimeSnapshot> {
        let initial_snapshot = JobRuntimeSnapshot {
            task_id: task_id.clone(),
            account_id: account_id.clone(),
            state: EngineState::Running,
            total: 0,
            sent: 0,
            skipped: 0,
            failed: 0,
            interval_ms: options.interval_ms,
            current_item_id: None,
            pending_prompt: None,
            last_summary: None,
            last_seq: 0,
        };

        let store = Arc::new(SqliteTaskStore::new(pool.clone(), crypto, task_id.clone()));

        // 启动前先做一次快速凭据加载与非空检查，避免坏凭据返回 202
        let creds = dmsender_core::TaskStore::load_credentials(store.as_ref()).await?;
        dmsender_core::validate::validate_credentials(&creds)?;

        let (broadcaster, _) = broadcast::channel(BROADCAST_CAPACITY);
        let finished_notify = Arc::new(Notify::new());

        // 原子检查并占有 task 锁、account 锁与 B 站 UID 锁
        let running = {
            let mut reg = self.registry.write().await;

            if reg.active_jobs.contains_key(&task_id) {
                return Err(ApiError::conflict("该任务已在运行中"));
            }
            if let Some(other_task) = reg.account_locks.get(&account_id) {
                return Err(ApiError::conflict(format!(
                    "该 B 站账号正被任务 {other_task} 占用，为防并发触发风控请等待其完成或先停止"
                )));
            }
            if let Some(mid) = bili_mid
                && let Some(other_task) = reg.mid_locks.get(&mid)
            {
                return Err(ApiError::conflict(format!(
                    "该 B 站 UID({mid}) 正被任务 {other_task} 占用，为防同账号并发触发风控请稍后再试"
                )));
            }

            let running = SendEngine::new(gateway, store, options).spawn();

            let active = Arc::new(ActiveJob {
                task_id: task_id.clone(),
                owner_id,
                account_id: account_id.clone(),
                bili_mid,
                handle: running.handle.clone(),
                broadcaster,
                runtime: RwLock::new(RuntimeInner {
                    snapshot: initial_snapshot.clone(),
                    recent_events: VecDeque::with_capacity(RECENT_EVENT_BUFFER_SIZE),
                }),
                finished_notify: Arc::clone(&finished_notify),
            });

            reg.active_jobs.insert(task_id.clone(), Arc::clone(&active));
            reg.account_locks
                .insert(account_id.clone(), task_id.clone());
            if let Some(mid) = bili_mid {
                reg.mid_locks.insert(mid, task_id.clone());
            }

            if let Err(e) = mark_task_started(&pool, &task_id).await {
                // 回滚锁登记
                reg.active_jobs.remove(&task_id);
                reg.account_locks.remove(&account_id);
                if let Some(mid) = bili_mid {
                    reg.mid_locks.remove(&mid);
                }
                let _ = running.handle.stop();
                return Err(e.into());
            }

            (active, running)
        };

        let (active_job, mut running_task) = running;
        let manager = Arc::clone(self);

        tokio::spawn(async move {
            let mut seq = 0u64;
            let mut final_stop_reason: Option<StopReason> = None;

            while let Some(ev) = running_task.events.recv().await {
                seq += 1;
                let env = JobEventEnvelope {
                    seq,
                    timestamp: unix_timestamp_secs(),
                    event: ev.clone(),
                };

                let db_state_update: Option<(&'static str, Option<StopReason>)> = {
                    let mut rt = active_job.runtime.write().await;
                    rt.snapshot.last_seq = seq;
                    let mut db_update = None;

                    match &ev {
                        SendEvent::StateChanged { state } => {
                            rt.snapshot.state = *state;
                            db_update = match state {
                                EngineState::Running => Some(("running", None)),
                                EngineState::Paused => Some(("paused", None)),
                                EngineState::WaitingForAction => Some(("waiting_for_action", None)),
                                _ => None,
                            };
                        }
                        SendEvent::Started {
                            total, interval_ms, ..
                        } => {
                            rt.snapshot.total = *total;
                            rt.snapshot.interval_ms = *interval_ms;
                        }
                        SendEvent::ItemSending { id, .. } => {
                            rt.snapshot.current_item_id = Some(*id);
                        }
                        SendEvent::ItemSent { .. } => {
                            rt.snapshot.sent += 1;
                        }
                        SendEvent::ItemSkipped { .. } => {
                            rt.snapshot.skipped += 1;
                        }
                        SendEvent::ItemFailed { .. } => {
                            rt.snapshot.failed += 1;
                        }
                        SendEvent::IntervalUpdated { interval_ms } => {
                            rt.snapshot.interval_ms = *interval_ms;
                        }
                        SendEvent::WaitingForAction { prompt } => {
                            rt.snapshot.pending_prompt = Some(prompt.clone());
                        }
                        SendEvent::InteractionResolved { .. }
                        | SendEvent::ActionTimedOut { .. } => {
                            rt.snapshot.pending_prompt = None;
                        }
                        SendEvent::Finished { summary } => {
                            rt.snapshot.pending_prompt = None;
                            rt.snapshot.sent = summary.sent;
                            rt.snapshot.skipped = summary.skipped;
                            rt.snapshot.failed = summary.failed;
                            rt.snapshot.last_summary = Some(summary.clone());
                            final_stop_reason = Some(summary.stop_reason.clone());
                            let status_str = match summary.stop_reason {
                                StopReason::Completed | StopReason::NoPendingItems => "completed",
                                _ => "stopped",
                            };
                            db_update = Some((status_str, Some(summary.stop_reason.clone())));
                        }
                        _ => {}
                    }

                    if rt.recent_events.len() >= RECENT_EVENT_BUFFER_SIZE {
                        rt.recent_events.pop_front();
                    }
                    rt.recent_events.push_back(env.clone());
                    db_update
                };

                if let Some((status_str, reason)) = db_state_update
                    && let Err(e) =
                        update_task_status(&pool, &active_job.task_id, status_str, reason.as_ref())
                            .await
                {
                    warn!(task_id = %active_job.task_id, "更新任务状态失败: {e}");
                }

                let _ = active_job.broadcaster.send(env);
            }

            // 等待引擎主协程彻底退出
            match running_task.join.await {
                Ok(Ok(summary)) => {
                    info!(
                        task_id = %active_job.task_id,
                        sent = summary.sent,
                        skipped = summary.skipped,
                        failed = summary.failed,
                        reason = ?summary.stop_reason,
                        "后台发送任务结束"
                    );
                }
                Ok(Err(err)) => {
                    error!(task_id = %active_job.task_id, "发送引擎返回错误: {err}");
                    if final_stop_reason.is_none() {
                        let _ =
                            update_task_status(&pool, &active_job.task_id, "stopped", None).await;
                    }
                }
                Err(join_err) => {
                    error!(task_id = %active_job.task_id, "发送引擎协程异常终止: {join_err}");
                    let _ =
                        update_task_status(&pool, &active_job.task_id, "interrupted", None).await;
                }
            }

            // 无论成功/异常，彻底释放所有锁并通知等待方
            {
                let mut reg = manager.registry.write().await;
                reg.active_jobs.remove(&active_job.task_id);
                if reg.account_locks.get(&active_job.account_id) == Some(&active_job.task_id) {
                    reg.account_locks.remove(&active_job.account_id);
                }
                if let Some(mid) = active_job.bili_mid
                    && reg.mid_locks.get(&mid) == Some(&active_job.task_id)
                {
                    reg.mid_locks.remove(&mid);
                }
            }
            active_job.finished_notify.notify_waiters();
        });

        Ok(initial_snapshot)
    }

    async fn get_owned_active_job(
        &self,
        task_id: &str,
        owner_id: &str,
    ) -> ApiResult<Arc<ActiveJob>> {
        let reg = self.registry.read().await;
        let job = reg
            .active_jobs
            .get(task_id)
            .cloned()
            .ok_or_else(|| ApiError::conflict("该任务当前未在运行"))?;
        if job.owner_id != owner_id {
            return Err(ApiError::not_found("任务不存在"));
        }
        Ok(job)
    }

    pub async fn pause_job(&self, task_id: &str, owner_id: &str) -> ApiResult<()> {
        let job = self.get_owned_active_job(task_id, owner_id).await?;
        job.handle.pause()?;
        Ok(())
    }

    pub async fn resume_job(&self, task_id: &str, owner_id: &str) -> ApiResult<()> {
        let job = self.get_owned_active_job(task_id, owner_id).await?;
        job.handle.resume()?;
        Ok(())
    }

    pub async fn stop_job(&self, task_id: &str, owner_id: &str) -> ApiResult<()> {
        let job = self.get_owned_active_job(task_id, owner_id).await?;
        job.handle.stop()?;
        Ok(())
    }

    pub async fn update_interval(
        &self,
        task_id: &str,
        owner_id: &str,
        interval_ms: u64,
    ) -> ApiResult<()> {
        let job = self.get_owned_active_job(task_id, owner_id).await?;
        job.handle.update_interval(interval_ms)?;
        Ok(())
    }

    /// 向挂起等待人工回复的任务提交决策（带严格状态与 request_id 校验）
    pub async fn submit_action(
        &self,
        task_id: &str,
        owner_id: &str,
        request_id: u64,
        reply: InteractionReply,
    ) -> ApiResult<()> {
        let job = self.get_owned_active_job(task_id, owner_id).await?;

        // 先在 API 边界校验当前确有匹配的挂起请求，给前端明确 HTTP 错误码
        {
            let rt = job.runtime.read().await;
            let prompt = rt
                .snapshot
                .pending_prompt
                .as_ref()
                .ok_or_else(|| ApiError::conflict("该任务当前没有等待处理的人工交互请求"))?;

            if prompt.request_id != request_id {
                return Err(ApiError::conflict(format!(
                    "交互请求 ID 不匹配或已过期（当前等待 request_id={}）",
                    prompt.request_id
                )));
            }

            validate_reply_before_dispatch(&prompt.kind, &reply)?;
        }

        job.handle.resolve_interaction(request_id, reply)?;
        Ok(())
    }

    /// 订阅指定活跃任务的实时事件流（返回首帧快照 + 实时广播接收器，保证零事件丢失）
    pub async fn subscribe(
        &self,
        task_id: &str,
        owner_id: &str,
    ) -> Option<(SseInitialSnapshot, broadcast::Receiver<JobEventEnvelope>)> {
        let job = {
            let reg = self.registry.read().await;
            reg.active_jobs.get(task_id).cloned()
        }?;
        if job.owner_id != owner_id {
            return None;
        }

        // 先订阅再读快照，保证订阅点与快照之间不遗漏事件；SSE 端按 seq 去重
        let rx = job.broadcaster.subscribe();
        let initial = {
            let rt = job.runtime.read().await;
            SseInitialSnapshot {
                active: true,
                runtime: rt.snapshot.clone(),
                recent_events: rt.recent_events.iter().cloned().collect(),
            }
        };
        Some((initial, rx))
    }

    /// 优雅停机：向所有运行中任务下发 Stop 指令，并等待其在宽限时间内保存断点退出
    pub async fn shutdown_all(&self, grace_period: Duration) {
        let jobs: Vec<Arc<ActiveJob>> = {
            let reg = self.registry.read().await;
            reg.active_jobs.values().cloned().collect()
        };

        if jobs.is_empty() {
            return;
        }

        info!("正在优雅停止 {} 个运行中的发送任务...", jobs.len());
        let waiters: Vec<Arc<Notify>> = jobs
            .iter()
            .map(|j| {
                let _ = j.handle.stop();
                Arc::clone(&j.finished_notify)
            })
            .collect();

        let wait_all = async {
            for notify in waiters {
                notify.notified().await;
            }
        };

        if tokio::time::timeout(grace_period, wait_all).await.is_err() {
            warn!("部分任务在 {:?} 宽限期内未完全结束，强制退出", grace_period);
        } else {
            info!("所有发送任务已优雅停止并保存断点");
        }
    }
}

fn validate_reply_before_dispatch(
    kind: &InteractionKind,
    reply: &InteractionReply,
) -> ApiResult<()> {
    if matches!(reply, InteractionReply::Stop) {
        return Ok(());
    }
    match (kind, reply) {
        (InteractionKind::ReAuth { .. }, InteractionReply::UpdateCredentials { credentials }) => {
            dmsender_core::validate::validate_credentials(credentials)?;
            Ok(())
        }
        (InteractionKind::ReAuth { .. }, InteractionReply::ReloadCredentialsAndRetry) => Ok(()),
        (InteractionKind::Modify { .. }, InteractionReply::Skip) => Ok(()),
        (InteractionKind::Modify { .. }, InteractionReply::ModifyDanmaku { patch }) => {
            dmsender_core::validate::validate_danmaku_patch(patch)?;
            Ok(())
        }
        (InteractionKind::RetryExhausted { .. }, InteractionReply::ContinueRetry)
        | (InteractionKind::RetryExhausted { .. }, InteractionReply::Skip) => Ok(()),
        (InteractionKind::Fatal { .. }, InteractionReply::ContinueAfterFatal) => Ok(()),
        _ => Err(ApiError::invalid_input("当前挂起状态不支持该交互操作")),
    }
}
