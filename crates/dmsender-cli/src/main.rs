mod args;
mod keyboard;
mod prompt;
mod runner;

use clap::Parser;
use dmsender_core::validate::{
    parse_auto_retry, parse_remove_modes, parse_send_from, parse_timeoffset, validate_bvid,
    validate_cid, validate_page, validate_pool,
};
use dmsender_core::{AppError, AppResult, Credentials, VideoTarget};

use crate::args::{Cli, Command};
use crate::runner::{CliSendOptions, CreateInputs};

fn parse_create_inputs(
    sessdata: Option<String>,
    bili_jct: Option<String>,
    bvid: Option<String>,
    page: Option<u32>,
    cid: Option<u64>,
    pool: Option<u8>,
) -> AppResult<Option<CreateInputs>> {
    let interface_mode = sessdata.is_some()
        || bili_jct.is_some()
        || bvid.is_some()
        || page.is_some()
        || cid.is_some()
        || pool.is_some();
    if !interface_mode {
        return Ok(None);
    }

    let sessdata = required_non_empty(sessdata, "--sessdata")?;
    let csrf = required_non_empty(bili_jct, "--bili_jct")?;
    let pool =
        pool.ok_or_else(|| AppError::InvalidInput("接口模式缺少必需参数 --pool".to_string()))?;
    validate_pool(pool)?;

    let video = match (bvid, page, cid) {
        (Some(bvid), Some(page), None) => {
            let bvid = validate_bvid(&bvid)?;
            let page = validate_page(page)?;
            VideoTarget::BvidPage { bvid, page }
        }
        (None, None, Some(cid)) => {
            let cid = validate_cid(cid)?;
            VideoTarget::Cid { cid }
        }
        (Some(_), Some(_), Some(_)) => {
            return Err(AppError::InvalidInput(
                "视频信息只能指定 --bvid + --page 或 --cid，不能同时使用".to_string(),
            ));
        }
        _ => {
            return Err(AppError::InvalidInput(
                "接口模式缺少视频信息：请指定 --bvid <BVID> --page <PAGE>，或直接指定 --cid <CID>"
                    .to_string(),
            ));
        }
    };

    Ok(Some(CreateInputs {
        credentials: Credentials::new(sessdata, csrf),
        video,
        pool,
    }))
}

fn required_non_empty(value: Option<String>, name: &str) -> AppResult<String> {
    let value =
        value.ok_or_else(|| AppError::InvalidInput(format!("接口模式缺少必需参数 {name}")))?;
    let value = value.trim().to_string();
    if value.is_empty() {
        return Err(AppError::InvalidInput(format!("{name} 不能为空")));
    }
    Ok(value)
}

fn build_cli_send_options(
    auto_mode: bool,
    interval: Option<u64>,
    sendfrom: Option<String>,
    retryinterval: Option<u64>,
    autoretryfrequency: Option<String>,
    action_timeout: Option<u64>,
) -> AppResult<CliSendOptions> {
    Ok(CliSendOptions {
        auto_mode,
        interval_ms: interval,
        send_from: parse_send_from(sendfrom.as_deref())?,
        retry_interval_ms: retryinterval.unwrap_or(10_000),
        auto_retry: parse_auto_retry(autoretryfrequency.as_deref())?,
        action_timeout_ms: action_timeout,
    })
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("错误: {e}");
        std::process::exit(1);
    }
}

async fn run() -> AppResult<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::Create {
            xml_path,
            rigor,
            output,
            sendafter,
            timeoffset,
            auto,
            sessdata,
            bili_jct,
            bvid,
            page,
            cid,
            pool,
            remove,
            interval,
            sendfrom,
            retryinterval,
            autoretryfrequency,
            action_timeout,
        } => {
            let create_inputs = parse_create_inputs(sessdata, bili_jct, bvid, page, cid, pool)?;
            let remove_arg = remove.as_ref().map(|inner| inner.as_deref());
            let remove_modes = parse_remove_modes(remove_arg)?;
            let time_offset_ms = parse_timeoffset(timeoffset.as_deref())?;
            let send_options = build_cli_send_options(
                auto,
                interval,
                sendfrom,
                retryinterval,
                autoretryfrequency,
                action_timeout,
            )?;
            let task_path = runner::handle_create(
                xml_path,
                rigor,
                output,
                time_offset_ms,
                create_inputs,
                remove_modes,
                auto && sendafter,
            )
            .await?;
            if sendafter {
                runner::handle_send(task_path, send_options).await?;
            }
        }
        Command::Send {
            task_path,
            auto,
            interval,
            sendfrom,
            retryinterval,
            autoretryfrequency,
            action_timeout,
        } => {
            let send_options = build_cli_send_options(
                auto,
                interval,
                sendfrom,
                retryinterval,
                autoretryfrequency,
                action_timeout,
            )?;
            runner::handle_send(task_path, send_options).await?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_create_inputs_requires_pool_in_interface_mode() {
        let result = parse_create_inputs(
            Some("sess".to_string()),
            Some("csrf".to_string()),
            None,
            None,
            Some(123),
            None,
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_cli_parses_negative_timeoffset_with_space() {
        let cli = Cli::try_parse_from(["DMsender", "create", "sample.xml", "--timeoffset", "-500"])
            .unwrap();
        match cli.command {
            Command::Create { timeoffset, .. } => {
                assert_eq!(parse_timeoffset(timeoffset.as_deref()).unwrap(), Some(-500));
            }
            _ => panic!("expected Create command"),
        }
    }

    #[test]
    fn test_parse_create_inputs_rejects_zero_page_cid_and_bad_bvid() {
        assert!(
            parse_create_inputs(
                Some("sess".to_string()),
                Some("csrf".to_string()),
                Some("BV1xx411c7mD".to_string()),
                Some(0),
                None,
                Some(1),
            )
            .is_err()
        );

        assert!(
            parse_create_inputs(
                Some("sess".to_string()),
                Some("csrf".to_string()),
                None,
                None,
                Some(0),
                Some(1),
            )
            .is_err()
        );

        assert!(
            parse_create_inputs(
                Some("sess".to_string()),
                Some("csrf".to_string()),
                Some("BV1xx&foo=1".to_string()),
                Some(1),
                None,
                Some(1),
            )
            .is_err()
        );
    }
}
