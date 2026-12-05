use std::sync::Arc;

use dmsender_core::validate::{validate_bvid, validate_pool};
use dmsender_core::{
    AdvPermissionResult, AppError, AppResult, AutoRetry, BiliClient, Credentials, InteractionKind,
    InteractionMode, InteractionPrompt, InteractionReply, JsonFileTaskStore, RunSummary,
    SendEngine, SendEvent, SendFrom, SendHandle, SendOptions, StopReason, TaskFile, VideoTarget,
    parse_danmaku_xml,
};

use crate::keyboard::KeyboardListener;
use crate::prompt::{self, ModifyChoice};

/// CLI 远程拉取 XML 的单文件体积保护上限（64 MiB）
const CLI_MAX_XML_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct CreateInputs {
    pub credentials: Credentials,
    pub video: VideoTarget,
    pub pool: u8,
}

#[derive(Debug, Clone)]
pub struct CliSendOptions {
    pub auto_mode: bool,
    pub interval_ms: Option<u64>,
    pub send_from: Option<SendFrom>,
    pub retry_interval_ms: u64,
    pub auto_retry: AutoRetry,
    pub action_timeout_ms: Option<u64>,
}

// ═══════════════════════════════════════════════════════════════
//  create 命令
// ═══════════════════════════════════════════════════════════════

