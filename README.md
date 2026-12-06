# DMsender_CLI
DMsender_CLI是一个用于发送bilibili弹幕的命令行工具

# 使用方法
在终端中指定程序路径，回车后出现帮助信息即为成功

# 使用流程

## 任务文件创建
1. 使用`create`命令创建任务文件
```bash
# create 命令例：
.\DMsender.exe create "D:\sample.xml"
```
2. 解析验证xml，若启用严格校验则剔除非法数据
3. SESSDATA与bili_jct隐藏输入且无法退格删除，请复制粘贴后回车
4. 输入视频信息，bv号与目标分p
5. 若有m7弹幕则查询是否有发送权限，若没有，可选择是否继续创建
6. 若指定输出路径则输出至指定路径，否则默认输出至可执行程序同目录下的`tasks`目录下，若没有指定文件名，则使用默认文件名格式，仅将以`/`或`\`结尾的指定路径视为目录，如：`-o "D:\tasks\"`。若目录不存在或写入失败，则输出至默认路径

## 发送流程
1. 使用`send`命令选择任务文件进行发送
```bash
# send 命令例：
.\DMsender.exe send "D:\task_sample.json"
```
2. 询问是否继续上次的发送（若有），任务文件创建超过一周询问是否更新凭据
3. 询问发送间隔（单位秒，默认为10）
4. 开始发送
- 发送时：
  - 可在发送时打断，`p`键暂停，`q`键退出，暂停时使用`c`键继续
  - 返回错误代码为 -101 | -102 | -111 | 36705 时代表凭据可能过期或账号不可用
  - 返回错误代码为 -404 | 36700 | 36703 时可能是网络问题或触发了风控，进入重试流程
  - 返回错误代码为 -400 | 36701 | 36702 | 36706 | 36707 | 36708 | 36709 | 36710 | 36712 | 36714 | 36718 时可能是弹幕参数无效或无权限，进入修改流程
  - 返回错误代码为 36715 | 36704 | 36711 | 36713 时说明出现了致命错误，如视频信息错误或关闭了弹幕
5. 结束发送 => 退出程序

### 重试流程
1. 自动重试 5 次
2. 成功 => 下一条，5 次皆失败 => 询问继续重试或跳过

### 修改流程
1. 弹出三个选项，跳过/修改/退出
2. 上下方向键选择，使用回车选定，若`>`标识上下键无效请先回车一次再进行选择
3. 选择修改当前弹幕时依次输入mode、msg、progress、color、fontsize，不输入任何字符时回车使用原值

# 功能

## 根命令:
- create  根据 XML 创建任务文件 用法: DMsender create "XMLFILEURL"
- send    选择任务文件发起网络请求发送弹幕 用法: DMsender send "TASKFILEURL"
- help    获取帮助

## 选项:
- -h, --help     Print help
- -V, --version  Print version

## create命令
**Usage**: 
- DMsender.exe create [OPTIONS] <XML_PATH>

**Arguments**:
-   <XML_PATH>  XML 文件的路径（本地路径或 URL）

**Options**:
| 名称 | 功能 | 简写 |
| --- | --- | --- |
| --rigor                    | 启用严格校验模式，过滤非法数据 | -r |
| --output <OUTPUT>          | 指定任务文件的输出路径 | -o |
| --timeoffset <TIMEOFFSET>  | 对转换后的 progress 进行偏移（单位 ms，支持 +/-） |   |
| --sessdata <SESSDATA>      | 接口模式账号信息 |   |
| --bili_jct <BILI_JCT>      | 接口模式账号 csrf |   |
| --bvid <BVID>              | 接口模式视频 bvid |   |
| --page <PAGE>              | 接口模式视频分页号 |   |
| --cid <CID>                | 接口模式直接指定 cid，可替代 --bvid + --page |   |
| --pool <POOL>              | 接口模式目标弹幕池，0:普通池 1:字幕池 2:特殊池 |   |
| --remove[=<RULE>]          | 指定移除项，例如 `--remove="mode=1,4,5,6,8,9"`；不指定此标识时默认移除 mode=8,9；仅写 `--remove` 时不移除任何项 |   |
| --sendafter                | 创建完成后直接启动发送流程 |   |
| --auto                     | 自动模式：所有需要选择的地方自动跳过 （在同时指定 --sendafter 时有效） |   |
| --interval <MS>            | 指定发送间隔（毫秒）（需同时指定 --sendafter） |   |
| --sendfrom <last\|ID>      | 指定从上次进度或指定 ID 开始发送 （需同时指定 --sendafter） |   |
| --retryinterval <MS>       | 指定重试间隔（毫秒）（需同时指定 --sendafter） |   |
| --autoretryfrequency <N\|inf> | 指定自动重试次数，或 `inf` 无限重试 （需同时指定 --sendafter） |   |
| --help                     | Print help | -h |

配置了 `--sessdata`、`--bili_jct`、`--bvid`、`--page`、`--cid`、`--pool` 中任一接口参数时，账号信息与发送目标必须为在命令中指定，视频信息必须使用 `--bvid + --page` 或 `--cid` 二选一指定，缺项直接报错退出，不进入询问流程

## send命令
**Usage**: 
- DMsender.exe send [OPTIONS] <TASK_PATH>

**Arguments**:
-   <TASK_PATH>  任务文件路径

