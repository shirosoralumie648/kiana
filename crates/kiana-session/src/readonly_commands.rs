//! Session snapshots for slash commands, plus the persisted auto-compaction toggle.

use std::fmt::Write;
use std::path::Path;

use kiana_ai::types::Model;
use kiana_core::config::VERSION;
use kiana_ext_api::types::ContextUsage;
use kiana_json::js_num::format_js_number;
use kiana_json::js_object::stringify;
use kiana_session_core::usage_totals::get_usage_cost_breakdown;
use serde_json::json;

use crate::AgentSession;
use crate::panel_commands::sanitize_status_text;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Text,
    Json,
}

/// Executes a session snapshot command. Returns None for commands owned by another dispatcher.
pub fn execute(session: &AgentSession, text: &str) -> Option<Result<String, String>> {
    let text = text.trim().strip_prefix('/')?;
    let (name, args) = text
        .split_once(char::is_whitespace)
        .map_or((text, ""), |(name, args)| (name, args.trim()));
    execute_named(session, name, args)
}

/// Returns true if `name` is handled by this module (excluding `/context`, which is in `PANEL_COMMANDS`).
pub fn is_readonly_session_command(name: &str) -> bool {
    matches!(name, "status" | "cost" | "usage" | "autocompact")
}

pub fn execute_named(
    session: &AgentSession,
    name: &str,
    args: &str,
) -> Option<Result<String, String>> {
    let format = match name {
        "autocompact" => return Some(execute_autocompact(session, args)),
        "status" | "cost" | "usage" | "context" => match args {
            "" => OutputFormat::Text,
            "--json" => OutputFormat::Json,
            _ => return Some(Err(format!("Usage: /{name} [--json]"))),
        },
        _ => return None,
    };
    Some(Ok(match name {
        "status" => format_status(session, format),
        "cost" => format_cost(session, format),
        "usage" => format_usage(session, format),
        "context" => {
            let stats = session.get_session_stats();
            // The session accessor omits usage when the model has a zero-sized window.
            let usage = stats.context_usage.or_else(|| {
                let context_window = selected_model(session)?.context_window?;
                Some(ContextUsage {
                    context_window,
                    ..ContextUsage::default()
                })
            });
            format_context(
                usage.as_ref(),
                stats.total_messages,
                stats.tool_results,
                format,
            )
        }
        _ => unreachable!(),
    }))
}

fn selected_model(session: &AgentSession) -> Option<Model> {
    // AgentState uses this placeholder when initialized without a model.
    session.model().filter(|model| {
        !(model.provider == "unknown" && model.id == "unknown" && model.api == "unknown")
    })
}

/// Formats the active configuration and session paths without reading their contents.
pub fn format_status(session: &AgentSession, format: OutputFormat) -> String {
    let model = selected_model(session);
    let model_id = model.as_ref().map(|model| model.id.as_str());
    let provider = model.as_ref().map(|model| model.provider.as_str());
    let manager = session.session_manager();
    let cwd = manager.get_cwd();
    let session_id = session.session_id();
    let permission_mode = session.permission_mode().map(|mode| mode.as_str());
    let settings = session.settings_manager();
    let watch_source = settings.watch_source();
    let global = watch_source
        .as_ref()
        .map(|source| source.paths.user_settings.clone())
        .unwrap_or_else(|| settings.agent_dir().join("settings.json"));
    let project = kiana_config::settings::permissions::project_settings_path(
        watch_source
            .as_ref()
            .map_or(Path::new(cwd), |source| &source.cwd),
    );
    let global = global.to_string_lossy();
    let project = project.to_string_lossy();
    let session_file = session.session_file();
    if format == OutputFormat::Json {
        let mut config_files = json!({"global": global, "project": project});
        if let Some(path) = session_file {
            config_files["sessionFile"] = json!(path);
        }
        return stringify(&json!({
            "version": VERSION,
            "model": model_id,
            "provider": provider,
            "sessionId": session_id,
            "cwd": cwd,
            "permissionMode": permission_mode,
            "configFiles": config_files,
        }));
    }

    let display = |value: Option<&str>| sanitize_status_text(value.unwrap_or("unknown"));
    let mut lines = vec![
        format!("Version: {VERSION}"),
        format!("Model: {}", display(model_id)),
        format!("Provider: {}", display(provider)),
        format!("Session ID: {}", display(Some(&session_id))),
        format!("Working directory: {}", display(Some(cwd))),
        format!("Permission mode: {}", display(permission_mode)),
        format!("Global settings: {}", display(Some(&global))),
        format!("Project settings: {}", display(Some(&project))),
    ];
    if let Some(path) = session_file.as_deref() {
        lines.push(format!("Session file: {}", display(Some(path))));
    }
    lines.join("\n")
}