pub async fn handle_create(
    xml_path: String,
    rigor: bool,
    output_path: Option<String>,
    time_offset_ms: Option<i64>,
    create_inputs: Option<CreateInputs>,
    remove_modes: Vec<u8>,
    auto_mode: bool,
) -> AppResult<String> {
    println!("═══════════════════════════════════════");
    println!("      DMsender_CLI — 创建任务文件");
    println!("═══════════════════════════════════════");
    println!();

    let client = BiliClient::new()?;

    // 1. 读取 XML
    let xml_content = read_xml_source(&client, &xml_path).await?;
    println!(
        "✓ XML 文件已读取 ({:.1} KB)",
        xml_content.len() as f64 / 1024.0
    );

    // 2. 优先解析 XML，避免账号/视频信息都确认后才暴露语法或数据问题
    println!();
    if rigor {
        println!("正在解析 XML 弹幕数据（严格校验模式）...");
    } else {
        println!("正在解析 XML 弹幕数据...");
    }
    let parse_result = parse_danmaku_xml(&xml_content, rigor, time_offset_ms, &remove_modes)?;

    println!("✓ 解析完成:");
    println!("  - 有效弹幕: {} 条", parse_result.tasks.len());
    for (mode, count) in &parse_result.removed_modes {
        println!("  - 已按规则剔除 mode={mode} 弹幕: {count} 条");
    }
    if parse_result.rigor_removed_count > 0 {
        println!(
            "  - 严格校验剔除: {} 条（字段或内容不合法）",
            parse_result.rigor_removed_count
        );
    }

    let interface_mode = create_inputs.is_some();

    // 3. 获取凭据（接口模式不询问）
    let (mut creds, video_input, pool_input) = if let Some(inputs) = create_inputs {
        (inputs.credentials, Some(inputs.video), Some(inputs.pool))
    } else {
        let sessdata =
            prompt::ask_non_empty_hidden("请输入 SESSDATA（Cookie 中的 SESSDATA）", "SESSDATA")?;
        let csrf = prompt::ask_non_empty_hidden(
            "请输入 bili_jct（Cookie 中的 bili_jct / csrf）",
            "bili_jct",
        )?;
        (Credentials::new(sessdata, csrf), None, None)
    };

    // 4. 获取视频信息
    let (bvid, page, cid, page_title) = match video_input {
        Some(VideoTarget::BvidPage { bvid, page }) => {
            println!();
            println!("正在查询视频信息...");
            let (page_info, _video_title) = client
                .get_page_info(&bvid, page, Some(&creds.sessdata))
                .await?;
            println!("✓ 视频标题: {}", page_info.part);
            println!("✓ 分页 cid: {}", page_info.cid);
            (bvid, page, page_info.cid, page_info.part)
        }
        Some(VideoTarget::Cid { cid }) => {
            println!("✓ 使用指定 cid: {cid}");
            (String::new(), 0, cid, format!("CID {cid}"))
        }
        None => loop {
            let raw_bvid = prompt::ask_input("请输入视频 bvid")?;
            let bvid = match validate_bvid(&raw_bvid) {
                Ok(v) => v,
                Err(e) => {
                    println!("⚠ {e}，请重新输入");
                    continue;
                }
            };

            let page = prompt::ask_number("请输入分页号")?;
            if page == 0 {
                println!("⚠ 分页号必须大于 0，请重新输入");
                continue;
            }

            println!();
            println!("正在查询视频信息...");
            match client
                .get_page_info(&bvid, page, Some(&creds.sessdata))
                .await
            {
                Ok((page_info, _video_title)) => {
                    println!("✓ 视频标题: {}", page_info.part);
                    println!("✓ 分页 cid: {}", page_info.cid);
                    break (bvid, page, page_info.cid, page_info.part);
                }
                Err(e) => {
                    println!("⚠ 查询失败: {e}");
                    let retry = prompt::ask_confirm("是否重新输入 bvid 和分页号？")?;
                    if !retry {
                        return Err(AppError::Cancelled("取消创建".to_string()));
                    }
                }
            }
        },
    };

    // 5. 获取目标弹幕池
    let pool: u8 = if let Some(pool) = pool_input {
        println!("目标弹幕池: {pool}");
        pool
    } else {
        loop {
            let pool_str = prompt::ask_input_with_default(
                "请输入目标弹幕池（0:普通池 1:字幕池 2:特殊池）",
                "1",
            )?;
            match pool_str
                .parse::<u8>()
                .ok()
                .and_then(|p| validate_pool(p).ok())
            {
                Some(p) => break p,
                None => println!("⚠ 弹幕池必须为 0、1 或 2，请重新输入"),
            }
        }
    };

    // 6. 检测 mode=7 高级弹幕权限
    if parse_result.has_mode7 {
        println!();
        if auto_mode || interface_mode {
            println!("检测到 mode=7 高级弹幕（自动/接口模式：跳过权限检查，继续创建）");
        } else {
            println!("检测到 mode=7 高级弹幕，正在检查发送权限...");

            let mut creds_for_check = creds.clone();
            let mut credentials_updated = false;

            loop {
                match client
                    .check_advanced_permission(&creds_for_check, cid)
                    .await
                {
                    AdvPermissionResult::Granted { .. } => {
                        println!("✓ 高级弹幕发送权限已确认");
                        break;
                    }
                    AdvPermissionResult::Denied { .. } => {
                        println!("⚠ 没有高级弹幕发送权限");
                        let proceed = prompt::ask_confirm(
                            "是否继续创建任务文件？(mode=7 弹幕将保留但发送时可能失败)",
                        )?;
                        if !proceed {
                            return Err(AppError::Cancelled("取消创建".to_string()));
                        }
                        break;
                    }
                    AdvPermissionResult::NeedReAuth => {
                        println!("⚠ 账号未登录或凭据过期/格式无效");
                        if !prompt::ask_confirm("是否重新输入凭据并重试权限检查？")?
                        {
                            return Err(AppError::Cancelled("取消创建".to_string()));
                        }
                        let new_sess =
                            prompt::ask_non_empty_hidden("请重新输入 SESSDATA", "SESSDATA")?;
                        let new_csrf =
                            prompt::ask_non_empty_hidden("请重新输入 bili_jct", "bili_jct")?;
                        creds_for_check = Credentials::new(new_sess, new_csrf);
                        credentials_updated = true;
                    }
                    AdvPermissionResult::Error { message } => {
                        println!("⚠ 检查权限时出错: {message}");
                        let proceed = prompt::ask_confirm("是否继续创建任务文件？")?;
                        if !proceed {
                            return Err(AppError::Cancelled("取消创建".to_string()));
                        }
                        break;
                    }
                }
            }

            if credentials_updated {
                creds = creds_for_check;
            }
        }
    }

    // 7. 组装并保存
    println!();
    let task_file = TaskFile::new(
        bvid.clone(),
        cid,
        page_title,
        creds,
        pool,
        parse_result.tasks,
    );

    let filename_video_id = if bvid.is_empty() {
        format!("cid{cid}")
    } else {
        bvid.clone()
    };
    let output_path_str =
        save_task_file_robust(&task_file, output_path.as_deref(), &filename_video_id, page)?;
    let output_path_display = std::path::PathBuf::from(&output_path_str);

    println!("═══════════════════════════════════════");
    println!("✓ 任务文件已创建: {}", output_path_display.display());
    if task_file.bvid.is_empty() {
        println!("  - 视频: {} (CID: {})", task_file.title, task_file.cid);
    } else {
        println!("  - 视频: {} (BV: {})", task_file.title, task_file.bvid);
    }
    println!("  - 分页: {page}, CID: {}", task_file.cid);
    println!("  - 弹幕数: {} 条", task_file.danmakus.len());
    println!("  - 弹幕池: {}", task_file.pool);
    if let Some(offset) = time_offset_ms
        && offset != 0
    {
        println!("  - 时间偏移: {offset}ms");
    }
    println!("═══════════════════════════════════════");

    Ok(output_path_str)
}

