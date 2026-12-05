# DMsender Server API 文档

`dmsender-server` 是面向前后端分离 WebUI 的多人多账号弹幕发送后端服务，基于 `dmsender-core` + `axum` + `SQLite` 构建。

## 启动与环境变量

```bash
# 生产环境请务必固定设置 JWT 密钥与主加密密钥
export DMSENDER_BIND="0.0.0.0:8080"
export DMSENDER_DB_URL="sqlite://data/dmsender.db?mode=rwc"
export DMSENDER_JWT_SECRET="replace-with-strong-random-secret"
export DMSENDER_MASTER_KEY="replace-with-strong-master-key-for-cookie-encryption"
export DMSENDER_CORS_ORIGINS="https://your-webui.example.com"
export DMSENDER_ALLOW_REGISTRATION="true"
export DMSENDER_DEFAULT_ACTION_TIMEOUT_MS="900000"   # 默认 15 分钟

cargo run --release --bin dmsender-server
```

| 环境变量 | 默认值 | 说明 |
| --- | --- | --- |
| `DMSENDER_BIND` | `0.0.0.0:8080` | 监听地址 |
| `DMSENDER_DB_URL` | `sqlite://dmsender.db?mode=rwc` | SQLite 连接串（自动建父目录、建表与迁移） |
| `DMSENDER_JWT_SECRET` | 随机生成（仅开发） | JWT 签名密钥 |
| `DMSENDER_MASTER_KEY` | 回退 JWT 密钥（仅开发） | B 站 Cookie AES-256-GCM 静态加密主密钥 |
| `DMSENDER_JWT_TTL_SECS` | `604800`（7 天） | JWT 过期时间（秒） |
| `DMSENDER_ALLOW_REGISTRATION` | `true` | 是否开放新用户注册（首个用户自动为 `admin`） |
| `DMSENDER_CORS_ORIGINS` | `*` | 允许跨域来源，逗号分隔 |
| `DMSENDER_DEFAULT_ACTION_TIMEOUT_MS` | `900000` | 交互挂起默认超时退出时间（毫秒） |
| `DMSENDER_MAX_XML_BYTES` | `16777216`（16 MiB） | 单次 XML 上传/提交最大字节数 |
| `DMSENDER_PROXY_URL` | 空 | 可选 B 站上游请求代理（支持 `http://` / `https://` / `socks5://` / `socks5h://`） |
| `DMSENDER_STATIC_DIR` | 空 | 可选静态 WebUI 目录（配置后单进程同时托管非 `/api` 静态文件与 SPA 回退；`/api/*` 未知路径仍返回 JSON `404`） |

---

## 认证与错误规范

- 除 `/api/health`、`/api/auth/status`、`/api/auth/register`、`/api/auth/login` 外，所有接口均需认证：
  - 普通 HTTP 请求：`Authorization: Bearer <token>`
  - SSE 接口（`GET /api/tasks/{id}/events`）：同时支持 `Authorization: Bearer <token>` 或 Query 参数 `?token=<token>`（兼容浏览器原生 `EventSource`）。
- 所有数据严格按用户隔离；B 站凭据加密落盘，任何响应都不会回传明文 `sessdata` 或 `csrf`。
- 错误统一返回 JSON：
  ```json
  {
    "code": "CONFLICT",
    "message": "该 B 站账号正被任务 xxx 占用，为防并发触发风控请等待其完成或先停止"
  }
  ```

---

## 1. 健康检查与用户认证

### `GET /api/health`
返回 `{ "status": "ok", "version": "0.3.0" }`。

### `GET /api/auth/status`
公开接口，供 WebUI 登录页判断是否已初始化管理员及是否允许注册：
- 响应 `200 OK`：`{ "initialized": false, "allow_registration": true, "can_register": true }`
  - `initialized`：是否已存在至少一个用户；
  - `allow_registration`：服务端 `DMSENDER_ALLOW_REGISTRATION` 配置；
  - `can_register`：当前是否允许调用注册接口（未初始化时即使 `allow_registration=false`，首位管理员仍可注册）。

### `POST /api/auth/register`
注册用户（首位注册用户自动获得 `role: "admin"`）。
- 请求体：`{ "username": "alice", "password": "password123" }`
- 响应 `201 Created`：`{ "token": "...", "expires_at": 1760000000, "user": { "id", "username", "role", "created_at" } }`

### `POST /api/auth/login`
- 请求体：`{ "username": "alice", "password": "password123" }`
- 响应 `200 OK`：同上。

