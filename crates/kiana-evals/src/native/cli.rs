use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use kiana_ai::types::ModelThinkingLevel;

use crate::cli::write_stdout_line;

use super::{
    CommandOutput, CommandRunner, DEFAULT_TOOLS, ModelBackend, NativeError, NativeRunOptions,
    NativeRunner, NativeSuiteResults,
};

const USAGE: &str = "Usage: kiana-evals native --suite <name> [--trials N] [--sandbox] [--suite-root DIR] [--artifacts DIR] [--task ID] [--max-attempts N] [--timeout-ms N] [--provider ID --model ID [--thinking LEVEL] [--api-key-env VAR]] [--tools NAME,...|none] [--dry-run] [--replay FILE]";

/// Parse the native suite command line without opening credentials or initializing the sandbox.
pub fn parse_cli(args: &[String]) -> Result<NativeRunOptions, NativeError> {
    let mut options = NativeRunOptions::default();
    let mut provider = None;
    let mut model = None;
    let mut thinking = None;
    let mut api_key_env = None;
    let mut index = 0;
    while index < args.len() {
        let argument = &args[index];
        let mut next = || -> Result<String, NativeError> {
            index += 1;
            args.get(index)
                .cloned()
                .filter(|value| !value.is_empty() && !value.starts_with("--"))
                .ok_or_else(|| NativeError::message(format!("Missing value for {argument}.")))
        };
        match argument.as_str() {
            "--suite" => options.suite = next()?,
            "--trials" => options.trials = positive_number(&next()?, "--trials")?,
            "--suite-root" => options.suite_root = PathBuf::from(next()?),
            "--artifacts" => options.artifacts_dir = PathBuf::from(next()?),
            "--task" => options.task_filter = Some(next()?),
            "--max-attempts" => {
                options.max_attempts = Some(positive_number(&next()?, "--max-attempts")?);
            }
            "--timeout-ms" => {
                let value = next()?;
                let millis = value
                    .parse::<u64>()
                    .ok()
                    .filter(|millis| *millis > 0)
                    .ok_or_else(|| {
                        NativeError::message(format!("Invalid --timeout-ms value: {value}"))
                    })?;
                options.command_timeout = Duration::from_millis(millis);
            }
            "--provider" => provider = Some(next()?),
            "--model" => model = Some(next()?),
            "--api-key-env" => api_key_env = Some(next()?),
            "--thinking" => thinking = Some(parse_thinking(&next()?)?),
            "--tools" => options.tools = parse_tools(&next()?)?,
            "--replay" => options.replay = Some(PathBuf::from(next()?)),
            "--sandbox" => options.sandbox = true,
            "--dry-run" => options.dry_run = true,
            other => {
                return Err(NativeError::message(format!(
                    "Unknown argument: {other}. {USAGE}"
                )));
            }
        }
        index += 1;
    }
    options.backend = match (provider, model) {
        (None, None) if thinking.is_none() && api_key_env.is_none() => ModelBackend::Mock,
        (Some(provider), Some(model)) => ModelBackend::Live {
            provider,
            model,
            api_key_env,
            thinking: thinking.unwrap_or_default(),
        },
        _ => {
            return Err(NativeError::message(
                "Live models require both --provider and --model. --thinking and --api-key-env apply to live models.",
            ));
        }
    };
    Ok(options)
}

fn positive_number(value: &str, flag: &str) -> Result<u32, NativeError> {
    value
        .parse::<u32>()
        .ok()
        .filter(|number| *number > 0)
        .ok_or_else(|| NativeError::message(format!("Invalid {flag} value: {value}")))
}

fn parse_thinking(value: &str) -> Result<ModelThinkingLevel, NativeError> {
    serde_json::from_value(serde_json::Value::String(value.to_ascii_lowercase())).map_err(|_| {
        NativeError::message(format!(
            "Invalid --thinking value: {value}. Use off, minimal, low, medium, high, xhigh, or max."
        ))
    })
}

fn parse_tools(value: &str) -> Result<Vec<String>, NativeError> {
    if value == "none" {
        return Ok(Vec::new());
    }
    let mut tools = Vec::new();
    for tool in value.split(',').map(str::trim) {
        if !DEFAULT_TOOLS.contains(&tool) {
            return Err(NativeError::message(format!(
                "Unknown --tools name: {tool}"
            )));
        }
        if !tools.iter().any(|selected| selected == tool) {
            tools.push(tool.to_string());
        }
    }
    Ok(tools)
}

struct NoopRunner;

#[async_trait]
impl CommandRunner for NoopRunner {
    async fn run(
        &self,
        _command: &[String],
        _cwd: &Path,
        _timeout: Duration,
    ) -> Result<CommandOutput, NativeError> {
        Err(NativeError::message(
            "command runner is not available in replay/dry-run mode",
        ))
    }
}

/// Run the native evaluation command.
pub async fn run_cli(args: &[String]) -> Result<i32, NativeError> {
    if args.len() == 1 && matches!(args[0].as_str(), "--help" | "-h") {
        write_stdout_line(format_args!("{USAGE}"));
        return Ok(0);
    }
    let options = parse_cli(args)?;
    let task_filter = options.task_filter.clone();
    let mut runner = if options.replay.is_some() || options.dry_run {
        NativeRunner::with_command_runner(options, Arc::new(NoopRunner))
    } else {
        NativeRunner::with_sandbox(options)?
    };
    let results = runner.run().await?;
    print_summary(&results);
    let passed = task_filter.map_or(results.summary.all_passed, |id| {
        results
            .summary
            .per_task
            .get(&id)
            .is_some_and(|task| task.pass_at_k.is_some() && task.passed_trials > 0)
    });
    Ok(if passed { 0 } else { 1 })
}

/// Display summary metrics and scored coverage.
pub fn print_summary(results: &NativeSuiteResults) {
    let summary = &results.summary;
    write_stdout_line(format_args!(
        "suite {}: {}/{} task(s) recorded, {} scored trial(s), {} infrastructure error(s)",
        results.suite,
        summary.tasks,
        summary.planned_tasks.max(summary.tasks),
        summary.scored_trials,
        summary.infra_errors
    ));
    let pass_at_k = (summary.eligible_tasks_at_k > 0).then_some(summary.pass_at_k);
    write_stdout_line(format_args!(
        "pass@1 {}  pass@{k} {}  pass^{k} {}  well-formed {:.1}%  cost ${:.6}{}",
        format_rate((summary.scored_trials > 0).then_some(summary.pass_at_1)),
        format_rate(pass_at_k),
        format_rate(summary.pass_pow_k),
        summary.well_formed_percent,
        summary.total_cost,
        if summary.cost_unknown {
            " (cost_unknown)"
        } else {
            ""
        },
        k = summary.k
    ));
    if let Some(interval) = &summary.pass_at_1_ci {
        write_stdout_line(format_args!(
            "pass@1 Wilson 95% CI [{:.1}%, {:.1}%]",
            interval.lower * 100.0,
            interval.upper * 100.0
        ));
    }
}

fn format_rate(value: Option<f64>) -> String {
    value.map_or_else(|| "n/a".to_string(), |rate| format!("{:.1}%", 100.0 * rate))
}