// ═══════════════════════════════════════════════════════════════
//  send 命令（薄壳适配 SendEngine）
// ═══════════════════════════════════════════════════════════════

pub async fn handle_send(task_path: String, options: CliSendOptions) -> AppResult<()> {
    let auto_mode = options.auto_mode;

    if auto_mode {
        println!("═══════════════════════════════════════");
        println!("    DMsender_CLI — 发送弹幕（自动模式）");
        println!("═══════════════════════════════════════");
    } else {
        println!("═══════════════════════════════════════");
        println!("       DMsender_CLI — 发送弹幕");
        println!("═══════════════════════════════════════");
    }
    println!();

    // 1. 加载并校验任务文件基础字段
    let mut task_file = TaskFile::from_file(&task_path)?;
    validate_pool(task_file.pool)?;

    println!("✓ 任务文件已加载: {task_path}");
    if task_file.bvid.is_empty() {
        println!("  - 视频: {} (CID: {})", task_file.title, task_file.cid);
    } else {
        println!("  - 视频: {} (BV: {})", task_file.title, task_file.bvid);
    }
    println!("  - 弹幕总数: {} 条", task_file.danmakus.len());

    if !task_file.credentials().is_complete() {
        if auto_mode {
            return Err(AppError::Unauthorized(
                "任务文件缺少有效的 SESSDATA 或 bili_jct 凭据".to_string(),
            ));
        }
        println!("⚠ 任务文件缺少有效的 SESSDATA 或 bili_jct 凭据，请补充");
        let new_sessdata = prompt::ask_non_empty_hidden("请输入 SESSDATA", "SESSDATA")?;
        let new_csrf = prompt::ask_non_empty_hidden("请输入 bili_jct", "bili_jct")?;
        task_file.update_credentials(&task_path, Credentials::new(new_sessdata, new_csrf))?;
    }

    // 2. 确定起始发送策略
    let effective_send_from = match options.send_from.clone() {
        Some(SendFrom::Last) => {
            if task_file.last_progress_id.is_some() {
                let pending = task_file.get_pending_danmakus().len();
                let done = task_file.danmakus.len().saturating_sub(pending);
                println!("  - 指定从上次进度继续: 已完成 {done} 条，剩余 {pending} 条");
            } else {
                println!("  - 指定从上次进度继续，但任务文件没有历史进度，将从头发送");
            }
            Some(SendFrom::Last)
        }
        Some(SendFrom::Beginning) => {
            println!("  - 指定重置进度并从头发送");
            Some(SendFrom::Beginning)
        }
        Some(SendFrom::Id { id: start_id }) => {
            let pending_count = task_file
                .to_snapshot()
                .pending_danmakus_for(Some(&SendFrom::Id { id: start_id }))
                .len();
            if pending_count == 0 && !task_file.danmakus.is_empty() {
                println!("⚠ 指定的起始 ID={start_id} 大于任务文件中的最大弹幕 ID，未更改任务进度");
                return Ok(());
            }
            println!("  - 指定从 ID={start_id} 开始发送（剩余 {pending_count} 条）");
            Some(SendFrom::Id { id: start_id })
        }
        None => {
            if task_file.last_progress_id.is_some() {
                let pending = task_file.get_pending_danmakus().len();
                let done = task_file.danmakus.len().saturating_sub(pending);
                println!("  - 上次进度: 已完成 {done} 条，剩余 {pending} 条");
                if auto_mode {
                    println!("  - 自动模式：从上次进度继续发送");
                    Some(SendFrom::Last)
                } else {
                    let resume = prompt::ask_confirm("是否从上次进度继续发送？")?;
                    if resume {
                        Some(SendFrom::Last)
                    } else {
                        println!("✓ 已选择重置进度，将从头开始发送");
                        Some(SendFrom::Beginning)
                    }
                }
            } else {
                Some(SendFrom::Last)
            }
        }
    };

    // 3. 检查任务创建时间是否超过一周
    if task_file.is_expired() {
        println!();
        println!("⚠ 任务文件已创建超过一周");
        if auto_mode {
            println!("  自动模式：跳过凭据更新");
        } else {
            let update = prompt::ask_confirm("是否更新 SESSDATA 和 bili_jct？")?;
            if update {
                let new_sessdata = prompt::ask_non_empty_hidden("请输入新的 SESSDATA", "SESSDATA")?;
                let new_csrf = prompt::ask_non_empty_hidden("请输入新的 bili_jct", "bili_jct")?;
                task_file
                    .update_credentials(&task_path, Credentials::new(new_sessdata, new_csrf))?;
                println!("✓ 凭据已更新");
            }
        }
    }

    // 4. 确定发送间隔
    let interval_ms: u64 = if let Some(ms) = options.interval_ms {
        println!("发送间隔: {}", format_millis(ms));
        ms
    } else if auto_mode {
        println!("发送间隔: 10s（自动模式默认值）");
        10_000
    } else {
        loop {
            let interval_str = prompt::ask_input_with_default("请输入发送间隔（秒）", "10")?;
            match interval_str
                .parse::<u64>()
                .ok()
                .and_then(|s| s.checked_mul(1000))
            {
                Some(ms) => break ms,
                None => println!("⚠ 请输入有效的非负整数秒数（且不能溢出）"),
            }
        }
    };

    // 5. 预热 WBI 密钥
    let client = Arc::new(BiliClient::new()?);
    println!();
    println!("正在获取 WBI 签名密钥...");
    client.ensure_wbi_keys().await?;
    println!("✓ WBI 密钥已就绪");

    // 6. 检查待发送数量（提前友好提示）
    let preview_pending = task_file
        .to_snapshot()
        .pending_danmakus_for(effective_send_from.as_ref())
        .len();
    if preview_pending == 0 {
        println!();
        println!("✓ 所有弹幕已发送完毕，无需再次发送");
        return Ok(());
    }

    // 7. 启动核心发送引擎 + 键盘监听器
    let store = Arc::new(JsonFileTaskStore::from_loaded(&task_path, task_file));
    let engine_options = SendOptions {
        mode: if auto_mode {
            InteractionMode::Auto
        } else {
            InteractionMode::Interactive
        },
        interval_ms,
        send_from: effective_send_from,
        retry_interval_ms: options.retry_interval_ms,
        auto_retry: options.auto_retry,
        action_timeout_ms: options.action_timeout_ms,
    };

    let mut running = SendEngine::new(client, store, engine_options).spawn();
    let mut keyboard = KeyboardListener::spawn(running.handle.clone());

    let mut prompt_error: Option<AppError> = None;

    // 8. 消费引擎事件流并驱动终端 UI / 交互
    while let Some(event) = running.events.recv().await {
        match event {
            SendEvent::Started {
                total, interval_ms, ..
            } => {
                println!();
                println!("═══════════════════════════════════════");
                println!(
                    "  开始发送弹幕（共 {total} 条，间隔 {}）",
                    format_millis(interval_ms)
                );
                println!("  按 p 暂停 | 按 q 退出");
                println!("═══════════════════════════════════════");
                println!();
            }
            SendEvent::ItemSending {
                id,
                index,
                total,
                mode,
                msg,
            } => {
                let preview: String = if msg.chars().count() > 30 {
                    msg.chars().take(30).collect::<String>() + "..."
                } else {
                    msg
                };
                print!("[{index}/{total}] ID={id} mode={mode} | \"{preview}\"");
                let _ = std::io::Write::flush(&mut std::io::stdout());
            }
            SendEvent::ItemSent {
                was_retried,
                receipt,
                ..
            } => {
                let dmid_suffix = receipt
                    .dmid
                    .map(|id| format!(" (dmid={id})"))
                    .unwrap_or_default();
                if was_retried {
                    println!("  ✓ 发送成功{dmid_suffix}");
                } else {
                    println!(" ✓ 成功{dmid_suffix}");
                }
            }
            SendEvent::ItemRetrying {
                attempt,
                max_attempts,
                code,
                message,
                wait_ms,
                ..
            } => {
                if attempt == 1 {
                    let freq = match max_attempts {
                        Some(n) => format!("{n}次"),
                        None => "无限次".to_string(),
                    };
                    println!(" [{code}] {message}，进入重试流程（自动尝试{freq}）...");
                }
                let max_label = max_attempts
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "inf".to_string());
                println!(
                    "    等待 {} 后进行重试 {attempt}/{max_label}...",
                    format_millis(wait_ms)
                );
            }
            SendEvent::ErrorReclassified { error, .. } => {
                println!("  ⚠ 重试期间错误类型变化 ({error})，转为对应处理流程");
            }
            SendEvent::ItemSkipped { reason, .. } => {
                println!("  ⏭ 已跳过（{reason}）");
            }
            SendEvent::ItemFailed { code, message, .. } => {
                println!(" ✗ [{code}] {message}");
            }
            SendEvent::CredentialsUpdated => {
                println!("✓ 凭据已更新，重试当前弹幕...");
            }
            SendEvent::IntervalUpdated { interval_ms } => {
                println!("✓ 发送间隔已调整为 {}", format_millis(interval_ms));
            }
            SendEvent::Paused => {
                println!();
                println!("⏸  已暂停（按 c 继续 / 按 q 退出）");
            }
            SendEvent::Resumed => {
                println!("▶  已恢复发送");
            }
            SendEvent::WaitingForAction { prompt } => {
                match handle_cli_interaction(&prompt, &mut keyboard, &running.handle).await {
                    Ok(reply) => {
                        let _ = running.handle.resolve_interaction(prompt.request_id, reply);
                    }
                    Err(err) => {
                        let _ = running.handle.stop();
                        prompt_error = Some(err);
                    }
                }
            }
            SendEvent::ActionTimedOut { danmaku_id, .. } => {
                println!();
                println!("⏱  等待人工处理超时（ID={danmaku_id}），已保留断点并自动退出");
            }
            SendEvent::Warning { message } => {
                println!("⚠ {message}");
            }
            SendEvent::Finished { summary } => {
                print_summary(&summary);
            }
            SendEvent::StateChanged { .. } | SendEvent::InteractionResolved { .. } => {}
        }
    }

    KeyboardListener::stop(&mut keyboard).await;

    let engine_result = running
        .join
        .await
        .map_err(|e| AppError::Io(std::io::Error::other(format!("发送引擎任务异常: {e}"))))?;

    if let Some(err) = prompt_error {
        return Err(err);
    }

    engine_result.map(|_| ())
}

