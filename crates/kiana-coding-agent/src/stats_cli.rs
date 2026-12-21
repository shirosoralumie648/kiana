//! 解析统计区间和输出选项，日期或参数错误在查询前返回给命令行调用方。

use std::path::{Path, PathBuf};

use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_session_core::stats::{StatsError, StatsFilter, report_to_json};
use kiana_session_core::stats_cache::StatsCache;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::cli::setup::{CliExit, CliResult, Output};

const USAGE: &str = "Usage: kiana stats [--days N] [--since DATE] [--until DATE] [--model MODEL] [--project PROJECT] [--no-cache] [--json] [--pretty]";

pub fn run(
    args: &[String],
    agent_dir: &Path,
    output: &Output,
    cancel: &CancellationToken,
) -> CliResult<i32> {
    run_with_policy(
        args,
        agent_dir,
        SettingsLoadPolicy::default(),
        output,
        cancel,
    )
}

pub(crate) fn run_with_policy(
    args: &[String],
    agent_dir: &Path,
    settings_policy: SettingsLoadPolicy,
    output: &Output,
    cancel: &CancellationToken,
) -> CliResult<i32> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    run_at(args, agent_dir, &cwd, settings_policy, output, cancel)
}

pub(crate) fn run_at(
    args: &[String],
    agent_dir: &Path,
    cwd: &Path,
    settings_policy: SettingsLoadPolicy,
    output: &Output,
    cancel: &CancellationToken,
) -> CliResult<i32> {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        output.write_line_stdout(USAGE);
        return Ok(0);
    }
    let filter = match parse(args) {
        Ok(filter) => filter,
        Err(Some(argument)) => {
            output.write_line_stderr(&format!("Invalid stats argument: {argument}\n{USAGE}"));
            return Err(CliExit::new(1));
        }
        Err(None) => return report_error(StatsError::InvalidRange, output),
    };
    let settings =
        crate::sessions_cli::read_only_settings(&cwd.to_string_lossy(), agent_dir, settings_policy);
    let root = crate::app::all_sessions_root(agent_dir, &settings);
    let report = match StatsCache::new(agent_dir.join("stats-cache.json")).scan_with_cancel(
        root,
        &filter,
        || cancel.is_cancelled(),
    ) {
        Ok(report) => report,
        Err(error) => return report_error(error, output),
    };
    let pretty = args.iter().any(|arg| arg == "--pretty");
    if pretty || args.iter().any(|arg| arg == "--json") {
        output.write_line_stdout(&report_to_json(&report, pretty));
    } else {
        output.write_line_stdout(&format!(
            "{} sessions, {} messages, {} tokens, ${:.4}\nActivity streak: {} days (longest: {})",
            report.sessions,
            report.messages,
            report.total_tokens,
            report.total_cost_usd,
            report.streak.current_days,
            report.streak.longest_days,
        ));
        for day in &report.daily_activity {
            output.write_line_stdout(&format!("{}: {} messages", day.date, day.messages));
        }
        for model in &report.models {
            output.write_line_stdout(&format!("{}: {} tokens", model.model, model.tokens));
        }
        for warning in &report.cache_warnings {
            output.write_line_stderr(&format!("Warning: {warning}"));
        }
        if report.corrupt_files > 0 {
            output.write_line_stdout(&format!("Skipped {} corrupt files", report.corrupt_files));
        }
    }
    Ok(0)
}

fn parse(args: &[String]) -> Result<StatsFilter, Option<&str>> {
    let mut filter = StatsFilter::default();
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let value = |args: &mut std::iter::Map<_, _>| {
            args.next()
                .filter(|value: &&str| !value.is_empty() && !value.starts_with("--"))
                .ok_or(Some(arg))
        };
        match arg {
            "--days" => {
                filter.days = Some(
                    value(&mut args)?
                        .parse::<u32>()
                        .ok()
                        .filter(|days| *days > 0)
                        .ok_or(None)?,
                );
            }
            "--since" => filter.since_ms = Some(parse_date(value(&mut args)?)?),
            "--until" => filter.until_ms = Some(parse_date(value(&mut args)?)?),
            "--model" => filter.model = Some(value(&mut args)?.to_owned()),
            "--project" => filter.project = Some(value(&mut args)?.to_owned()),
            "--no-cache" => filter.no_cache = true,
            "--json" | "--pretty" => {}
            _ => return Err(Some(arg)),
        }
    }
    Ok(filter)
}

fn parse_date(value: &str) -> Result<i64, Option<&str>> {
    kiana_ai::model_catalog::js_date_parse(value)
        .map(|timestamp| timestamp as i64)
        .ok_or(None)
}

fn report_error(error: StatsError, output: &Output) -> CliResult<i32> {
    output.write_line_stdout(&kiana_json::js_object::stringify(&json!({
        "error": { "code": error.code(), "message": error.to_string() },
    })));
    Err(CliExit::new(if matches!(error, StatsError::InvalidRange) {
        2
    } else {
        1
    }))
}
