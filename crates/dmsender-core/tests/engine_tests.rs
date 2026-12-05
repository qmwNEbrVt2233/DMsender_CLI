use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dmsender_core::bili::BoxFuture;
use dmsender_core::{
    AutoRetry, Credentials, DanmakuGateway, DanmakuPatch, DanmakuReceipt, DanmakuStatus,
    DanmakuTarget, DanmakuTask, InMemoryTaskStore, InteractionKind, InteractionMode,
    InteractionReply, JsonFileTaskStore, SendEngine, SendError, SendEvent, SendFrom, SendOptions,
    StopReason, TaskFile, TaskSnapshot,
};

type ScriptedFn =
    Box<dyn Fn(&Credentials, &DanmakuTask) -> Result<DanmakuReceipt, SendError> + Send + Sync>;

struct MockGateway {
    responses: Mutex<VecDeque<ScriptedFn>>,
    sent_log: Mutex<Vec<(u64, String, String)>>, // (id, msg, sessdata)
}

impl MockGateway {
    fn from_results(results: Vec<Result<DanmakuReceipt, SendError>>) -> Self {
        let responses = results
            .into_iter()
            .map(|res| -> ScriptedFn { Box::new(move |_, _| res.clone()) })
            .collect();
        Self {
            responses: Mutex::new(responses),
            sent_log: Mutex::new(Vec::new()),
        }
    }

    fn from_handlers(handlers: Vec<ScriptedFn>) -> Self {
        Self {
            responses: Mutex::new(handlers.into_iter().collect()),
            sent_log: Mutex::new(Vec::new()),
        }
    }

    fn sent_log(&self) -> Vec<(u64, String, String)> {
        self.sent_log.lock().unwrap().clone()
    }
}

impl DanmakuGateway for MockGateway {
    fn send_danmaku<'a>(
        &'a self,
        creds: &'a Credentials,
        _target: &'a DanmakuTarget,
        dm: &'a DanmakuTask,
    ) -> BoxFuture<'a, Result<DanmakuReceipt, SendError>> {
        self.sent_log
            .lock()
            .unwrap()
            .push((dm.id, dm.msg.clone(), creds.sessdata.clone()));
        let handler = self.responses.lock().unwrap().pop_front();
        let res = match handler {
            Some(f) => f(creds, dm),
            None => Ok(DanmakuReceipt {
                dmid: Some(1000 + dm.id),
                dmid_str: Some((1000 + dm.id).to_string()),
            }),
        };
        Box::pin(async move { res })
    }
}

fn make_danmaku(id: u64, msg: &str) -> DanmakuTask {
    DanmakuTask {
        id,
        mode: 1,
        msg: msg.to_string(),
        progress: id * 1000,
        color: 16_777_215,
        fontsize: 25,
        status: DanmakuStatus::Pending,
    }
}

fn make_snapshot(danmakus: Vec<DanmakuTask>) -> TaskSnapshot {
    TaskSnapshot {
        created_at: 1_700_000_000,
        last_progress_id: None,
        bvid: "BV1xx411c7mD".to_string(),
        cid: 123456,
        title: "test video".to_string(),
        pool: 1,
        danmakus,
    }
}

#[tokio::test]
async fn test_strict_order_and_dmid_recording() {
    // 故意乱序放入，验证引擎按 ID 严格升序发送并记录每条 dmid 与断点
    let snapshot = make_snapshot(vec![
        make_danmaku(3, "third"),
        make_danmaku(1, "first"),
        make_danmaku(2, "second"),
    ]);
    let store = Arc::new(InMemoryTaskStore::new(
        snapshot,
        Credentials::new("sess1", "csrf1"),
    ));
    let gateway = Arc::new(MockGateway::from_results(vec![
        Ok(DanmakuReceipt {
            dmid: Some(9001),
            dmid_str: Some("9001".to_string()),
        }),
        Ok(DanmakuReceipt {
            dmid: Some(9002),
            dmid_str: Some("9002".to_string()),
        }),
        Ok(DanmakuReceipt {
            dmid: Some(9003),
            dmid_str: Some("9003".to_string()),
        }),
    ]));

    let options = SendOptions {
        mode: InteractionMode::Auto,
        interval_ms: 0,
        ..Default::default()
    };

    let running = SendEngine::new(Arc::clone(&gateway), Arc::clone(&store), options).spawn();
    // 即使在 Auto 模式下丢弃 handle，引擎也应顺利跑完不中断
    drop(running.handle);

    let summary = running.join.await.unwrap().unwrap();
    assert_eq!(summary.sent, 3);
    assert_eq!(summary.skipped, 0);
    assert_eq!(summary.failed, 0);
    assert_eq!(summary.stop_reason, StopReason::Completed);

    let log = gateway.sent_log();
    assert_eq!(
        log.iter().map(|(id, _, _)| *id).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );

    let final_snap = store.snapshot().await;
    assert_eq!(final_snap.last_progress_id, Some(3));
    let dm2 = final_snap.danmakus.iter().find(|d| d.id == 2).unwrap();
    assert!(matches!(
        dm2.status,
        DanmakuStatus::Sent {
            dmid: Some(9002),
            ..
        }
    ));
}