async fn handle_cli_interaction(
    prompt: &InteractionPrompt,
    keyboard: &mut Option<KeyboardListener>,
    handle: &SendHandle,
) -> AppResult<InteractionReply> {
    let kind = prompt.kind.clone();
    KeyboardListener::pause_during(keyboard, handle, move || match kind {
        InteractionKind::ReAuth { code, message } => {
            println!();
            println!("⚠ [{code}] {message}");
            if !prompt::ask_confirm("是否更新凭据并重试当前弹幕？")? {
                return Ok(InteractionReply::Stop);
            }
            let new_sessdata = prompt::ask_non_empty_hidden("请输入新的 SESSDATA", "SESSDATA")?;
            let new_csrf = prompt::ask_non_empty_hidden("请输入新的 bili_jct", "bili_jct")?;
            Ok(InteractionReply::UpdateCredentials {
                credentials: Credentials::new(new_sessdata, new_csrf),
            })
        }
        InteractionKind::Modify {
            code,
            message,
            danmaku,
        } => {
            println!();
            println!("⚠ [{code}] {message}");
            let meta =
                serde_json::to_string_pretty(&danmaku).unwrap_or_else(|_| format!("{danmaku:?}"));
            println!("  失败弹幕数据:");
            println!("{meta}");
            match prompt::ask_modify_choice()? {
                ModifyChoice::Skip => Ok(InteractionReply::Skip),
                ModifyChoice::Exit => Ok(InteractionReply::Stop),
                ModifyChoice::Modify => {
                    let patch = prompt::ask_modified_danmaku(&danmaku)?;
                    Ok(InteractionReply::ModifyDanmaku { patch })
                }
            }
        }
        InteractionKind::RetryExhausted {
            attempts,
            last_code,
            last_message,
        } => {
            println!("  ⚠ {attempts}次重试均失败 ([{last_code}] {last_message})");
            if prompt::ask_confirm("是否继续重试？(N=跳过此条)")? {
                Ok(InteractionReply::ContinueRetry)
            } else {
                Ok(InteractionReply::Skip)
            }
        }
        InteractionKind::Fatal { .. } => {
            if prompt::ask_confirm_default_no("是否退出发送程序？")? {
                Ok(InteractionReply::Stop)
            } else {
                Ok(InteractionReply::ContinueAfterFatal)
            }
        }
    })
    .await
}

