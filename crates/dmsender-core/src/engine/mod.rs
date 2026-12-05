pub mod command;
pub mod event;

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::bili::{DanmakuGateway, SendError};
use crate::engine::command::{InteractionKind, InteractionPrompt, InteractionReply, SendCommand};
use crate::engine::event::{EngineState, RunSummary, SendEvent, StopReason};
use crate::error::{AppError, AppResult};
use crate::model::{
    AutoRetry, Credentials, DanmakuReceipt, DanmakuStatus, DanmakuTarget, DanmakuTask,
    InteractionMode, SendFrom, SendOptions, unix_timestamp_secs,
};
use crate::store::TaskStore;
use crate::validate::{validate_credentials, validate_danmaku_patch, validate_pool};

/// 运行中发送任务的控制句柄（线程安全，可克隆给 HTTP 路由、定时任务或键盘监听使用）
#[derive(Debug, Clone)]
pub struct SendHandle {
    cmd_tx: mpsc::UnboundedSender<SendCommand>,
}

impl SendHandle {
    pub fn pause(&self) -> AppResult<()> {
        self.send(SendCommand::Pause)
    }

    pub fn resume(&self) -> AppResult<()> {
        self.send(SendCommand::Resume)
    }

    pub fn stop(&self) -> AppResult<()> {
        self.send(SendCommand::Stop)
    }

    pub fn update_interval(&self, interval_ms: u64) -> AppResult<()> {
        self.send(SendCommand::UpdateInterval { interval_ms })
    }

    pub fn resolve_interaction(&self, request_id: u64, reply: InteractionReply) -> AppResult<()> {
        self.send(SendCommand::ResolveInteraction { request_id, reply })
    }

    pub fn is_closed(&self) -> bool {
        self.cmd_tx.is_closed()
    }

    fn send(&self, cmd: SendCommand) -> AppResult<()> {
        self.cmd_tx
            .send(cmd)
            .map_err(|_| AppError::Conflict("发送任务已结束，无法投递控制指令".to_string()))
    }
}

/// 启动后的后台发送任务句柄集合
pub struct RunningSendTask {
    pub handle: SendHandle,
    pub events: mpsc::UnboundedReceiver<SendEvent>,
    pub join: tokio::task::JoinHandle<AppResult<RunSummary>>,
}

/// 纯异步、事件驱动、严格保序的弹幕发送引擎
pub struct SendEngine<G: ?Sized, S: ?Sized> {
    gateway: Arc<G>,
    store: Arc<S>,
    options: SendOptions,
}

impl<G, S> SendEngine<G, S>
where
    G: DanmakuGateway + ?Sized + 'static,
    S: TaskStore + ?Sized + 'static,
{
    pub fn new(gateway: Arc<G>, store: Arc<S>, options: SendOptions) -> Self {
        Self {
            gateway,
            store,
            options,
        }
    }

    /// 在 Tokio 后台任务中启动引擎，返回控制句柄、有序事件流与 JoinHandle
    pub fn spawn(self) -> RunningSendTask {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let join = tokio::spawn(async move { self.run(cmd_rx, event_tx).await });
        RunningSendTask {
            handle: SendHandle { cmd_tx },
            events: event_rx,
            join,
        }
    }

    /// 在当前任务中运行引擎，使用调用方提供的控制通道与事件通道
    pub async fn run(
        self,
        cmd_rx: mpsc::UnboundedReceiver<SendCommand>,
        event_tx: mpsc::UnboundedSender<SendEvent>,
    ) -> AppResult<RunSummary> {
        let mut runner = EngineRunner {
            gateway: self.gateway,
            store: self.store,
            options: self.options.clone(),
            interval_ms: self.options.interval_ms,
            cmd_rx,
            event_tx,
            paused: false,
            stop_requested: false,
            cmd_closed: false,
            next_request_id: 1,
            state: EngineState::Idle,
        };
        runner.execute().await
    }
}

enum ControlBreak {
    Continue,
    Stop,
    ChannelClosed,
}

enum InteractionWaitOutcome {
    Replied(InteractionReply),
    Stopped,
    TimedOut,
    ChannelClosed,
}

enum ItemOutcome {
    Sent,
    Skipped,
    Failed,
    Stop { reason: StopReason, failed: bool },
}