#[tokio::test]
async fn test_interactive_modify_suspends_and_preserves_order() {
    let snapshot = make_snapshot(vec![make_danmaku(1, "bad_word"), make_danmaku(2, "second")]);
    let store = Arc::new(InMemoryTaskStore::new(
        snapshot,
        Credentials::new("sess1", "csrf1"),
    ));
    let gateway = Arc::new(MockGateway::from_handlers(vec![
        Box::new(|_, dm| {
            assert_eq!(dm.msg, "bad_word");
            Err(SendError::Modify {
                code: 36701,
                message: "敏感词".to_string(),
            })
        }),
        Box::new(|_, dm| {
            assert_eq!(dm.msg, "clean_word");
            Ok(DanmakuReceipt {
                dmid: Some(777),
                dmid_str: None,
            })
        }),
        Box::new(|_, dm| {
            assert_eq!(dm.id, 2);
            Ok(DanmakuReceipt {
                dmid: Some(778),
                dmid_str: None,
            })
        }),
    ]));

    let options = SendOptions {
        mode: InteractionMode::Interactive,
        interval_ms: 0,
        action_timeout_ms: Some(5_000),
        ..Default::default()
    };

    let mut running = SendEngine::new(Arc::clone(&gateway), Arc::clone(&store), options).spawn();

    while let Some(event) = running.events.recv().await {
        if let SendEvent::WaitingForAction { prompt } = event {
            assert_eq!(prompt.danmaku_id, 1);
            assert!(matches!(prompt.kind, InteractionKind::Modify { .. }));

            // 先发一个不匹配的 request_id，验证会被安全忽略且继续挂起
            running
                .handle
                .resolve_interaction(9999, InteractionReply::Skip)
                .unwrap();

            // 确认此时还没有偷偷发第 2 条弹幕（严格保序）
            assert_eq!(gateway.sent_log().len(), 1);

            running
                .handle
                .resolve_interaction(
                    prompt.request_id,
                    InteractionReply::ModifyDanmaku {
                        patch: DanmakuPatch {
                            mode: 1,
                            msg: "clean_word".to_string(),
                            progress: 1000,
                            color: 16_777_215,
                            fontsize: 25,
                        },
                    },
                )
                .unwrap();
        }
    }

    let summary = running.join.await.unwrap().unwrap();
    assert_eq!(summary.sent, 2);
    assert_eq!(summary.stop_reason, StopReason::Completed);

    let snap = store.snapshot().await;
    assert_eq!(snap.danmakus[0].msg, "clean_word");
    assert_eq!(snap.last_progress_id, Some(2));
}