fn print_summary(summary: &RunSummary) {
    println!();
    println!("═══════════════════════════════════════");
    println!("  发送结束 ({})", format_stop_reason(&summary.stop_reason));
    println!("  - 成功: {} 条", summary.sent);
    println!("  - 跳过: {} 条", summary.skipped);
    println!("  - 失败: {} 条", summary.failed);
    println!("═══════════════════════════════════════");
}

fn format_stop_reason(reason: &StopReason) -> &'static str {
    match reason {
        StopReason::Completed => "全部完成",
        StopReason::NoPendingItems => "无待发送弹幕",
        StopReason::UserStopped => "用户停止",
        StopReason::ActionTimeout => "等待人工决策超时",
        StopReason::FatalError { .. } => "致命错误中止",
        StopReason::ReAuthRequired { .. } => "需要重新认证",
        StopReason::CommandChannelClosed => "控制通道关闭",
    }
}

fn format_millis(ms: u64) -> String {
    if ms.is_multiple_of(1000) {
        format!("{}s", ms / 1000)
    } else {
        format!("{ms}ms")
    }
}

// ═══════════════════════════════════════════════════════════════
//  本地文件读写工具（仅 CLI 使用）
// ═══════════════════════════════════════════════════════════════

async fn read_xml_source(client: &BiliClient, path: &str) -> AppResult<String> {
    if path.starts_with("http://") || path.starts_with("https://") {
        client.fetch_url_text_limited(path, CLI_MAX_XML_BYTES).await
    } else {
        let content = tokio::fs::read_to_string(path).await?;
        Ok(content)
    }
}

