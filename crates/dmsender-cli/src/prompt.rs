use dialoguer::Password;
use dmsender_core::{AppError, AppResult, DanmakuPatch, DanmakuTask};
use inquire::{Confirm, CustomType, Select, Text};

fn map_inquire_err(e: inquire::InquireError) -> AppError {
    AppError::Cancelled(format!("用户取消: {e}"))
}

/// 询问用户输入字符串
pub fn ask_input(prompt: &str) -> AppResult<String> {
    Text::new(prompt)
        .prompt()
        .map_err(map_inquire_err)
        .map(|s| s.trim().to_string())
}

/// 询问用户输入字符串，带默认值
pub fn ask_input_with_default(prompt: &str, default: &str) -> AppResult<String> {
    Text::new(prompt)
        .with_default(default)
        .prompt()
        .map_err(map_inquire_err)
        .map(|s| s.trim().to_string())
}

/// 询问用户输入字符串，隐藏输入
pub fn ask_hidden_input(prompt: &str) -> AppResult<String> {
    let input = Password::new()
        .with_prompt(prompt)
        .interact()
        .map_err(|e| AppError::Cancelled(format!("用户取消输入: {e}")))?;

    Ok(input.trim().to_string())
}

/// 循环询问非空隐藏输入
pub fn ask_non_empty_hidden(prompt_text: &str, field_name: &str) -> AppResult<String> {
    loop {
        let input = ask_hidden_input(prompt_text)?;
        if input.trim().is_empty() {
            println!("⚠ {field_name} 不能为空，请重新输入");
            continue;
        }
        return Ok(input);
    }
}

/// 询问用户输入数字
pub fn ask_number(prompt: &str) -> AppResult<u32> {
    CustomType::<u32>::new(prompt)
        .with_error_message("请输入有效的数字")
        .prompt()
        .map_err(map_inquire_err)
}

/// 询问用户确认 (Y/N)，默认值为 true
pub fn ask_confirm(prompt: &str) -> AppResult<bool> {
    Confirm::new(prompt)
        .with_default(true)
        .prompt()
        .map_err(map_inquire_err)
}

/// 询问用户确认 (Y/N)，默认值为 false
pub fn ask_confirm_default_no(prompt: &str) -> AppResult<bool> {
    Confirm::new(prompt)
        .with_default(false)
        .prompt()
        .map_err(map_inquire_err)
}

/// 弹幕修改选项
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModifyChoice {
    Skip,
    Modify,
    Exit,
}

impl std::fmt::Display for ModifyChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModifyChoice::Skip => write!(f, "跳过此条弹幕"),
            ModifyChoice::Modify => write!(f, "修改弹幕参数后重试"),
            ModifyChoice::Exit => write!(f, "退出发送程序"),
        }
    }
}

/// 询问用户：跳过 / 修改 / 退出
pub fn ask_modify_choice() -> AppResult<ModifyChoice> {
    let items = vec![ModifyChoice::Skip, ModifyChoice::Modify, ModifyChoice::Exit];

    Select::new("请选择操作", items)
        .prompt()
        .map_err(map_inquire_err)
}

fn ask_parsed_with_default<T, P>(
    label: &str,
    default: &str,
    parser: P,
    err_msg: &str,
) -> AppResult<T>
where
    P: Fn(&str) -> Option<T>,
{
    loop {
        let raw = ask_input_with_default(label, default)?;
        if let Some(val) = parser(&raw) {
            return Ok(val);
        }
        println!("  ⚠ {err_msg}");
    }
}

/// 交互式询问修改后的弹幕参数
pub fn ask_modified_danmaku(base: &DanmakuTask) -> AppResult<DanmakuPatch> {
    let new_mode = ask_parsed_with_default(
        "mode",
        &base.mode.to_string(),
        |s| s.parse::<u8>().ok(),
        "请输入合法的 mode（0~255 整数）",
    )?;

    let new_msg = ask_input_with_default("msg", &base.msg)?;

    let new_progress = ask_parsed_with_default(
        "progress/ms",
        &base.progress.to_string(),
        |s| s.parse::<u64>().ok(),
        "请输入合法的 progress（非负整数毫秒）",
    )?;

    let new_color = ask_parsed_with_default(
        "color",
        &base.color.to_string(),
        |s| s.parse::<u32>().ok().filter(|&c| c <= 16_777_215),
        "请输入合法的 color（0~16777215 整数）",
    )?;

    let new_fontsize = ask_parsed_with_default(
        "fontsize",
        &base.fontsize.to_string(),
        |s| s.parse::<u8>().ok().filter(|&f| f > 0),
        "请输入合法的 fontsize（1~255 整数）",
    )?;

    Ok(DanmakuPatch {
        mode: new_mode,
        msg: new_msg,
        progress: new_progress,
        color: new_color,
        fontsize: new_fontsize,
    })
}