#[tokio::test]
async fn test_interactive_reauth_updates_credentials_and_retries() {
    let snapshot = make_snapshot(vec![make_danmaku(1, "hello")]);
    let store = Arc::new(InMemoryTaskStore::new(
        snapshot,
        Credentials::new("expired_sess", "old_csrf"),
    ));
    let gateway = Arc::new(MockGateway::from_handlers(vec![
        Box::new(|creds, _| {
            assert_eq!(creds.sessdata, "expired_sess");
            Err(SendError::ReAuth {
                code: -101,
                message: "未登录".to_string(),
            })
        }),
        Box::new(|creds, _| {
            assert_eq!(creds.sessdata, "fresh_sess");
            assert_eq!(creds.csrf, "fresh_csrf");
            Ok(DanmakuReceipt {
                dmid: Some(555),
                dmid_str: None,
            })
        }),
    ]));

    let options = SendOptions {
        mode: InteractionMode::Interactive,
        interval_ms: 0,
        action_timeout_ms: Some(5_000),
        ..Default::default()
    };

    let mut running = SendEngine::new(Arc::clone(&gateway), Arc::clone(&store), options).spawn();

    while let Some(event) = running.events.recv().await {
        if let SendEvent::WaitingForAction { prompt } = event {
            assert!(matches!(
                prompt.kind,
                InteractionKind::ReAuth { code: -101, .. }
            ));
            running
                .handle
                .resolve_interaction(
                    prompt.request_id,
                    InteractionReply::UpdateCredentials {
                        credentials: Credentials::new("fresh_sess", "fresh_csrf"),
                    },
                )
                .unwrap();
        }
    }

    let summary = running.join.await.unwrap().unwrap();
    assert_eq!(summary.sent, 1);
    assert_eq!(summary.stop_reason, StopReason::Completed);
    assert_eq!(store.credentials().await.sessdata, "fresh_sess");
}

