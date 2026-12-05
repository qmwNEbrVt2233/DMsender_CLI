use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dmsender_core::bili::BoxFuture;
use dmsender_core::{
    BiliClient, Credentials, DanmakuGateway, DanmakuPatch, DanmakuReceipt, DanmakuTarget,
    DanmakuTask, InteractionReply, SendError,
};
use dmsender_server::db::init_db;
use dmsender_server::{AppState, ServerConfig, build_router};
use reqwest::StatusCode;
use serde_json::{Value, json};

type HandlerFn =
    Box<dyn Fn(&Credentials, &DanmakuTask) -> Result<DanmakuReceipt, SendError> + Send + Sync>;

struct ScriptedGateway {
    queue: Mutex<VecDeque<HandlerFn>>,
    calls: Mutex<Vec<(u64, String, String)>>,
}

impl ScriptedGateway {
    fn new(handlers: Vec<HandlerFn>) -> Self {
        Self {
            queue: Mutex::new(handlers.into_iter().collect()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn push_handlers(&self, handlers: Vec<HandlerFn>) {
        let mut q = self.queue.lock().unwrap();
        for h in handlers {
            q.push_back(h);
        }
    }

    fn calls(&self) -> Vec<(u64, String, String)> {
        self.calls.lock().unwrap().clone()
    }
}

impl DanmakuGateway for ScriptedGateway {
    fn send_danmaku<'a>(
        &'a self,
        creds: &'a Credentials,
        _target: &'a DanmakuTarget,
        dm: &'a DanmakuTask,
    ) -> BoxFuture<'a, Result<DanmakuReceipt, SendError>> {
        self.calls
            .lock()
            .unwrap()
            .push((dm.id, dm.msg.clone(), creds.sessdata.clone()));
        let next = self.queue.lock().unwrap().pop_front();
        let res = match next {
            Some(f) => f(creds, dm),
            None => Ok(DanmakuReceipt {
                dmid: Some(5000 + dm.id),
                dmid_str: Some((5000 + dm.id).to_string()),
            }),
        };
        Box::pin(async move { res })
    }
}

struct TestServer {
    base_url: String,
    client: reqwest::Client,
    gateway: Arc<ScriptedGateway>,
    _handle: tokio::task::JoinHandle<()>,
}

async fn spawn_test_server(handlers: Vec<HandlerFn>) -> TestServer {
    spawn_test_server_opts(handlers, true, None).await
}

async fn spawn_test_server_opts(
    handlers: Vec<HandlerFn>,
    allow_registration: bool,
    static_dir: Option<PathBuf>,
) -> TestServer {
    let db = init_db("sqlite::memory:").await.unwrap();
    let config = ServerConfig {
        bind_addr: "127.0.0.1:0".to_string(),
        database_url: "sqlite::memory:".to_string(),
        jwt_secret: "test-jwt-secret".to_string(),
        master_key: "test-master-key".to_string(),
        jwt_ttl_secs: 3600,
        allow_registration,
        cors_origins: vec!["*".to_string()],
        default_action_timeout_ms: 5_000,
        max_xml_bytes: 2 * 1024 * 1024,
        proxy_url: None,
        static_dir,
    };
    let bili = Arc::new(BiliClient::new().unwrap());
    let gateway = Arc::new(ScriptedGateway::new(handlers));
    let state = AppState::new(config, db, bili, gateway.clone());
    let app = build_router(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    TestServer {
        base_url: format!("http://{addr}"),
        client: reqwest::Client::builder().no_proxy().build().unwrap(),
        gateway,
        _handle: handle,
    }
}

const SAMPLE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<i>
    <d p="1.0,1,25,16777215,1000,0,h1,d1,1">first_dm</d>
    <d p="2.0,1,25,16777215,2000,0,h2,d2,1">second_dm</d>
    <d p="3.0,1,25,16777215,3000,0,h3,d3,1">third_dm</d>
</i>"#;

async fn register_user(srv: &TestServer, username: &str, password: &str) -> (String, Value) {
    let resp = srv
        .client
        .post(format!("{}/api/auth/register", srv.base_url))
        .json(&json!({ "username": username, "password": password }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let body: Value = resp.json().await.unwrap();
    let token = body["token"].as_str().unwrap().to_string();
    (token, body)
}

async fn create_account(
    srv: &TestServer,
    token: &str,
    label: &str,
    sessdata: &str,
    csrf: &str,
) -> Value {
    let resp = srv
        .client
        .post(format!("{}/api/accounts", srv.base_url))
        .bearer_auth(token)
        .json(&json!({
            "label": label,
            "sessdata": sessdata,
            "csrf": csrf,
            "verify": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    resp.json().await.unwrap()
}

async fn create_cid_task(
    srv: &TestServer,
    token: &str,
    account_id: &str,
    cid: u64,
    xml: &str,
) -> Value {
    let resp = srv
        .client
        .post(format!("{}/api/tasks", srv.base_url))
        .bearer_auth(token)
        .json(&json!({
            "account_id": account_id,
            "video": { "type": "cid", "cid": cid },
            "pool": 1,
            "title": "Test Video",
            "xml_content": xml,
            "rigor": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    resp.json().await.unwrap()
}

async fn wait_for_prompt(srv: &TestServer, token: &str, task_id: &str) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let resp = srv
            .client
            .get(format!("{}/api/tasks/{task_id}", srv.base_url))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        let body: Value = resp.json().await.unwrap();
        if let Some(prompt) = body.pointer("/runtime/pending_prompt")
            && !prompt.is_null()
        {
            return prompt.clone();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for pending_prompt; task={body}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_until_inactive(srv: &TestServer, token: &str, task_id: &str) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let resp = srv
            .client
            .get(format!("{}/api/tasks/{task_id}", srv.base_url))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        let body: Value = resp.json().await.unwrap();
        if body["active"] == json!(false) {
            return body;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for task to finish; task={body}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn test_multi_user_isolation_and_secret_redaction() {
    let srv = spawn_test_server(vec![]).await;

    let (alice_token, alice_reg) = register_user(&srv, "alice", "password123").await;
    assert_eq!(alice_reg["user"]["role"], "admin");

    let (bob_token, bob_reg) = register_user(&srv, "bob", "password456").await;
    assert_eq!(bob_reg["user"]["role"], "user");

    // Alice 绑定账号，验证响应不泄露明文凭据
    let acc = create_account(
        &srv,
        &alice_token,
        "Alice主号",
        "SECRET_SESS_VALUE_9999",
        "SECRET_CSRF",
    )
    .await;
    let acc_str = acc.to_string();
    assert!(!acc_str.contains("SECRET_SESS_VALUE_9999"));
    assert!(!acc_str.contains("SECRET_CSRF"));
    assert_eq!(acc["sessdata_hint"], "SECR****9999");

    let acc_id = acc["id"].as_str().unwrap();

    // Bob 不能查看/删除 Alice 的账号，也不能用 Alice 的账号建任务
    let bob_get_acc = srv
        .client
        .get(format!("{}/api/accounts/{acc_id}", srv.base_url))
        .bearer_auth(&bob_token)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_get_acc.status(), StatusCode::NOT_FOUND);

    let bob_create_with_alice_acc = srv
        .client
        .post(format!("{}/api/tasks", srv.base_url))
        .bearer_auth(&bob_token)
        .json(&json!({
            "account_id": acc_id,
            "video": { "type": "cid", "cid": 1001 },
            "pool": 0,
            "xml_content": SAMPLE_XML
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_create_with_alice_acc.status(), StatusCode::NOT_FOUND);

    // Alice 创建任务并预览 XML
    let preview_resp = srv
        .client
        .post(format!("{}/api/tools/parse-xml", srv.base_url))
        .bearer_auth(&alice_token)
        .json(&json!({ "xml_content": SAMPLE_XML, "rigor": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(preview_resp.status(), StatusCode::OK);
    let preview: Value = preview_resp.json().await.unwrap();
    assert_eq!(preview["total_count"], 3);

    let created = create_cid_task(&srv, &alice_token, acc_id, 1001, SAMPLE_XML).await;
    let task_id = created["task"]["id"].as_str().unwrap();

    // Bob 无法读取或启动 Alice 的任务
    let bob_get_task = srv
        .client
        .get(format!("{}/api/tasks/{task_id}", srv.base_url))
        .bearer_auth(&bob_token)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_get_task.status(), StatusCode::NOT_FOUND);

    let bob_start = srv
        .client
        .post(format!("{}/api/tasks/{task_id}/start", srv.base_url))
        .bearer_auth(&bob_token)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_start.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_interactive_suspend_account_lock_sse_and_credential_update() {
    let srv = spawn_test_server(vec![
        // ID=1 触发 Modify
        Box::new(|_, dm| {
            assert_eq!(dm.id, 1);
            Err(SendError::Modify {
                code: 36701,
                message: "含敏感词".to_string(),
            })
        }),
        // ID=1 修改后成功
        Box::new(|_, dm| {
            assert_eq!(dm.id, 1);
            assert_eq!(dm.msg, "edited_first_dm");
            Ok(DanmakuReceipt {
                dmid: Some(10001),
                dmid_str: Some("10001".to_string()),
            })
        }),
        // ID=2 触发 ReAuth
        Box::new(|creds, dm| {
            assert_eq!(dm.id, 2);
            assert_eq!(creds.sessdata, "OLD_SESS_12345678");
            Err(SendError::ReAuth {
                code: -101,
                message: "未登录".to_string(),
            })
        }),
        // ID=2 更新凭据后成功
        Box::new(|creds, dm| {
            assert_eq!(dm.id, 2);
            assert_eq!(creds.sessdata, "NEW_SESS_87654321");
            assert_eq!(creds.csrf, "NEW_CSRF");
            Ok(DanmakuReceipt {
                dmid: Some(10002),
                dmid_str: Some("10002".to_string()),
            })
        }),
        // ID=3 直接成功
        Box::new(|creds, dm| {
            assert_eq!(dm.id, 3);
            assert_eq!(creds.sessdata, "NEW_SESS_87654321");
            Ok(DanmakuReceipt {
                dmid: Some(10003),
                dmid_str: Some("10003".to_string()),
            })
        }),
    ])
    .await;

    let (token, _) = register_user(&srv, "alice", "password123").await;
    let acc = create_account(&srv, &token, "主号", "OLD_SESS_12345678", "OLD_CSRF").await;
    let acc_id = acc["id"].as_str().unwrap();

    let task_a = create_cid_task(&srv, &token, acc_id, 2001, SAMPLE_XML).await;
    let task_a_id = task_a["task"]["id"].as_str().unwrap();

    let task_b = create_cid_task(&srv, &token, acc_id, 2002, SAMPLE_XML).await;
    let task_b_id = task_b["task"]["id"].as_str().unwrap();

    // 启动 Task A（交互模式，间隔 0）
    let start_a = srv
        .client
        .post(format!("{}/api/tasks/{task_a_id}/start", srv.base_url))
        .bearer_auth(&token)
        .json(&json!({
            "mode": "interactive",
            "interval_ms": 0,
            "action_timeout_ms": 10000
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(start_a.status(), StatusCode::ACCEPTED);

    // 等待 Task A 挂起在 ID=1 (Modify)
    let prompt1 = wait_for_prompt(&srv, &token, task_a_id).await;
    assert_eq!(prompt1["danmaku_id"], 1);
    assert_eq!(prompt1["kind"]["kind"], "modify");
    let req_id_1 = prompt1["request_id"].as_u64().unwrap();

    // 同账号并发启动 Task B 必须返回 409 Conflict
    let start_b_conflict = srv
        .client
        .post(format!("{}/api/tasks/{task_b_id}/start", srv.base_url))
        .bearer_auth(&token)
        .json(&json!({ "mode": "auto", "interval_ms": 0 }))
        .send()
        .await
        .unwrap();
    assert_eq!(start_b_conflict.status(), StatusCode::CONFLICT);

    // 通过 ?token= 连接 SSE 并读取首帧 snapshot（验证兼容浏览器原生 EventSource）
    let mut sse_resp = srv
        .client
        .get(format!(
            "{}/api/tasks/{task_a_id}/events?token={token}",
            srv.base_url
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let first_chunk = tokio::time::timeout(Duration::from_secs(2), sse_resp.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let chunk_text = String::from_utf8_lossy(&first_chunk);
    assert!(chunk_text.contains("event: snapshot"));
    assert!(chunk_text.contains("\"waiting_for_action\""));
    drop(sse_resp);

    // 提交错误的 request_id 应返回 409
    let bad_action = srv
        .client
        .post(format!("{}/api/tasks/{task_a_id}/action", srv.base_url))
        .bearer_auth(&token)
        .json(&json!({
            "request_id": 99999,
            "reply": InteractionReply::Skip
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_action.status(), StatusCode::CONFLICT);

    // 提交修改后的弹幕回复
    let reply1 = srv
        .client
        .post(format!("{}/api/tasks/{task_a_id}/action", srv.base_url))
        .bearer_auth(&token)
        .json(&json!({
            "request_id": req_id_1,
            "reply": InteractionReply::ModifyDanmaku {
                patch: DanmakuPatch {
                    mode: 1,
                    msg: "edited_first_dm".to_string(),
                    progress: 1000,
                    color: 16_777_215,
                    fontsize: 25,
                }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reply1.status(), StatusCode::NO_CONTENT);

    // 等待 Task A 挂起在 ID=2 (ReAuth)
    let prompt2 = wait_for_prompt(&srv, &token, task_a_id).await;
    assert_eq!(prompt2["danmaku_id"], 2);
    assert_eq!(prompt2["kind"]["kind"], "re_auth");
    let req_id_2 = prompt2["request_id"].as_u64().unwrap();

    // 提交新凭据回复
    let reply2 = srv
        .client
        .post(format!("{}/api/tasks/{task_a_id}/action", srv.base_url))
        .bearer_auth(&token)
        .json(&json!({
            "request_id": req_id_2,
            "reply": InteractionReply::UpdateCredentials {
                credentials: Credentials::new("NEW_SESS_87654321", "NEW_CSRF")
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reply2.status(), StatusCode::NO_CONTENT);

    // 等待 Task A 全部完成
    let done = wait_until_inactive(&srv, &token, task_a_id).await;
    assert_eq!(done["status"], "completed");
    assert_eq!(done["sent_count"], 3);
    assert_eq!(done["last_progress_id"], 3);

    // 验证单条弹幕列表中已记录 dmid 和修改后的内容
    let items_resp: Value = srv
        .client
        .get(format!(
            "{}/api/tasks/{task_a_id}/items?status=sent",
            srv.base_url
        ))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(items_resp["total"], 3);
    assert_eq!(items_resp["items"][0]["msg"], "edited_first_dm");
    assert_eq!(items_resp["items"][0]["status"]["dmid"], 10001);

    // 验证账号表中的脱敏前缀也已同步更新为新凭据
    let acc_after: Value = srv
        .client
        .get(format!("{}/api/accounts/{acc_id}", srv.base_url))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(acc_after["sessdata_hint"], "NEW_****4321");
    assert!(acc_after["busy_task_id"].is_null());

    // Task A 释放账号锁后，Task B 可以正常启动并完成
    let start_b = srv
        .client
        .post(format!("{}/api/tasks/{task_b_id}/start", srv.base_url))
        .bearer_auth(&token)
        .json(&json!({ "mode": "auto", "interval_ms": 0 }))
        .send()
        .await
        .unwrap();
    assert_eq!(start_b.status(), StatusCode::ACCEPTED);
    let done_b = wait_until_inactive(&srv, &token, task_b_id).await;
    assert_eq!(done_b["status"], "completed");
    assert_eq!(done_b["sent_count"], 3);
}

#[tokio::test]
async fn test_action_timeout_releases_lock_and_supports_checkpoint_resume() {
    let srv = spawn_test_server(vec![
        // ID=1 成功
        Box::new(|_, dm| {
            assert_eq!(dm.id, 1);
            Ok(DanmakuReceipt {
                dmid: Some(1),
                dmid_str: None,
            })
        }),
        // ID=2 触发 Modify -> 故意不回复让其超时
        Box::new(|_, dm| {
            assert_eq!(dm.id, 2);
            Err(SendError::Modify {
                code: 36701,
                message: "等待超时测试".to_string(),
            })
        }),
    ])
    .await;

    let (token, _) = register_user(&srv, "alice", "password123").await;
    let acc = create_account(&srv, &token, "主号", "SESS_TIMEOUT_1234", "CSRF_1234").await;
    let acc_id = acc["id"].as_str().unwrap();

    let created = create_cid_task(&srv, &token, acc_id, 3001, SAMPLE_XML).await;
    let task_id = created["task"]["id"].as_str().unwrap();

    // 使用很短的 80ms 超时时间启动
    let start = srv
        .client
        .post(format!("{}/api/tasks/{task_id}/start", srv.base_url))
        .bearer_auth(&token)
        .json(&json!({
            "mode": "interactive",
            "interval_ms": 0,
            "action_timeout_ms": 80
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(start.status(), StatusCode::ACCEPTED);

    // 不回复，等待超时自动退出
    let stopped = wait_until_inactive(&srv, &token, task_id).await;
    assert_eq!(stopped["status"], "stopped");
    assert_eq!(stopped["sent_count"], 1);
    assert_eq!(stopped["last_progress_id"], 1);
    assert_eq!(stopped["last_stop_reason"]["reason"], "action_timeout");

    // 停机后可以在线编辑第 2 条弹幕，然后从断点继续发送
    let patch_resp = srv
        .client
        .patch(format!("{}/api/tasks/{task_id}/items/2", srv.base_url))
        .bearer_auth(&token)
        .json(&json!({
            "mode": 1,
            "msg": "fixed_second_dm",
            "progress": 2000,
            "color": 16777215,
            "fontsize": 25
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(patch_resp.status(), StatusCode::OK);

    // 准备续传后的 mock 响应，确认只发 ID=2 和 ID=3
    srv.gateway.push_handlers(vec![
        Box::new(|_, dm| {
            assert_eq!(dm.id, 2);
            assert_eq!(dm.msg, "fixed_second_dm");
            Ok(DanmakuReceipt {
                dmid: Some(2),
                dmid_str: None,
            })
        }),
        Box::new(|_, dm| {
            assert_eq!(dm.id, 3);
            Ok(DanmakuReceipt {
                dmid: Some(3),
                dmid_str: None,
            })
        }),
    ]);

    let resume = srv
        .client
        .post(format!("{}/api/tasks/{task_id}/start", srv.base_url))
        .bearer_auth(&token)
        .json(&json!({
            "mode": "auto",
            "interval_ms": 0,
            "send_from": { "kind": "last" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resume.status(), StatusCode::ACCEPTED);

    let finished = wait_until_inactive(&srv, &token, task_id).await;
    assert_eq!(finished["status"], "completed");
    assert_eq!(finished["sent_count"], 3);
    assert_eq!(finished["last_progress_id"], 3);

    let ids: Vec<u64> = srv
        .gateway
        .calls()
        .into_iter()
        .map(|(id, _, _)| id)
        .collect();
    assert_eq!(ids, vec![1, 2, 2, 3]);
}

#[tokio::test]
async fn test_auth_status_and_change_password() {
    let srv = spawn_test_server_opts(vec![], false, None).await;

    // 尚未初始化时，即使 allow_registration=false，首位管理员仍可注册
    let st_before: Value = srv
        .client
        .get(format!("{}/api/auth/status", srv.base_url))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st_before["initialized"], false);
    assert_eq!(st_before["allow_registration"], false);
    assert_eq!(st_before["can_register"], true);

    let (token, _) = register_user(&srv, "admin_user", "old_pass_123").await;

    let st_after: Value = srv
        .client
        .get(format!("{}/api/auth/status", srv.base_url))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st_after["initialized"], true);
    assert_eq!(st_after["allow_registration"], false);
    assert_eq!(st_after["can_register"], false);

    // 旧密码输错应返回 400（避免触发前端 401 强制登出）
    let wrong_pw = srv
        .client
        .post(format!("{}/api/auth/password", srv.base_url))
        .bearer_auth(&token)
        .json(&json!({
            "current_password": "wrong_password",
            "new_password": "new_pass_456"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_pw.status(), StatusCode::BAD_REQUEST);

    // 正确旧密码修改成功
    let ok_pw = srv
        .client
        .post(format!("{}/api/auth/password", srv.base_url))
        .bearer_auth(&token)
        .json(&json!({
            "current_password": "old_pass_123",
            "new_password": "new_pass_456"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_pw.status(), StatusCode::NO_CONTENT);

    // 旧密码无法登录，新密码可正常登录
    let login_old = srv
        .client
        .post(format!("{}/api/auth/login", srv.base_url))
        .json(&json!({ "username": "admin_user", "password": "old_pass_123" }))
        .send()
        .await
        .unwrap();
    assert_eq!(login_old.status(), StatusCode::UNAUTHORIZED);

    let login_new = srv
        .client
        .post(format!("{}/api/auth/login", srv.base_url))
        .json(&json!({ "username": "admin_user", "password": "new_pass_456" }))
        .send()
        .await
        .unwrap();
    assert_eq!(login_new.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_sse_headers_and_db_parent_dir_autocreate() {
    // 1. 验证数据库父目录自动创建
    let unique = format!(
        "dmsender_db_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    let db_path = root.join("nested").join("data").join("dmsender.db");
    let db_url = format!(
        "sqlite://{}?mode=rwc",
        db_path.to_string_lossy().replace('\\', "/")
    );

    let pool = init_db(&db_url).await.unwrap();
    assert!(db_path.exists());
    pool.close().await;
    let _ = std::fs::remove_dir_all(&root);

    // 2. 验证 SSE 响应携带防反代缓冲头
    let srv = spawn_test_server(vec![]).await;
    let (token, _) = register_user(&srv, "sse_user", "password123").await;
    let acc = create_account(&srv, &token, "主号", "SESS_SSE_123456", "CSRF_SSE").await;
    let task = create_cid_task(&srv, &token, acc["id"].as_str().unwrap(), 9001, SAMPLE_XML).await;
    let task_id = task["task"]["id"].as_str().unwrap();

    let sse_resp = srv
        .client
        .get(format!(
            "{}/api/tasks/{task_id}/events?token={token}",
            srv.base_url
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let ct = sse_resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    assert!(
        ct.contains("text/event-stream"),
        "unexpected content-type: {ct}"
    );
    assert_eq!(
        sse_resp
            .headers()
            .get("x-accel-buffering")
            .and_then(|v| v.to_str().ok()),
        Some("no")
    );
    assert_eq!(
        sse_resp
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );
}

#[tokio::test]
async fn test_static_dir_serving_and_api_404_isolation() {
    let unique = format!(
        "dmsender_static_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let static_root = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&static_root).unwrap();
    std::fs::write(static_root.join("index.html"), "<html>SPA_INDEX</html>").unwrap();
    std::fs::write(static_root.join("hello.txt"), "hello-static").unwrap();

    let srv = spawn_test_server_opts(vec![], true, Some(static_root.clone())).await;

    // 真实静态文件
    let asset = srv
        .client
        .get(format!("{}/hello.txt", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(asset.status(), StatusCode::OK);
    assert_eq!(asset.text().await.unwrap(), "hello-static");

    // 前端 SPA 路由回退到 index.html
    let spa = srv
        .client
        .get(format!("{}/tasks/12345", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(spa.status(), StatusCode::OK);
    assert_eq!(spa.text().await.unwrap(), "<html>SPA_INDEX</html>");

    // 未知 /api/* 路径必须返回 404 JSON，不能被 SPA index.html 吞掉
    let missing_api = srv
        .client
        .get(format!("{}/api/nonexistent", srv.base_url))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_api.status(), StatusCode::NOT_FOUND);
    let body: Value = missing_api.json().await.unwrap();
    assert_eq!(body["code"], "NOT_FOUND");

    let _ = std::fs::remove_dir_all(&static_root);
}