fn generate_default_filename(bvid: &str, page: u32) -> String {
    use std::hash::{BuildHasher, Hasher};
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let ts = now.as_secs();
    let random: u64 = {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_usize(42);
        h.write_u128(now.as_nanos());
        h.finish()
    };
    format!("{bvid}_p{page}_{ts}_{random:016x}.json")
}

fn ensure_default_tasks_dir() -> std::path::PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let tasks_dir = exe_dir.join("tasks");
    let _ = std::fs::create_dir_all(&tasks_dir);
    tasks_dir
}

fn resolve_custom_output_path(raw: &str, bvid: &str, page: u32) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("--output 路径不能为空".to_string()));
    }

    let is_dir = trimmed.ends_with('/') || trimmed.ends_with('\\');
    let path = std::path::PathBuf::from(trimmed);

    if is_dir {
        std::fs::create_dir_all(&path)?;
        let filename = generate_default_filename(bvid, page);
        Ok(path.join(filename).to_string_lossy().to_string())
    } else {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        Ok(trimmed.to_string())
    }
}

fn try_save_custom_path(
    task_file: &TaskFile,
    raw: &str,
    bvid: &str,
    page: u32,
) -> AppResult<String> {
    let resolved = resolve_custom_output_path(raw, bvid, page)?;
    task_file.to_file(&resolved)?;
    Ok(resolved)
}