### `GET /api/auth/me`
返回当前登录用户信息。

### `POST /api/auth/password`
修改当前登录用户的密码：
- 请求体：`{ "current_password": "old_password", "new_password": "new_password" }`
- 响应 `204 No Content`（若 `current_password` 错误返回 `400 Bad Request`，避免触发前端 `401` 强制登出）。

---

## 2. B 站账号管理（多账号独立管理）

### `GET /api/accounts`
返回当前用户的所有 B 站账号列表（脱敏视图，包含 `sessdata_hint`、`bili_mid`、`bili_uname`、`busy_task_id`）。

### `POST /api/accounts`
绑定 B 站账号（服务端使用 AES-256-GCM 加密存储）。
```json
{
  "label": "主号",
  "sessdata": "...",
  "csrf": "...",
  "verify": true
}
```
- `verify`: 可选，为 `true` 时立即调用 B 站接口校验登录态并填充 `bili_mid`/`bili_uname`/`bili_face`。

### `GET /api/accounts/{id}` / `PATCH /api/accounts/{id}` / `DELETE /api/accounts/{id}`
- `PATCH` 可单独修改备注 `label`，或更新 `sessdata`/`csrf`（可选 `verify: true`）；
- `DELETE` 在账号有运行中任务或仍有任务引用时返回 `409 Conflict`。

### `POST /api/accounts/{id}/verify`
主动校验账号凭据有效性并刷新 B 站昵称/头像/UID/大会员状态。

---

## 3. 创建任务前预检工具

### `POST /api/tools/parse-xml`
JSON 方式提交 XML 文本进行解析预览（不写库）：
```json
{
  "xml_content": "<?xml ...>",
  "rigor": true,
  "time_offset_ms": 0,
  "remove_modes": [8, 9],
  "preview_limit": 50
}
```
响应包含 `total_count`、`has_mode7`、`removed_modes`、`rigor_removed_count`、`preview_items`。

### `POST /api/tools/parse-xml/upload`
`multipart/form-data` 文件上传解析预览：字段 `file`（必填）、`rigor`、`time_offset_ms`、`remove_modes`、`preview_limit`。

### `GET /api/tools/video?bvid=BV1xx...&account_id=...`
查询视频标题与所有分 P 列表（`account_id` 可选，传入时可查看私密视频）。

### `POST /api/tools/adv-permission`
检测 mode=7 高级弹幕权限：请求体 `{ "account_id": "...", "cid": 123456 }`，返回 `granted` / `denied` / `need_re_auth` / `error`。

---

## 4. 任务 CRUD 与弹幕条目

### `GET /api/tasks`
返回当前用户的任务列表，若任务活跃则附带实时 `runtime` 快照（含当前是否挂起等待操作 `pending_prompt`）。

### `POST /api/tasks`
创建任务：
```json
{
  "account_id": "<account_uuid>",
  "video": { "type": "bvid_page", "bvid": "BV1xx411c7mD", "page": 1 },
  "pool": 1,
  "title": "可选自定义标题",
  "xml_content": "<?xml ...>",
  "rigor": true,
  "time_offset_ms": 0,
  "remove_modes": [8, 9]
}
```
- `video` 也支持直接指定 cid：`{ "type": "cid", "cid": 123456 }`。

### `GET /api/tasks/{id}` / `PATCH /api/tasks/{id}` / `DELETE /api/tasks/{id}`
- `PATCH` 可在任务非活跃时更换 `account_id`、`pool`、`title`；
- `DELETE` 在任务活跃时返回 `409 Conflict`。

### `GET /api/tasks/{id}/items?status=all&offset=0&limit=100`
分页查看单条弹幕及其状态（`status` 支持 `all | pending | sent | skipped | failed`），已发送弹幕附带 B 站 `dmid` 和 `sent_at`。

### `PATCH /api/tasks/{id}/items/{item_id}`
任务未运行时在线编辑单条弹幕参数：
```json
{
  "mode": 1,
  "msg": "修改后的内容",
  "progress": 5000,
  "color": 16777215,
  "fontsize": 25
}
```

---

## 5. 任务运行控制与实时交互

> 同一个 B 站账号（及相同 `bili_mid`）同一时刻只允许运行一个任务，并发启动返回 `409 Conflict`。

