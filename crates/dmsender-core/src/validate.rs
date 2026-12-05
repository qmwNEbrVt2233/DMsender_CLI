use crate::error::{AppError, AppResult};
use crate::model::{AutoRetry, Credentials, DanmakuPatch, SendFrom};

/// 校验并规范化 bvid
pub fn validate_bvid(raw: &str) -> AppResult<String> {
    let bvid = raw.trim();
    if bvid.is_empty() {
        return Err(AppError::InvalidInput("bvid 不能为空".to_string()));
    }
    if !bvid.to_uppercase().starts_with("BV")
        || bvid.len() < 3
        || !bvid.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Err(AppError::InvalidInput(
            "bvid 格式不正确，应以 BV 开头且仅包含字母和数字".to_string(),
        ));
    }
    Ok(bvid.to_string())
}

/// 校验分页号（必须大于 0）
pub fn validate_page(page: u32) -> AppResult<u32> {
    if page == 0 {
        return Err(AppError::InvalidInput("分页号 page 必须大于 0".to_string()));
    }
    Ok(page)
}

/// 校验 cid（必须大于 0）
pub fn validate_cid(cid: u64) -> AppResult<u64> {
    if cid == 0 {
        return Err(AppError::InvalidInput("cid 必须大于 0".to_string()));
    }
    Ok(cid)
}

/// 校验弹幕池（0:普通池 1:字幕池 2:特殊池）
pub fn validate_pool(pool: u8) -> AppResult<u8> {
    if pool > 2 {
        return Err(AppError::InvalidInput(format!(
            "弹幕池配置无效: pool={pool}（必须为 0、1 或 2）"
        )));
    }
    Ok(pool)
}

/// 校验凭据非空
pub fn validate_credentials(creds: &Credentials) -> AppResult<()> {
    if creds.sessdata.trim().is_empty() || creds.csrf.trim().is_empty() {
        return Err(AppError::Unauthorized(
            "缺少有效的 SESSDATA 或 bili_jct 凭据".to_string(),
        ));
    }
    Ok(())
}

/// 校验修改后的弹幕字段
pub fn validate_danmaku_patch(patch: &DanmakuPatch) -> AppResult<()> {
    if patch.color > 16_777_215 {
        return Err(AppError::InvalidInput(
            "color 必须在 0~16777215 之间".to_string(),
        ));
    }
    if patch.fontsize == 0 {
        return Err(AppError::InvalidInput(
            "fontsize 必须在 1~255 之间".to_string(),
        ));
    }
    Ok(())
}

/// 解析时间偏移量，格式为 +/-TIME(ms)
pub fn parse_timeoffset(raw: Option<&str>) -> AppResult<Option<i64>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let s = raw.trim();
    if s.is_empty() {
        return Err(AppError::InvalidInput(
            "timeoffset 不能为空，应为整数（毫秒），例如 +1000 或 -500".to_string(),
        ));
    }
    let normalized = s.strip_prefix('+').unwrap_or(s);
    let offset = normalized.parse::<i64>().map_err(|_| {
        AppError::InvalidInput(format!(
            "timeoffset 格式无效: {s}，应为整数（毫秒），例如 +1000 或 -500"
        ))
    })?;
    Ok(Some(offset))
}

/// 解析 --remove 规则：
/// - `None`（未传标识）→ 默认移除 `[8, 9]`
/// - `Some(None)` 或 `Some(Some(""))` → 不移除任何 mode
/// - `Some(Some("mode=1,2,3"))` → 移除指定 mode 列表
pub fn parse_remove_modes(raw: Option<Option<&str>>) -> AppResult<Vec<u8>> {
    let Some(raw) = raw else {
        return Ok(vec![8, 9]);
    };
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let modes = trimmed
        .strip_prefix("mode=")
        .ok_or_else(|| AppError::InvalidInput("remove 格式错误，应为 mode=1,2,3".to_string()))?;
    if modes.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "remove 至少需要指定一个 mode".to_string(),
        ));
    }

    let mut parsed = Vec::new();
    for mode in modes.split(',') {
        let mode = mode.trim();
        if mode.is_empty() {
            return Err(AppError::InvalidInput(
                "remove 中存在空的 mode 项".to_string(),
            ));
        }
        let mode = mode
            .parse::<u8>()
            .map_err(|_| AppError::InvalidInput(format!("remove 中的 mode={mode} 不是合法数字")))?;
        if !parsed.contains(&mode) {
            parsed.push(mode);
        }
    }
    Ok(parsed)
}