fn save_task_file_robust(
    task_file: &TaskFile,
    custom_path: Option<&str>,
    bvid: &str,
    page: u32,
) -> AppResult<String> {
    if let Some(raw) = custom_path {
        match try_save_custom_path(task_file, raw, bvid, page) {
            Ok(resolved) => return Ok(resolved),
            Err(AppError::Io(e)) => {
                println!("⚠ 写入指定路径失败: {e}，回退到默认 tasks/ 目录");
            }
            Err(other) => return Err(other),
        }
    }

    let tasks_dir = ensure_default_tasks_dir();
    let filename = generate_default_filename(bvid, page);
    let default_path = tasks_dir.join(&filename);
    let default_str = default_path.to_string_lossy().to_string();
    task_file.to_file(&default_str)?;
    Ok(default_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_save_task_file_robust_falls_back_when_custom_parent_is_file() {
        let dir = std::env::temp_dir();
        let blocker_file = dir.join(format!("dmsender_blocker_{}", std::process::id()));
        std::fs::write(&blocker_file, b"not a directory").unwrap();

        let bad_output = blocker_file.join("nested").join("task.json");
        let bad_output_str = bad_output.to_string_lossy().to_string();

        let task_file = TaskFile::new(
            "BV1xx411c7mD".to_string(),
            12345,
            "test".to_string(),
            Credentials::new("sess", "csrf"),
            1,
            vec![],
        );

        let saved_path =
            save_task_file_robust(&task_file, Some(&bad_output_str), "BV1xx411c7mD", 1).unwrap();
        assert_ne!(saved_path, bad_output_str);
        assert!(std::path::Path::new(&saved_path).exists());

        let _ = std::fs::remove_file(&saved_path);
        let _ = std::fs::remove_file(&blocker_file);
    }
}