### `POST /api/tasks/{id}/start`
启动或续传任务（响应 `202 Accepted`）：
```json
{
  "mode": "interactive",
  "interval_ms": 10000,
  "send_from": { "kind": "last" },
  "retry_interval_ms": 10000,
  "auto_retry": { "kind": "finite", "attempts": 5 },
  "action_timeout_ms": 900000,
  "disable_action_timeout": false
}
```
- `mode`: `"interactive"`（默认，遇到异常严格保序挂起等待网页回复）或 `"auto"`；
- `send_from`: `{ "kind": "last" }`（断点续传） / `{ "kind": "beginning" }`（重置从头） / `{ "kind": "id", "id": 100 }`；
- `auto_retry`: `{ "kind": "finite", "attempts": 5 }` 或 `{ "kind": "infinite" }`；
- `action_timeout_ms`: 挂起等待人工回复超时毫秒数，超时自动保存断点并释放账号锁。

### `POST /api/tasks/{id}/pause` / `resume` / `stop`
实时暂停、恢复、优雅停止（保留当前断点）。

### `PATCH /api/tasks/{id}/interval`
运行中动态调整发送间隔：`{ "interval_ms": 8000 }`。

### `POST /api/tasks/{id}/action`
回复处于 `waiting_for_action` 挂起状态的任务（需携带 `prompt.request_id`）：

- 修改弹幕并重试（`modify`）：
  ```json
  {
    "request_id": 1,
    "reply": {
      "action": "modify_danmaku",
      "patch": { "mode": 1, "msg": "新文本", "progress": 1000, "color": 16777215, "fontsize": 25 }
    }
  }
  ```
- 跳过当前弹幕（`modify` / `retry_exhausted`）：
  ```json
  { "request_id": 1, "reply": { "action": "skip" } }
  ```
- 提交新凭据并重试（`re_auth`，会自动加密写回该账号）：
  ```json
  {
    "request_id": 2,
    "reply": {
      "action": "update_credentials",
      "credentials": { "sessdata": "...", "csrf": "..." }
    }
  }
  ```
- 在账号页更新完凭据后直接重载重试（`re_auth`）：
  ```json
  { "request_id": 2, "reply": { "action": "reload_credentials_and_retry" } }
  ```
- 重试耗尽后继续新一轮重试（`retry_exhausted`）：`{ "action": "continue_retry" }`
- 致命错误后继续下一条（`fatal`）：`{ "action": "continue_after_fatal" }`
- 停止任务并保留断点（任意挂起类型）：`{ "action": "stop" }`

---

## 6. SSE 实时事件流

### `GET /api/tasks/{id}/events?token=<jwt>`

连接建立后：
1. 立即下发一帧 `event: snapshot`，包含当前 `active` 状态、实时 `runtime`（含活跃的 `pending_prompt`）与最近 200 条历史事件 `recent_events`，断线重连后可直接恢复完整 UI 状态。
2. 任务活跃期间持续推送 `event: send_event`（带递增 `id: <seq>`），数据格式：
   ```json
   {
     "seq": 12,
     "timestamp": 1760000123,
     "event": {
       "event": "waiting_for_action",
       "prompt": {
         "request_id": 1,
         "danmaku_id": 42,
         "timeout_ms": 900000,
         "kind": {
           "kind": "modify",
           "code": 36701,
           "message": "弹幕内容问题: ...",
           "danmaku": { "id": 42, "mode": 1, "msg": "...", "progress": 5000, "color": 16777215, "fontsize": 25 }
         }
       }
     }
   }
   ```
3. 心跳间隔 15 秒，响应自带 `Cache-Control: no-cache` 与 `X-Accel-Buffering: no`，任务结束后事件流自动关闭。

---

## 7. 生产部署建议

仓库的 `deploy/` 目录提供了 `dmsender.env.example`、`dmsender.service` 与 `nginx-subpath.conf.example`，根目录提供了 `Dockerfile`：

1. **HTTPS 传输加密**：B 站凭据在服务端虽已加密落盘，但前端提交 `SESSDATA` / `bili_jct` 仍建议通过 HTTPS 或内网隧道传输。
2. **关闭开放注册**：个人服务器注册完首位管理员后，将 `DMSENDER_ALLOW_REGISTRATION` 设为 `false` 并重启服务。
3. **反向代理 SSE 注意事项**：对 `/api/tasks/{id}/events` 关闭 `proxy_buffering`、调大 `proxy_read_timeout`，并建议关闭该路径的 `access_log` 以防 Query 中的 `?token=<jwt>` 落入访问日志。
4. **备份与主密钥**：对 SQLite 做在线热备（如 `sqlite3.backup`）的同时，请单独离线保管 `DMSENDER_MASTER_KEY`，否则恢复数据库后无法解密已有账号 Cookie。