#[tokio::test]
async fn test_action_timeout_stops_cleanly_and_preserves_resume_checkpoint() {
    let snapshot = make_snapshot(vec![
        make_danmaku(1, "ok_first"),
        make_danmaku(2, "stuck_second"),
        make_danmaku(3, "third"),
    ]);
    let store = Arc::new(InMemoryTaskStore::new(
        snapshot,
        Credentials::new("sess1", "csrf1"),
    ));
    let gateway = Arc::new(MockGateway::from_results(vec![
        Ok(DanmakuReceipt {
            dmid: Some(1),
            dmid_str: None,
        }),
        Err(SendError::Modify {
            code: 36701,
            message: "需要修改".to_string(),
        }),
    ]));

    let options = SendOptions {
        mode: InteractionMode::Interactive,
        interval_ms: 0,
        action_timeout_ms: Some(60),
        ..Default::default()
    };

    let mut running = SendEngine::new(Arc::clone(&gateway), Arc::clone(&store), options).spawn();
    let mut saw_timeout_event = false;

    while let Some(event) = running.events.recv().await {
        if matches!(event, SendEvent::ActionTimedOut { danmaku_id: 2, .. }) {
            saw_timeout_event = true;
        }
    }

    let summary = running.join.await.unwrap().unwrap();
    assert!(saw_timeout_event);
    assert_eq!(summary.sent, 1);
    assert_eq!(summary.stop_reason, StopReason::ActionTimeout);

    // 断点停在 ID=1，不会推进到 ID=2，也不应发出 ID=3
    let snap = store.snapshot().await;
    assert_eq!(snap.last_progress_id, Some(1));
    assert_eq!(gateway.sent_log().len(), 2);

    // 断点续传：从上次进度继续时，第一条应是 ID=2，随后发 ID=3
    let gateway2 = Arc::new(MockGateway::from_results(vec![
        Ok(DanmakuReceipt {
            dmid: Some(2),
            dmid_str: None,
        }),
        Ok(DanmakuReceipt {
            dmid: Some(3),
            dmid_str: None,
        }),
    ]));
    let resume_opts = SendOptions {
        mode: InteractionMode::Auto,
        interval_ms: 0,
        send_from: Some(SendFrom::Last),
        ..Default::default()
    };
    let resumed = SendEngine::new(Arc::clone(&gateway2), Arc::clone(&store), resume_opts).spawn();
    let summary2 = resumed.join.await.unwrap().unwrap();
    assert_eq!(summary2.sent, 2);
    assert_eq!(summary2.stop_reason, StopReason::Completed);
    assert_eq!(
        gateway2
            .sent_log()
            .iter()
            .map(|(id, _, _)| *id)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
}

#[tokio::test]
async fn test_retry_reclassified_to_modify_and_auto_skipped() {
    let snapshot = make_snapshot(vec![make_danmaku(1, "flaky")]);
    let store = Arc::new(InMemoryTaskStore::new(
        snapshot,
        Credentials::new("sess1", "csrf1"),
    ));
    let gateway = Arc::new(MockGateway::from_results(vec![
        Err(SendError::Retry {
            code: 36703,
            message: "频率限制".to_string(),
        }),
        Err(SendError::Modify {
            code: 36702,
            message: "长度超限".to_string(),
        }),
    ]));

    let options = SendOptions {
        mode: InteractionMode::Auto,
        interval_ms: 0,
        retry_interval_ms: 5,
        auto_retry: AutoRetry::Finite { attempts: 3 },
        ..Default::default()
    };

    let mut running = SendEngine::new(gateway, Arc::clone(&store), options).spawn();
    let mut saw_reclassified = false;
    while let Some(ev) = running.events.recv().await {
        if matches!(ev, SendEvent::ErrorReclassified { id: 1, .. }) {
            saw_reclassified = true;
        }
    }

    let summary = running.join.await.unwrap().unwrap();
    assert!(saw_reclassified);
    assert_eq!(summary.skipped, 1);
    assert_eq!(summary.stop_reason, StopReason::Completed);
    assert_eq!(store.snapshot().await.last_progress_id, Some(1));
}

#[tokio::test]
async fn test_pause_resume_and_dynamic_interval_and_stop() {
    let snapshot = make_snapshot(vec![
        make_danmaku(1, "m1"),
        make_danmaku(2, "m2"),
        make_danmaku(3, "m3"),
    ]);
    let store = Arc::new(InMemoryTaskStore::new(
        snapshot,
        Credentials::new("sess1", "csrf1"),
    ));
    let gateway = Arc::new(MockGateway::from_results(vec![]));

    let options = SendOptions {
        mode: InteractionMode::Auto,
        interval_ms: 5_000, // 初始 5 秒，测试中动态改为 10ms 以即时唤醒
        ..Default::default()
    };

    let mut running = SendEngine::new(Arc::clone(&gateway), Arc::clone(&store), options).spawn();
    let handle = running.handle.clone();

    let mut saw_paused = false;
    let mut saw_resumed = false;

    let summary = tokio::time::timeout(Duration::from_millis(500), async {
        while let Some(ev) = running.events.recv().await {
            match ev {
                SendEvent::ItemSent { id: 1, .. } => {
                    // 发完第 1 条后暂停，然后动态把间隔调小再恢复
                    handle.pause().unwrap();
                }
                SendEvent::Paused => {
                    saw_paused = true;
                    handle.update_interval(10).unwrap();
                    handle.resume().unwrap();
                }
                SendEvent::Resumed => {
                    saw_resumed = true;
                }
                SendEvent::ItemSent { id: 2, .. } => {
                    // 发完第 2 条后停止，不应发出第 3 条
                    handle.stop().unwrap();
                }
                _ => {}
            }
        }
        running.join.await.unwrap().unwrap()
    })
    .await
    .expect("dynamic interval update during pause should wake up well under 500ms");

    assert!(saw_paused);
    assert!(saw_resumed);
    assert_eq!(summary.sent, 2);
    assert_eq!(summary.stop_reason, StopReason::UserStopped);
    assert_eq!(store.snapshot().await.last_progress_id, Some(2));
}

#[tokio::test]
async fn test_json_file_task_store_roundtrip_with_engine() {
    let dir = std::env::temp_dir();
    let path = dir.join(format!("dmsender_engine_json_{}.json", std::process::id()));

    let task_file = TaskFile::new(
        "BV1xx411c7mD".to_string(),
        999,
        "json test".to_string(),
        Credentials::new("sess", "csrf"),
        0,
        vec![make_danmaku(1, "hello json")],
    );
    task_file.to_file(&path).unwrap();

    let store = Arc::new(JsonFileTaskStore::open(&path).await.unwrap());
    let gateway = Arc::new(MockGateway::from_results(vec![Ok(DanmakuReceipt {
        dmid: Some(424242),
        dmid_str: Some("424242".to_string()),
    })]));

    let running = SendEngine::new(
        gateway,
        store,
        SendOptions {
            mode: InteractionMode::Auto,
            interval_ms: 0,
            ..Default::default()
        },
    )
    .spawn();
    let summary = running.join.await.unwrap().unwrap();
    assert_eq!(summary.sent, 1);

    let persisted = TaskFile::from_file(&path).unwrap();
    assert_eq!(persisted.last_progress_id, Some(1));
    assert!(matches!(
        persisted.danmakus[0].status,
        DanmakuStatus::Sent {
            dmid: Some(424242),
            ..
        }
    ));

    let _ = std::fs::remove_file(&path);
}