/// Formats the cost buckets, including any raw usage retained from older sessions.
pub fn format_cost(session: &AgentSession, format: OutputFormat) -> String {
    let entries = session.session_manager().get_entries();
    let breakdown = get_usage_cost_breakdown(&entries);
    let total = breakdown
        .iter()
        .fold(0.0, |total, entry| total + entry.cost);
    if format == OutputFormat::Json {
        let breakdown: Vec<_> = breakdown
            .into_iter()
            .map(|entry| json!({"key": entry.key, "cost": entry.cost, "tokens": entry.tokens}))
            .collect();
        return stringify(&json!({"totalCostUsd": total, "breakdown": breakdown}));
    }

    let dollars = |cost: f64| {
        if cost.is_finite() {
            format!("${cost:.2}")
        } else {
            "unknown".to_string()
        }
    };
    let mut text = format!("Total cost: {}", dollars(total));
    for entry in breakdown {
        let tokens = display_number(entry.tokens.is_finite().then_some(entry.tokens));
        let _ = write!(
            text,
            "\n  {}: {} ({tokens} tokens)",
            sanitize_status_text(&entry.key),
            dollars(entry.cost),
        );
    }
    text
}

/// Formats accumulated token buckets and the share of prompt tokens read from cache.
pub fn format_usage(session: &AgentSession, format: OutputFormat) -> String {
    let stats = session.get_session_stats();
    let tokens = stats.tokens;
    let prompt_tokens = tokens.input + tokens.cache_read + tokens.cache_write;
    let cache_hit_rate = if prompt_tokens > 0.0 {
        format!("{:.0}%", tokens.cache_read / prompt_tokens * 100.0)
    } else {
        "n/a".to_string()
    };
    let context_percent = context_percent(stats.context_usage.as_ref());
    if format == OutputFormat::Json {
        return stringify(&json!({
            "input": tokens.input,
            "output": tokens.output,
            "cacheRead": tokens.cache_read,
            "cacheWrite": tokens.cache_write,
            "total": tokens.total,
            "cacheHitRate": cache_hit_rate,
            "contextPercent": context_percent,
        }));
    }

    format!(
        "Input: {}\nOutput: {}\nCache read: {}\nCache write: {}\nTotal: {}\nCache hit rate: {cache_hit_rate}\nContext: {}",
        format_js_number(tokens.input),
        format_js_number(tokens.output),
        format_js_number(tokens.cache_read),
        format_js_number(tokens.cache_write),
        format_js_number(tokens.total),
        display_percent(context_percent),
    )
}

/// Formats an existing context estimate and session message counts.
pub fn format_context(
    usage: Option<&ContextUsage>,
    message_count: u64,
    tool_result_count: u64,
    format: OutputFormat,
) -> String {
    let window = usage.map(|usage| usage.context_window);
    let tokens = usage.and_then(|usage| usage.tokens);
    let percent = context_percent(usage);
    let remaining = window
        .zip(tokens)
        .map(|(window, tokens)| window.saturating_sub(tokens));
    if format == OutputFormat::Json {
        return stringify(&json!({
            "tokens": tokens,
            "contextWindow": window,
            "percent": percent,
            "remaining": remaining,
            "messageCount": message_count,
            "toolResultCount": tool_result_count,
        }));
    }

    let count = |value: Option<u64>| value.map_or_else(|| "unknown".to_string(), |n| n.to_string());
    format!(
        "Context tokens: {}\nContext window: {}\nContext usage: {}\nRemaining: {}\nMessages: {message_count}\nTool results: {tool_result_count}",
        count(tokens),
        count(window),
        display_percent(percent),
        count(remaining),
    )
}

fn context_percent(usage: Option<&ContextUsage>) -> Option<f64> {
    let usage = usage?;
    usage.tokens?;
    if usage.context_window == 0 {
        return None;
    }
    usage.percent.filter(|percent| percent.is_finite())
}

fn display_number(value: Option<f64>) -> String {
    value.map_or_else(|| "unknown".to_string(), format_js_number)
}

fn display_percent(value: Option<f64>) -> String {
    value.map_or_else(|| "unknown".to_string(), |percent| format!("{percent:.1}%"))
}

/// Persists before publishing the new effective setting. All failures surface to the caller.
pub fn execute_autocompact(session: &AgentSession, args: &str) -> Result<String, String> {
    let enabled = match args {
        "" => None,
        "on" => Some(true),
        "off" => Some(false),
        _ => return Err("Usage: /autocompact [on|off]".to_string()),
    };
    if let Some(enabled) = enabled {
        let settings = session.settings_manager();
        settings
            .check_user_settings_loaded()
            .map_err(|error| error.to_string())?;
        settings
            .set_compaction_enabled(enabled)
            .map_err(|error| error.to_string())?;
    }
    let state = if session.auto_compaction_enabled() {
        "on"
    } else {
        "off"
    };
    Ok(format!("auto-compact: {state}"))
}