**Options**:
- --auto  自动模式：
  - 错误类型处理：Retry 默认重试5次后跳过，Fatal/ReAuth 直接退出，Modify 直接跳过
- --interval <MS>  指定发送间隔（毫秒）
- --sendfrom <last|ID>  指定从上次发送进度继续，或从指定 ID 开始发送
- --retryinterval <MS>  指定重试间隔（毫秒）
- --autoretryfrequency <N|inf>  指定自动重试次数，或 `inf` 无限重试
- --action-timeout <MS>  指定交互挂起等待人工回复的超时时间（毫秒，超时后自动退出并保留断点）
- -h, --help  Print help

# WebUI 后端服务（dmsender-server）
除命令行工具外，项目现已拆分为 Cargo Workspace 并提供面向前后端分离 WebUI 的多人多账号后端服务 `dmsender-server`：
- 支持多用户注册/登录（Argon2id + JWT）、每用户独立多 B 站账号管理（AES-256-GCM 静态加密，永不明文回传 Cookie）
- 支持按 B 站账号/UID 严格互斥调度、单条弹幕状态与 `dmid` 持久化（SQLite）
- 支持异常实时挂起等待网页回复（严格保序）及可配置超时自动保存断点退出
- 提供完整 REST + SSE 实时事件流接口，详细文档见 [docs/API.md](docs/API.md)

```bash
cargo run --release --bin dmsender-server
```

### WebUI 前端（`webui/`）
仓库内置了基于 Vue 3 + Vite + TypeScript（`pnpm`）的完整 WebUI，支持多用户登录/改密、多 B 站账号管理、XML 解析预览、视频分 P 查询、mode=7 权限预检、SSE 实时日志与异常挂起交互弹窗：

```bash
cd webui
pnpm install
pnpm dev       # 本地热重载开发（自动代理 /api -> 127.0.0.1:8080）
pnpm build     # 默认根路径构建到 webui/dist（可通过 DMSENDER_STATIC_DIR 直接托管）
# 子路径挂载构建示例（如挂载在 /tools/dmsender/ 下）：
# VITE_BASE_PATH=/tools/dmsender/ pnpm build
```

生产部署模板（systemd、环境变量示例、Nginx 子路径反代示例与 Dockerfile）见 `deploy/` 与仓库根目录 `Dockerfile`。

# 项目文件结构
```
│   .dockerignore
│   .gitattributes
│   .gitignore
│   Cargo.lock
│   Cargo.toml                    # Cargo Workspace 配置
│   Dockerfile                    # dmsender-server 多阶段容器镜像
│   LICENSE
│   README.md
│
├───.github/workflows             # CI 检查与多平台自动发版（支持 x.y.z / vx.y.z 标签）
│       ci.yml
│       release.yml
│
├───deploy                        # 服务端生产部署参考模板
│       dmsender.env.example
│       dmsender.service
│       nginx-subpath.conf.example
│
├───docs
│       API.md                    # WebUI 后端 REST + SSE 接口文档
│
├───webui                         # Vue 3 + Vite + TypeScript WebUI 前端
│       package.json
│       vite.config.ts
│       src/                      # API 客户端、认证状态、任务/账号/控制台视图
│
└───crates
    ├───dmsender-core             # 纯异步核心引擎库（无 CLI/Web 依赖）
    │   └───src
    │       ├───bili/             # BiliClient、共享 WBI/buvid3 缓存、错误分类
    │       ├───engine/           # 事件驱动、严格保序发送引擎（支持挂起与超时）
    │       ├───error.rs          # 结构化错误与 HTTP 状态码映射
    │       ├───model.rs          # 领域模型（单条状态、脱敏凭据、任务快照）
    │       ├───store.rs          # 异步 TaskStore trait 与本地 JSON 存储
    │       ├───validate.rs       # 统一参数校验
    │       └───xml_parser.rs     # 纯内存 XML 解析
    │
    ├───dmsender-cli              # 命令行前端（产物名 DMsender）
    │   └───src
    │       ├───args.rs           # 命令结构
    │       ├───keyboard.rs       # 键盘控制桥接
    │       ├───main.rs           # CLI 入口
    │       ├───prompt.rs         # 交互式提示
    │       └───runner.rs         # CLI 流程适配
    │
    └───dmsender-server           # 多人多账号 WebUI 后端服务（Axum + SQLite + SSE）
        └───src
            ├───auth.rs           # JWT 认证与 SSE Token 提取
            ├───config.rs         # 环境变量配置
            ├───crypto.rs         # Argon2id 与 AES-256-GCM 加密
            ├───db.rs             # SQLite 迁移与 SqliteTaskStore
            ├───error.rs          # 统一 HTTP 错误响应
            ├───jobs.rs           # 后台任务调度、账号互斥锁与 SSE 扇出
            ├───routes/           # auth / accounts / tools / tasks 路由
            └───main.rs           # 服务入口与优雅停机
```

# 安全性
- **CLI 模式**：本地 JSON 任务文件中的 SESSDATA 使用明文存储，请妥善保管并在发送完成后及时销毁。
- **Server 模式**：B 站凭据使用 `DMSENDER_MASTER_KEY` 派生的 AES-256-GCM 密钥加密存储于 SQLite，接口永不明文回传；生产部署请务必配置独立的 `DMSENDER_JWT_SECRET` 与 `DMSENDER_MASTER_KEY`。

# LICENSE
MIT LICENSE
