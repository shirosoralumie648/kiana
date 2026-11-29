use std::path::Path;

use kiana_ai::model_catalog::{js_date_parse, js_to_fixed};
use kiana_session_core::stats::{StatsError, StatsFilter, StatsReport, report_to_json};
use kiana_session_core::stats_cache::StatsCache;

use super::InteractiveMode;

#[derive(Debug)]
struct StatsCommandError {
    code: &'static str,
    message: String,
    exit_code: u8,
}

impl StatsCommandError {
    fn usage(message: impl Into<String>) -> Self {
        Self {
            code: "invalid_arguments",
            message: message.into(),
            exit_code: 2,
        }
    }
}

impl From<StatsError> for StatsCommandError {
    fn from(error: StatsError) -> Self {
        Self {
            code: error.code(),
            message: error.to_string(),
            exit_code: if matches!(error, StatsError::InvalidRange) {
                2
            } else {
                1
            },
        }
    }
}

impl InteractiveMode {
    pub(super) fn handle_stats_command(&mut self, args: &str) {
        let agent_dir = self.settings_manager().agent_dir();
        let args = args.to_owned();
        let weak = self.downgrade();
        tokio::task::spawn_local(async move {
            let (output, exit_code, json) = stats_command(&agent_dir, &args);
            if let Some(inner) = weak.upgrade() {
                let mut mode = InteractiveMode { inner };
                if exit_code == 0 || json {
                    mode.show_panel_text(&output);
                } else {
                    mode.show_warning(&output);
                }
            }
        });
    }
}

fn stats_command(agent_dir: &Path, input: &str) -> (String, u8, bool) {
    let args = split_args(input);
    let json = args.as_ref().is_ok_and(|args| args.contains(&"--json"));
    match args.and_then(|args| run_stats(agent_dir, &args, json)) {
        Ok(output) => (output, 0, json),
        Err(error) => {
            let output = if json {
                kiana_json::js_object::stringify(&serde_json::json!({
                    "error": {"code": error.code, "message": error.message}
                }))
            } else {
                format!("{}: {}", error.code, error.message)
            };
            (output, error.exit_code, json)
        }
    }
}

fn run_stats(agent_dir: &Path, args: &[&str], json: bool) -> Result<String, StatsCommandError> {
    let filter = parse_filter(args)?;
    let report = StatsCache::new(agent_dir.join("stats-cache.json"))
        .scan(agent_dir.join("sessions"), &filter)?;
    Ok(if json {
        report_to_json(&report, false)
    } else {
        format_report(&report)
    })
}

fn split_args(mut input: &str) -> Result<Vec<&str>, StatsCommandError> {
    let mut args = Vec::new();
    loop {
        input = input.trim_start();
        let Some(first) = input.chars().next() else {
            return Ok(args);
        };
        if matches!(first, '\'' | '"') {
            let (value, rest) = input[1..]
                .split_once(first)
                .filter(|(_, rest)| rest.is_empty() || rest.starts_with(char::is_whitespace))
                .ok_or_else(|| StatsCommandError::usage("Invalid quoted /stats argument"))?;
            args.push(value);
            input = rest;
        } else {
            let (value, rest) = input.split_once(char::is_whitespace).unwrap_or((input, ""));
            args.push(value);
            input = rest;
        }
    }
}

fn parse_filter(args: &[&str]) -> Result<StatsFilter, StatsCommandError> {
    let mut filter = StatsFilter::default();
    let mut args = args.iter().copied();
    while let Some(flag) = args.next() {
        match flag {
            "--json" => continue,
            "--no-cache" => {
                filter.no_cache = true;
                continue;
            }
            "--days" | "--since" | "--until" | "--model" | "--project" => {}
            _ => {
                return Err(StatsCommandError::usage(format!(
                    "Unknown /stats option {flag}"
                )));
            }
        }
        let value = args
            .next()
            .filter(|value| !value.starts_with("--"))
            .ok_or_else(|| StatsCommandError::usage(format!("Missing value for {flag}")))?;
        match flag {
            "--days" => {
                filter.days = Some(value.parse().map_err(|_| {
                    StatsCommandError::usage("--days requires a non-negative integer")
                })?);
            }
            "--since" | "--until" => {
                let milliseconds = js_date_parse(value).ok_or_else(|| {
                    StatsCommandError::usage(format!("Invalid date for {flag}: {value}"))
                })? as i64;
                if flag == "--since" {
                    filter.since_ms = Some(milliseconds);
                } else {
                    filter.until_ms = Some(milliseconds);
                }
            }
            "--model" => filter.model = Some(value.to_owned()),
            "--project" => filter.project = Some(value.to_owned()),
            _ => unreachable!("value-taking option checked above"),
        }
    }
    Ok(filter)
}

fn format_report(report: &StatsReport) -> String {
    let mut lines = vec![
        format!("Sessions: {}", report.sessions),
        format!("Messages: {}", report.messages),
        format!("Tokens: {}", report.total_tokens),
        format!("Cost: ${}", js_to_fixed(report.total_cost_usd, 3)),
        format!(
            "Streak: {} day(s) current, {} longest",
            report.streak.current_days, report.streak.longest_days
        ),
        format!("Skipped corrupt files: {}", report.corrupt_files),
    ];
    if let Some(session) = &report.longest_session {
        lines.push(format!(
            "Longest session: {} ({} ms, {} messages)",
            session.session_id, session.duration_ms, session.messages
        ));
    }
    lines.push("Models".to_owned());
    lines.extend(report.models.iter().map(|entry| {
        format!(
            "  {}  {} tokens  ${}",
            entry.model,
            entry.tokens,
            js_to_fixed(entry.cost_usd, 3)
        )
    }));
    lines.push("Daily activity".to_owned());
    lines.extend(
        report
            .daily_activity
            .iter()
            .map(|day| format!("  {}  {} message(s)", day.date, day.messages)),
    );
    lines.extend(
        report
            .cache_warnings
            .iter()
            .map(|warning| format!("Cache: {warning}")),
    );
    lines.join("\n")
}

#[doc(hidden)]
pub fn test_stats_command(agent_dir: &Path, args: &str) -> (String, u8) {
    let (output, exit_code, _) = stats_command(agent_dir, args);
    (output, exit_code)
}