enum RetryOutcome {
    Success(DanmakuReceipt),
    Skipped { reason: String },
    Stop { reason: StopReason, failed: bool },
    Reclassified(SendError),
}

struct EngineRunner<G: ?Sized, S: ?Sized> {
    gateway: Arc<G>,
    store: Arc<S>,
    options: SendOptions,
    interval_ms: u64,
    cmd_rx: mpsc::UnboundedReceiver<SendCommand>,
    event_tx: mpsc::UnboundedSender<SendEvent>,
    paused: bool,
    stop_requested: bool,
    cmd_closed: bool,
    next_request_id: u64,
    state: EngineState,
}

impl<G, S> EngineRunner<G, S>
where
    G: DanmakuGateway + ?Sized,
    S: TaskStore + ?Sized,
{
    fn emit(&self, event: SendEvent) {
        let _ = self.event_tx.send(event);
    }

    fn set_state(&mut self, next: EngineState) {
        if self.state != next {
            self.state = next;
            self.emit(SendEvent::StateChanged { state: next });
        }
    }

    fn finish(
        &mut self,
        total: usize,
        sent: u64,
        skipped: u64,
        failed: u64,
        stop_reason: StopReason,
    ) -> RunSummary {
        let final_state = match stop_reason {
            StopReason::Completed | StopReason::NoPendingItems => EngineState::Finished,
            _ => EngineState::Stopped,
        };
        self.set_state(final_state);
        let summary = RunSummary {
            total,
            sent,
            skipped,
            failed,
            stop_reason,
        };
        self.emit(SendEvent::Finished {
            summary: summary.clone(),
        });
        summary
    }

    async fn execute(&mut self) -> AppResult<RunSummary> {
        let snapshot = self.store.load_snapshot().await?;
        validate_pool(snapshot.pool)?;

        let mut creds = self.store.load_credentials().await?;
        validate_credentials(&creds)?;

        if matches!(self.options.send_from, Some(SendFrom::Beginning)) {
            self.store.reset_progress().await?;
        }

        let pending = snapshot.pending_danmakus_for(self.options.send_from.as_ref());
        let total = pending.len();
        if total == 0 {
            return Ok(self.finish(0, 0, 0, 0, StopReason::NoPendingItems));
        }

        let target = snapshot.target();
        self.set_state(EngineState::Running);
        self.emit(SendEvent::Started {
            total,
            interval_ms: self.interval_ms,
            retry_interval_ms: self.options.retry_interval_ms,
            auto_retry: self.options.auto_retry.clone(),
        });

        let mut sent = 0u64;
        let mut skipped = 0u64;
        let mut failed = 0u64;

        for (pos, dm) in pending.iter().enumerate() {
            match self.wait_if_paused().await {
                ControlBreak::Continue => {}
                ControlBreak::Stop => {
                    return Ok(self.finish(total, sent, skipped, failed, StopReason::UserStopped));
                }
                ControlBreak::ChannelClosed => {
                    return Ok(self.finish(
                        total,
                        sent,
                        skipped,
                        failed,
                        StopReason::CommandChannelClosed,
                    ));
                }
            }

            let index = pos + 1;
            self.emit(SendEvent::ItemSending {
                id: dm.id,
                index,
                total,
                mode: dm.mode,
                msg: dm.msg.clone(),
            });

            let initial_result = self.gateway.send_danmaku(&creds, &target, dm).await;

            // 请求结束后先处理期间到达的控制指令
            self.drain_commands();
            if self.stop_requested {
                match initial_result {
                    Ok(receipt) => {
                        self.store
                            .record_item_result(
                                dm.id,
                                DanmakuStatus::Sent {
                                    dmid: receipt.dmid,
                                    dmid_str: receipt.dmid_str.clone(),
                                    sent_at: unix_timestamp_secs(),
                                },
                                true,
                            )
                            .await?;
                        self.emit(SendEvent::ItemSent {
                            id: dm.id,
                            receipt,
                            was_retried: false,
                        });
                        sent += 1;
                    }
                    Err(err) => {
                        let code = err.code();
                        let message = err.message().to_string();
                        self.store
                            .record_item_result(
                                dm.id,
                                DanmakuStatus::Failed {
                                    code,
                                    message: message.clone(),
                                },
                                false,
                            )
                            .await?;
                        self.emit(SendEvent::ItemFailed {
                            id: dm.id,
                            code,
                            message,
                        });
                        failed += 1;
                    }
                }
                return Ok(self.finish(total, sent, skipped, failed, StopReason::UserStopped));
            }

            let outcome = self
                .handle_item_result(initial_result, dm, &mut creds, &target)
                .await?;

            match outcome {
                ItemOutcome::Sent => sent += 1,
                ItemOutcome::Skipped => skipped += 1,
                ItemOutcome::Failed => failed += 1,
                ItemOutcome::Stop {
                    reason,
                    failed: count_failed,
                } => {
                    if count_failed {
                        failed += 1;
                    }
                    return Ok(self.finish(total, sent, skipped, failed, reason));
                }
            }

            self.drain_commands();
            if self.stop_requested && pos + 1 < total {
                return Ok(self.finish(total, sent, skipped, failed, StopReason::UserStopped));
            }

            // 最后一条发送完成后不再等待发送间隔
            if pos + 1 < total && self.interval_ms > 0 {
                match self.sleep_with_control(self.interval_ms, true).await {
                    ControlBreak::Continue => {}
                    ControlBreak::Stop => {
                        return Ok(self.finish(
                            total,
                            sent,
                            skipped,
                            failed,
                            StopReason::UserStopped,
                        ));
                    }
                    ControlBreak::ChannelClosed => {
                        return Ok(self.finish(
                            total,
                            sent,
                            skipped,
                            failed,
                            StopReason::CommandChannelClosed,
                        ));
                    }
                }
            }
        }

        Ok(self.finish(total, sent, skipped, failed, StopReason::Completed))
    }

    async fn handle_item_result(
        &mut self,
        initial_result: Result<DanmakuReceipt, SendError>,
        dm: &DanmakuTask,
        creds: &mut Credentials,
        target: &DanmakuTarget,
    ) -> AppResult<ItemOutcome> {
        let mut current_dm = dm.clone();
        let mut modified_any = false;
        let mut current_result = initial_result;
        let mut was_retried = false;

        loop {
            match current_result {
                Ok(receipt) => {
                    if modified_any {
                        self.store.update_danmaku(current_dm.clone()).await?;
                    }
                    self.store
                        .record_item_result(
                            dm.id,
                            DanmakuStatus::Sent {
                                dmid: receipt.dmid,
                                dmid_str: receipt.dmid_str.clone(),
                                sent_at: unix_timestamp_secs(),
                            },
                            true,
                        )
                        .await?;
                    self.emit(SendEvent::ItemSent {
                        id: dm.id,
                        receipt,
                        was_retried,
                    });
                    return Ok(ItemOutcome::Sent);
                }

                Err(SendError::Fatal { code, message }) => {
                    self.store
                        .record_item_result(
                            dm.id,
                            DanmakuStatus::Failed {
                                code,
                                message: message.clone(),
                            },
                            false,
                        )
                        .await?;
                    self.emit(SendEvent::ItemFailed {
                        id: dm.id,
                        code,
                        message: message.clone(),
                    });

                    if self.options.mode == InteractionMode::Auto {
                        return Ok(ItemOutcome::Stop {
                            reason: StopReason::FatalError { code, message },
                            failed: true,
                        });
                    }

                    match self
                        .await_interaction(
                            dm.id,
                            InteractionKind::Fatal {
                                code,
                                message: message.clone(),
                            },
                        )
                        .await
                    {
                        InteractionWaitOutcome::Replied(InteractionReply::ContinueAfterFatal) => {
                            return Ok(ItemOutcome::Failed);
                        }
                        InteractionWaitOutcome::Replied(InteractionReply::Stop) => {
                            return Ok(ItemOutcome::Stop {
                                reason: StopReason::FatalError { code, message },
                                failed: true,
                            });
                        }
                        InteractionWaitOutcome::Stopped => {
                            return Ok(ItemOutcome::Stop {
                                reason: StopReason::UserStopped,
                                failed: true,
                            });
                        }
                        InteractionWaitOutcome::TimedOut => {
                            return Ok(ItemOutcome::Stop {
                                reason: StopReason::ActionTimeout,
                                failed: true,
                            });
                        }
                        InteractionWaitOutcome::ChannelClosed => {
                            return Ok(ItemOutcome::Stop {
                                reason: StopReason::CommandChannelClosed,
                                failed: true,
                            });
                        }
                        InteractionWaitOutcome::Replied(_) => unreachable!("validated reply"),
                    }
                }

                Err(SendError::ReAuth { code, message }) => {
                    if self.options.mode == InteractionMode::Auto {
                        self.store
                            .record_item_result(
                                dm.id,
                                DanmakuStatus::Failed {
                                    code,
                                    message: message.clone(),
                                },
                                false,
                            )
                            .await?;
                        self.emit(SendEvent::ItemFailed {
                            id: dm.id,
                            code,
                            message: message.clone(),
                        });
                        return Ok(ItemOutcome::Stop {
                            reason: StopReason::ReAuthRequired { code, message },
                            failed: true,
                        });
                    }

                    match self
                        .await_interaction(
                            dm.id,
                            InteractionKind::ReAuth {
                                code,
                                message: message.clone(),
                            },
                        )
                        .await
                    {
                        InteractionWaitOutcome::Replied(InteractionReply::UpdateCredentials {
                            credentials: new_creds,
                        }) => {
                            self.store.update_credentials(new_creds.clone()).await?;
                            *creds = new_creds;
                            self.emit(SendEvent::CredentialsUpdated);
                            was_retried = true;
                            current_result =
                                self.gateway.send_danmaku(creds, target, &current_dm).await;
                            self.drain_commands();
                            if self.stop_requested {
                                return self
                                    .finalize_in_flight_stop(
                                        current_result,
                                        dm.id,
                                        &current_dm,
                                        modified_any,
                                    )
                                    .await;
                            }
                            continue;
                        }
                        InteractionWaitOutcome::Replied(
                            InteractionReply::ReloadCredentialsAndRetry,
                        ) => {
                            let reloaded = self.store.load_credentials().await?;
                            validate_credentials(&reloaded)?;
                            *creds = reloaded;
                            self.emit(SendEvent::CredentialsUpdated);
                            was_retried = true;
                            current_result =
                                self.gateway.send_danmaku(creds, target, &current_dm).await;
                            self.drain_commands();
                            if self.stop_requested {
                                return self
                                    .finalize_in_flight_stop(
                                        current_result,
                                        dm.id,
                                        &current_dm,
                                        modified_any,
                                    )
                                    .await;
                            }
                            continue;
                        }
                        InteractionWaitOutcome::Replied(InteractionReply::Stop)
                        | InteractionWaitOutcome::Stopped => {
                            return Ok(ItemOutcome::Stop {
                                reason: StopReason::UserStopped,
                                failed: false,
                            });
                        }
                        InteractionWaitOutcome::TimedOut => {
                            return Ok(ItemOutcome::Stop {
                                reason: StopReason::ActionTimeout,
                                failed: false,
                            });
                        }
                        InteractionWaitOutcome::ChannelClosed => {
                            return Ok(ItemOutcome::Stop {
                                reason: StopReason::CommandChannelClosed,
                                failed: false,
                            });
                        }
                        InteractionWaitOutcome::Replied(_) => unreachable!("validated reply"),
                    }
                }

                Err(SendError::Retry { code, message }) => {
                    match self
                        .retry_loop(code, message, &current_dm, creds, target)
                        .await
                    {
                        RetryOutcome::Success(receipt) => {
                            was_retried = true;
                            current_result = Ok(receipt);
                            continue;
                        }
                        RetryOutcome::Skipped { reason } => {
                            self.store
                                .record_item_result(
                                    dm.id,
                                    DanmakuStatus::Skipped {
                                        reason: reason.clone(),
                                    },
                                    true,
                                )
                                .await?;
                            self.emit(SendEvent::ItemSkipped { id: dm.id, reason });
                            return Ok(ItemOutcome::Skipped);
                        }
                        RetryOutcome::Stop { reason, failed } => {
                            return Ok(ItemOutcome::Stop { reason, failed });
                        }
                        RetryOutcome::Reclassified(new_err) => {
                            self.emit(SendEvent::ErrorReclassified {
                                id: dm.id,
                                error: new_err.clone(),
                            });
                            was_retried = true;
                            current_result = Err(new_err);
                            continue;
                        }
                    }
                }

                Err(SendError::Modify { code, message }) => {
                    if self.options.mode == InteractionMode::Auto {
                        let reason = format!("自动模式跳过弹幕内容异常 [{code}] {message}");
                        self.store
                            .record_item_result(
                                dm.id,
                                DanmakuStatus::Skipped {
                                    reason: reason.clone(),
                                },
                                true,
                            )
                            .await?;
                        self.emit(SendEvent::ItemSkipped { id: dm.id, reason });
                        return Ok(ItemOutcome::Skipped);
                    }

                    match self
                        .await_interaction(
                            dm.id,
                            InteractionKind::Modify {
                                code,
                                message: message.clone(),
                                danmaku: current_dm.clone(),
                            },
                        )
                        .await
                    {
                        InteractionWaitOutcome::Replied(InteractionReply::Skip) => {
                            let reason = format!("用户跳过 [{code}] {message}");
                            self.store
                                .record_item_result(
                                    dm.id,
                                    DanmakuStatus::Skipped {
                                        reason: reason.clone(),
                                    },
                                    true,
                                )
                                .await?;
                            self.emit(SendEvent::ItemSkipped { id: dm.id, reason });
                            return Ok(ItemOutcome::Skipped);
                        }
                        InteractionWaitOutcome::Replied(InteractionReply::ModifyDanmaku {
                            patch,
                        }) => {
                            current_dm.apply_patch(patch);
                            modified_any = true;
                            was_retried = true;
                            current_result =
                                self.gateway.send_danmaku(creds, target, &current_dm).await;
                            self.drain_commands();
                            if self.stop_requested {
                                return self
                                    .finalize_in_flight_stop(
                                        current_result,
                                        dm.id,
                                        &current_dm,
                                        modified_any,
                                    )
                                    .await;
                            }
                            continue;
                        }
                        InteractionWaitOutcome::Replied(InteractionReply::Stop)
                        | InteractionWaitOutcome::Stopped => {
                            return Ok(ItemOutcome::Stop {
                                reason: StopReason::UserStopped,
                                failed: false,
                            });
                        }
                        InteractionWaitOutcome::TimedOut => {
                            return Ok(ItemOutcome::Stop {
                                reason: StopReason::ActionTimeout,
                                failed: false,
                            });
                        }
                        InteractionWaitOutcome::ChannelClosed => {
                            return Ok(ItemOutcome::Stop {
                                reason: StopReason::CommandChannelClosed,
                                failed: false,
                            });
                        }
                        InteractionWaitOutcome::Replied(_) => unreachable!("validated reply"),
                    }
                }
            }
        }
    }

    async fn finalize_in_flight_stop(
        &mut self,
        result: Result<DanmakuReceipt, SendError>,
        dm_id: u64,
        current_dm: &DanmakuTask,
        modified_any: bool,
    ) -> AppResult<ItemOutcome> {
        match result {
            Ok(receipt) => {
                if modified_any {
                    self.store.update_danmaku(current_dm.clone()).await?;
                }
                self.store
                    .record_item_result(
                        dm_id,
                        DanmakuStatus::Sent {
                            dmid: receipt.dmid,
                            dmid_str: receipt.dmid_str.clone(),
                            sent_at: unix_timestamp_secs(),
                        },
                        true,
                    )
                    .await?;
                self.emit(SendEvent::ItemSent {
                    id: dm_id,
                    receipt,
                    was_retried: true,
                });
                // 本条已发送成功，外层计入 sent 后立即退出
                // 注意：这里通过直接标记 stop_requested 让外层在下一条前停下，但为了确保立即停止
                // 且准确统计 sent，我们直接返回 Sent，并在主循环的下一次间隔/pause 检查中立刻 Stop！
                Ok(ItemOutcome::Sent)
            }
            Err(err) => {
                let code = err.code();
                let message = err.message().to_string();
                self.store
                    .record_item_result(
                        dm_id,
                        DanmakuStatus::Failed {
                            code,
                            message: message.clone(),
                        },
                        false,
                    )
                    .await?;
                self.emit(SendEvent::ItemFailed {
                    id: dm_id,
                    code,
                    message,
                });
                Ok(ItemOutcome::Stop {
                    reason: StopReason::UserStopped,
                    failed: true,
                })
            }
        }
    }

    async fn retry_loop(
        &mut self,
        initial_code: i32,
        initial_message: String,
        dm: &DanmakuTask,
        creds: &Credentials,
        target: &DanmakuTarget,
    ) -> RetryOutcome {
        let wait_ms = self.options.retry_interval_ms;

        match self.options.auto_retry {
            AutoRetry::Infinite => {
                let mut attempt = 1u64;
                let mut last_code = initial_code;
                let mut last_message = initial_message;

                loop {
                    self.emit(SendEvent::ItemRetrying {
                        id: dm.id,
                        attempt,
                        max_attempts: None,
                        code: last_code,
                        message: last_message.clone(),
                        wait_ms,
                    });

                    match self.sleep_with_control(wait_ms, false).await {
                        ControlBreak::Continue => {}
                        ControlBreak::Stop => {
                            return RetryOutcome::Stop {
                                reason: StopReason::UserStopped,
                                failed: false,
                            };
                        }
                        ControlBreak::ChannelClosed => {
                            return RetryOutcome::Stop {
                                reason: StopReason::CommandChannelClosed,
                                failed: false,
                            };
                        }
                    }

                    match self.gateway.send_danmaku(creds, target, dm).await {
                        Ok(receipt) => return RetryOutcome::Success(receipt),
                        Err(SendError::Retry { code, message }) => {
                            last_code = code;
                            last_message = message;
                        }
                        Err(other) => return RetryOutcome::Reclassified(other),
                    }

                    self.drain_commands();
                    if self.stop_requested {
                        return RetryOutcome::Stop {
                            reason: StopReason::UserStopped,
                            failed: false,
                        };
                    }

                    attempt += 1;
                }
            }

            AutoRetry::Finite { attempts } => {
                let mut last_code = initial_code;
                let mut last_message = initial_message;

                loop {
                    for attempt in 1..=attempts {
                        self.emit(SendEvent::ItemRetrying {
                            id: dm.id,
                            attempt: u64::from(attempt),
                            max_attempts: Some(attempts),
                            code: last_code,
                            message: last_message.clone(),
                            wait_ms,
                        });

                        match self.sleep_with_control(wait_ms, false).await {
                            ControlBreak::Continue => {}
                            ControlBreak::Stop => {
                                return RetryOutcome::Stop {
                                    reason: StopReason::UserStopped,
                                    failed: false,
                                };
                            }
                            ControlBreak::ChannelClosed => {
                                return RetryOutcome::Stop {
                                    reason: StopReason::CommandChannelClosed,
                                    failed: false,
                                };
                            }
                        }

                        match self.gateway.send_danmaku(creds, target, dm).await {
                            Ok(receipt) => return RetryOutcome::Success(receipt),
                            Err(SendError::Retry { code, message }) => {
                                last_code = code;
                                last_message = message;
                            }
                            Err(other) => return RetryOutcome::Reclassified(other),
                        }

                        self.drain_commands();
                        if self.stop_requested {
                            return RetryOutcome::Stop {
                                reason: StopReason::UserStopped,
                                failed: false,
                            };
                        }
                    }

                    if self.options.mode == InteractionMode::Auto {
                        return RetryOutcome::Skipped {
                            reason: format!(
                                "自动模式：{attempts} 次重试均失败 [{last_code}] {last_message}"
                            ),
                        };
                    }

                    match self
                        .await_interaction(
                            dm.id,
                            InteractionKind::RetryExhausted {
                                attempts,
                                last_code,
                                last_message: last_message.clone(),
                            },
                        )
                        .await
                    {
                        InteractionWaitOutcome::Replied(InteractionReply::ContinueRetry) => {
                            continue;
                        }
                        InteractionWaitOutcome::Replied(InteractionReply::Skip) => {
                            return RetryOutcome::Skipped {
                                reason: format!(
                                    "用户跳过：{attempts} 次重试均失败 [{last_code}] {last_message}"
                                ),
                            };
                        }
                        InteractionWaitOutcome::Replied(InteractionReply::Stop)
                        | InteractionWaitOutcome::Stopped => {
                            return RetryOutcome::Stop {
                                reason: StopReason::UserStopped,
                                failed: false,
                            };
                        }
                        InteractionWaitOutcome::TimedOut => {
                            return RetryOutcome::Stop {
                                reason: StopReason::ActionTimeout,
                                failed: false,
                            };
                        }
                        InteractionWaitOutcome::ChannelClosed => {
                            return RetryOutcome::Stop {
                                reason: StopReason::CommandChannelClosed,
                                failed: false,
                            };
                        }
                        InteractionWaitOutcome::Replied(_) => unreachable!("validated reply"),
                    }
                }
            }
        }
    }

    fn drain_commands(&mut self) {
        if self.cmd_closed {
            return;
        }
        loop {
            match self.cmd_rx.try_recv() {
                Ok(cmd) => self.apply_background_command(cmd),
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    self.cmd_closed = true;
                    break;
                }
            }
        }
    }

    fn apply_background_command(&mut self, cmd: SendCommand) {
        match cmd {
            SendCommand::Pause => {
                self.paused = true;
            }
            SendCommand::Resume => {
                self.paused = false;
            }
            SendCommand::Stop => {
                self.stop_requested = true;
            }
            SendCommand::UpdateInterval { interval_ms } => {
                self.interval_ms = interval_ms;
                self.emit(SendEvent::IntervalUpdated { interval_ms });
            }
            SendCommand::ResolveInteraction { request_id, .. } => {
                self.emit(SendEvent::Warning {
                    message: format!("忽略非挂起状态下收到的交互回复 (request_id={request_id})"),
                });
            }
        }
    }

    async fn wait_if_paused(&mut self) -> ControlBreak {
        self.drain_commands();
        if self.stop_requested {
            return ControlBreak::Stop;
        }
        if !self.paused {
            return ControlBreak::Continue;
        }
        if self.cmd_closed {
            return ControlBreak::ChannelClosed;
        }

        self.set_state(EngineState::Paused);
        self.emit(SendEvent::Paused);

        while self.paused {
            match self.cmd_rx.recv().await {
                Some(SendCommand::Resume) => {
                    self.paused = false;
                    self.set_state(EngineState::Running);
                    self.emit(SendEvent::Resumed);
                }
                Some(SendCommand::Stop) => {
                    self.stop_requested = true;
                    return ControlBreak::Stop;
                }
                Some(SendCommand::UpdateInterval { interval_ms }) => {
                    self.interval_ms = interval_ms;
                    self.emit(SendEvent::IntervalUpdated { interval_ms });
                }
                Some(SendCommand::Pause) => {}
                Some(SendCommand::ResolveInteraction { request_id, .. }) => {
                    self.emit(SendEvent::Warning {
                        message: format!(
                            "忽略暂停状态下收到的非挂起交互回复 (request_id={request_id})"
                        ),
                    });
                }
                None => {
                    self.cmd_closed = true;
                    return ControlBreak::ChannelClosed;
                }
            }
        }

        ControlBreak::Continue
    }

    /// 零轮询可中断睡眠：支持即时响应 Pause / Resume / Stop / 动态调整发送间隔
    async fn sleep_with_control(
        &mut self,
        duration_ms: u64,
        is_send_interval: bool,
    ) -> ControlBreak {
        match self.wait_if_paused().await {
            ControlBreak::Continue => {}
            other => return other,
        }

        let mut target = if is_send_interval {
            Duration::from_millis(self.interval_ms)
        } else {
            Duration::from_millis(duration_ms)
        };
        let mut elapsed = Duration::ZERO;

        while elapsed < target {
            let remaining = target.saturating_sub(elapsed);
            let started = Instant::now();

            if self.cmd_closed {
                tokio::time::sleep(remaining).await;
                break;
            }

            tokio::select! {
                _ = tokio::time::sleep(remaining) => {
                    break;
                }
                maybe_cmd = self.cmd_rx.recv() => {
                    elapsed = elapsed.saturating_add(started.elapsed());
                    match maybe_cmd {
                        Some(SendCommand::Stop) => {
                            self.stop_requested = true;
                            return ControlBreak::Stop;
                        }
                        Some(SendCommand::Pause) => {
                            self.paused = true;
                            match self.wait_if_paused().await {
                                ControlBreak::Continue => {
                                    if is_send_interval {
                                        target = Duration::from_millis(self.interval_ms);
                                    }
                                }
                                other => return other,
                            }
                        }
                        Some(SendCommand::Resume) => {
                            self.paused = false;
                        }
                        Some(SendCommand::UpdateInterval { interval_ms }) => {
                            self.interval_ms = interval_ms;
                            self.emit(SendEvent::IntervalUpdated { interval_ms });
                            if is_send_interval {
                                target = Duration::from_millis(interval_ms);
                            }
                        }
                        Some(SendCommand::ResolveInteraction { request_id, .. }) => {
                            self.emit(SendEvent::Warning {
                                message: format!("忽略等待期间收到的过期交互回复 (request_id={request_id})"),
                            });
                        }
                        None => {
                            self.cmd_closed = true;
                        }
                    }
                }
            }
        }

        self.wait_if_paused().await
    }

    /// 实时挂起等待人工回复，支持超时退出并保留断点
    async fn await_interaction(
        &mut self,
        danmaku_id: u64,
        kind: InteractionKind,
    ) -> InteractionWaitOutcome {
        if self.stop_requested {
            return InteractionWaitOutcome::Stopped;
        }
        if self.cmd_closed {
            return InteractionWaitOutcome::ChannelClosed;
        }

        let request_id = self.next_request_id;
        self.next_request_id += 1;

        let timeout_ms = self.options.action_timeout_ms;
        let prompt = InteractionPrompt {
            request_id,
            danmaku_id,
            kind: kind.clone(),
            timeout_ms,
        };

        self.set_state(EngineState::WaitingForAction);
        self.emit(SendEvent::WaitingForAction { prompt });

        let deadline = timeout_ms.map(|ms| Instant::now() + Duration::from_millis(ms));

        loop {
            let maybe_cmd = match deadline {
                Some(dl) => {
                    tokio::select! {
                        _ = tokio::time::sleep_until(dl) => {
                            self.emit(SendEvent::ActionTimedOut { request_id, danmaku_id });
                            return InteractionWaitOutcome::TimedOut;
                        }
                        cmd = self.cmd_rx.recv() => cmd,
                    }
                }
                None => self.cmd_rx.recv().await,
            };

            match maybe_cmd {
                None => {
                    self.cmd_closed = true;
                    return InteractionWaitOutcome::ChannelClosed;
                }
                Some(SendCommand::Stop) => {
                    self.stop_requested = true;
                    return InteractionWaitOutcome::Stopped;
                }
                Some(SendCommand::Pause) => {
                    self.paused = true;
                }
                Some(SendCommand::Resume) => {
                    self.paused = false;
                }
                Some(SendCommand::UpdateInterval { interval_ms }) => {
                    self.interval_ms = interval_ms;
                    self.emit(SendEvent::IntervalUpdated { interval_ms });
                }
                Some(SendCommand::ResolveInteraction {
                    request_id: reply_id,
                    reply,
                }) => {
                    if reply_id != request_id {
                        self.emit(SendEvent::Warning {
                            message: format!(
                                "忽略不匹配的交互回复: 期望 request_id={request_id}, 实际={reply_id}"
                            ),
                        });
                        continue;
                    }

                    if let Err(reason) = validate_reply_for_kind(&kind, &reply) {
                        self.emit(SendEvent::Warning { message: reason });
                        continue;
                    }

                    self.emit(SendEvent::InteractionResolved {
                        request_id,
                        danmaku_id,
                    });
                    self.set_state(EngineState::Running);
                    return InteractionWaitOutcome::Replied(reply);
                }
            }
        }
    }
}

fn validate_reply_for_kind(kind: &InteractionKind, reply: &InteractionReply) -> Result<(), String> {
    if matches!(reply, InteractionReply::Stop) {
        return Ok(());
    }

    match (kind, reply) {
        (InteractionKind::ReAuth { .. }, InteractionReply::UpdateCredentials { credentials }) => {
            validate_credentials(credentials).map_err(|e| format!("提交的新凭据无效: {e}"))
        }
        (InteractionKind::ReAuth { .. }, InteractionReply::ReloadCredentialsAndRetry) => Ok(()),
        (InteractionKind::Modify { .. }, InteractionReply::Skip) => Ok(()),
        (InteractionKind::Modify { .. }, InteractionReply::ModifyDanmaku { patch }) => {
            validate_danmaku_patch(patch).map_err(|e| format!("提交的弹幕修改参数无效: {e}"))
        }
        (InteractionKind::RetryExhausted { .. }, InteractionReply::ContinueRetry)
        | (InteractionKind::RetryExhausted { .. }, InteractionReply::Skip) => Ok(()),
        (InteractionKind::Fatal { .. }, InteractionReply::ContinueAfterFatal) => Ok(()),
        _ => Err("当前挂起状态不支持该交互操作".to_string()),
    }
}