/// 解析发送起始位置（last / start / 正整数 ID）
pub fn parse_send_from(raw: Option<&str>) -> AppResult<Option<SendFrom>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("last") {
        return Ok(Some(SendFrom::Last));
    }
    if raw.eq_ignore_ascii_case("beginning") || raw.eq_ignore_ascii_case("start") {
        return Ok(Some(SendFrom::Beginning));
    }
    let id = raw
        .parse::<u64>()
        .map_err(|_| AppError::InvalidInput("sendfrom 应为 last 或正整数 ID".to_string()))?;
    if id == 0 {
        return Err(AppError::InvalidInput("sendfrom ID 必须大于 0".to_string()));
    }
    Ok(Some(SendFrom::Id { id }))
}

/// 解析自动重试次数（正整数或 inf）
pub fn parse_auto_retry(raw: Option<&str>) -> AppResult<AutoRetry> {
    let Some(raw) = raw else {
        return Ok(AutoRetry::default());
    };
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("inf") {
        return Ok(AutoRetry::Infinite);
    }
    let attempts = raw
        .parse::<u32>()
        .map_err(|_| AppError::InvalidInput("autoretryfrequency 应为正整数或 inf".to_string()))?;
    if attempts == 0 {
        return Err(AppError::InvalidInput(
            "autoretryfrequency 必须大于 0，或使用 inf".to_string(),
        ));
    }
    Ok(AutoRetry::Finite { attempts })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_bvid() {
        assert_eq!(validate_bvid(" BV1xx411c7mD ").unwrap(), "BV1xx411c7mD");
        assert!(validate_bvid("").is_err());
        assert!(validate_bvid("BV").is_err());
        assert!(validate_bvid("BV1xx&foo=1").is_err());
        assert!(validate_bvid("av12345").is_err());
    }

    #[test]
    fn test_validate_pool_page_cid() {
        assert_eq!(validate_pool(0).unwrap(), 0);
        assert_eq!(validate_pool(2).unwrap(), 2);
        assert!(validate_pool(3).is_err());
        assert!(validate_page(0).is_err());
        assert!(validate_cid(0).is_err());
    }

    #[test]
    fn test_parse_remove_modes() {
        assert_eq!(parse_remove_modes(None).unwrap(), vec![8, 9]);
        assert!(parse_remove_modes(Some(None)).unwrap().is_empty());
        assert!(parse_remove_modes(Some(Some(""))).unwrap().is_empty());
        assert_eq!(
            parse_remove_modes(Some(Some("mode=1,2,3,8,9"))).unwrap(),
            vec![1, 2, 3, 8, 9]
        );
        assert!(parse_remove_modes(Some(Some("1,2"))).is_err());
    }

    #[test]
    fn test_parse_timeoffset() {
        assert_eq!(parse_timeoffset(None).unwrap(), None);
        assert_eq!(parse_timeoffset(Some("+1000")).unwrap(), Some(1000));
        assert_eq!(parse_timeoffset(Some("-500")).unwrap(), Some(-500));
        assert_eq!(parse_timeoffset(Some("250")).unwrap(), Some(250));
        assert!(parse_timeoffset(Some("abc")).is_err());
        assert!(parse_timeoffset(Some("  ")).is_err());
    }

    #[test]
    fn test_parse_send_from_and_auto_retry() {
        assert_eq!(parse_send_from(Some("last")).unwrap(), Some(SendFrom::Last));
        assert_eq!(
            parse_send_from(Some("42")).unwrap(),
            Some(SendFrom::Id { id: 42 })
        );
        assert!(parse_send_from(Some("0")).is_err());

        assert_eq!(parse_auto_retry(Some("inf")).unwrap(), AutoRetry::Infinite);
        assert_eq!(
            parse_auto_retry(Some("3")).unwrap(),
            AutoRetry::Finite { attempts: 3 }
        );
        assert!(parse_auto_retry(Some("0")).is_err());
    }
}
