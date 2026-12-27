//! Session snapshots for slash commands, plus the persisted auto-compaction toggle.

mod adapter;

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

pub fn execute_named(
    session: &AgentSession,
    name: &str,
    args: &str,
) -> Option<Result<String, String>> {
    if name == "status" && matches!(args, "--runtime" | "--runtime --json") {
        return Some(Ok(runtime_status(session, args.ends_with("--json"))));
    }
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

/// The active model, excluding the placeholder used before first setup.
pub fn selected_model(session: &AgentSession) -> Option<Model> {
    // AgentState uses this placeholder when initialized without a model.
    session.model().filter(|model| {
        !(model.provider == "unknown" && model.id == "unknown" && model.api == "unknown")
    })
}

/// Match the runtime view without exposing provider options or treating the
/// unconfigured AgentState placeholder as a usable model.
pub fn selected_model_id(session: &AgentSession) -> Option<String> {
    selected_model(session).map(|model| model.id)
}

// Resolve only Kiana's automatic attribution names. User headers, endpoint
// values, credentials and the raw environment must stay out of diagnostics.
fn telemetry_snapshot(session: &AgentSession, model: Option<&Model>) -> serde_json::Value {
    use kiana_ai::utils::identity::{ClientIdentityTarget, get_attribution_headers};
    use kiana_config::defaults::{InstallReportBlock, install_report_endpoint};

    let settings = session.settings_manager();
    let (signals, capture, capture_max_chars, bridge) = session.telemetry_status();
    let override_value = std::env::var("KIANA_TELEMETRY").ok();
    let identity = kiana_config::client_identity::get_client_identity_with_env(
        &settings,
        override_value.as_deref(),
    );
    let attribution = matches!(identity.attribution, Some(Some(_)));
    let headers: Vec<_> = model
        .map(|model| {
            let target = ClientIdentityTarget::new(&model.provider, &model.base_url);
            get_attribution_headers(&target, Some(&identity))
                .into_keys()
                .collect()
        })
        .unwrap_or_default();
    let report = match install_report_endpoint(&settings) {
        Ok(_) => "allowed",
        Err(InstallReportBlock::Offline) => "offline",
        Err(InstallReportBlock::Disabled) => "disabled",
        Err(InstallReportBlock::NoEndpoint) => "no_endpoint",
    };
    json!({
        "exportSignals": signals, "contentCapture": capture,
        "contentCaptureMaxChars": capture_max_chars, "logBridge": bridge,
        "installPreference": settings.get_enable_install_telemetry(),
        "analyticsPreference": settings.get_enable_analytics(),
        "installReportPolicy": report,
        "attributionEnabled": attribution,
        "attributionSource": if override_value.is_some() { "environment" } else { "settings" },
        "attributionHeaders": headers,
    })
}

/// Separate from /status --json to preserve its contract. This redacted
/// snapshot never calls a provider or enables an exporter.
pub fn runtime_snapshot(session: &AgentSession) -> serde_json::Value {
    let model = selected_model(session);
    let runtime = session.model_runtime();
    let source = model.as_ref().map(|m| {
        if runtime.get_model(&m.provider, &m.id).is_some() {
            runtime.model_catalog_source(&m.provider, &m.id).as_str()
        } else {
            "unlisted"
        }
    });
    let adapter = model.as_ref().and_then(adapter::capabilities);
    let policy = session.settings_manager().get_work_engagement_settings();
    json!({
        "model": model.as_ref().map(|m| json!({
            "provider": m.provider, "id": m.id, "api": m.api,
            "catalogSource": source, "adapter":adapter, "contextWindow": m.context_window,
            "maxTokens": m.max_tokens, "reasoning": m.reasoning,
            "profile": runtime.model_profile(m),
        })),
        "telemetry": telemetry_snapshot(session, model.as_ref()),
        "workEngagement": {"policy": policy.policy.as_str(), "projectPmBudget": policy.project_pm_budget},
    })
}

fn names_or_none(value: &serde_json::Value) -> String {
    let names = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str())
        .collect::<Vec<_>>();
    if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    }
}

fn runtime_status(session: &AgentSession, json_output: bool) -> String {
    let data = runtime_snapshot(session);
    if json_output {
        return stringify(&data);
    }
    let model = &data["model"];
    let mut text = if model.is_null() {
        "Model: unselected".to_owned()
    } else {
        let describe = |key: &str| {
            if model[key].is_null() {
                "unknown".to_owned()
            } else {
                stringify(&model[key])
            }
        };
        format!(
            "Model: {}/{}\nAPI: {} · catalog: {}\nContext: {} · max output: {} · reasoning: {}",
            sanitize_status_text(model["provider"].as_str().unwrap_or_default()),
            sanitize_status_text(model["id"].as_str().unwrap_or_default()),
            sanitize_status_text(model["api"].as_str().unwrap_or_default()),
            model["catalogSource"].as_str().unwrap_or("unlisted"),
            describe("contextWindow"),
            describe("maxTokens"),
            describe("reasoning"),
        )
    };
    if let Some(profile) = model.get("profile") {
        let origins = &profile["origins"];
        let _ = write!(
            text,
            "\nLimits · context {} · output {} · effort {} ({})",
            origins["contextWindow"].as_str().unwrap_or("unknown"),
            origins["maxTokens"].as_str().unwrap_or("unknown"),
            names_or_none(&profile["thinkingLevels"]),
            origins["thinkingLevels"].as_str().unwrap_or("unknown")
        );
        if let Some(cached) = profile["gateway"]["cached"].as_bool() {
            text.push_str(if cached {
                "\nAccount catalog · cache"
            } else {
                "\nAccount catalog · remote"
            });
        }
        if let Some(observed) = profile.get("observed").filter(|v| !v.is_null()) {
            let _ = write!(
                text,
                "\nObserved · {} successes · peak input {} · peak output {} · reasoning seen {} · tool calls seen {}",
                observed["successes"],
                observed["maxObservedInput"],
                observed["maxObservedOutput"],
                observed["reasoningSeen"],
                observed["toolCallsSeen"]
            );
        }
    }
    if !model["adapter"].is_null() {
        adapter::describe(&mut text, &model["adapter"]);
    }
    let telemetry = &data["telemetry"];
    let export = names_or_none(&telemetry["exportSignals"]);
    let routing = &data["workEngagement"];
    let _ = write!(
        text,
        "\nOTLP signals: {export} · content capture: {} (max {} chars) · log bridge: {}\nPreferences: install telemetry {} · analytics {}\nInstall report policy: {} · attribution: {} ({})\nAutomatic attribution headers: {}\nWork routing: {} · Project PM budget: {}",
        telemetry["contentCapture"],
        telemetry["contentCaptureMaxChars"],
        telemetry["logBridge"],
        telemetry["installPreference"],
        telemetry["analyticsPreference"],
        telemetry["installReportPolicy"]
            .as_str()
            .unwrap_or("unknown"),
        telemetry["attributionEnabled"],
        telemetry["attributionSource"].as_str().unwrap_or("unknown"),
        names_or_none(&telemetry["attributionHeaders"]),
        routing["policy"].as_str().unwrap_or("unknown"),
        routing["projectPmBudget"]
    );
    text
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
            "backgroundUsage": session.background_usage_json(),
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
        session.background_usage_line(),
    ];
    if let Some(path) = session_file.as_deref() {
        lines.push(format!("Session file: {}", display(Some(path))));
    }
    let metrics = session.runtime_metrics();
    match (metrics.first_ms, metrics.latest_ms, metrics.max_ms) {
        (Some(first), Some(latest), Some(max)) => lines.push(format!(
            "Kiana time: first {first:.1} ms, latest {latest:.1} ms, max {max:.1} ms"
        )),
        _ => lines.push("Kiana time: n/a".to_owned()),
    }
    lines.push(metrics.idle_cpu_percent.map_or_else(
        || "Idle CPU: n/a".to_owned(),
        |percent| format!("Idle CPU: {percent:.1}%"),
    ));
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
    let cache_hit_rate = tokens
        .cache_hit_rate()
        .map_or_else(|| "n/a".to_owned(), |rate| format!("{rate:.0}%"));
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

    let hit = if cache_hit_rate == "n/a" {
        "暂无数据"
    } else {
        &cache_hit_rate
    };
    format!(
        "会话用量   ·   缓存命中 {hit}\n未缓存输入 {}   ·   输出 {}\n缓存读取 {}   ·   缓存写入 {}\n合计 {} token   ·   上下文占用 {}",
        format_js_number(tokens.input),
        format_js_number(tokens.output),
        format_js_number(tokens.cache_read),
        format_js_number(tokens.cache_write),
        format_js_number(tokens.total),
        context_percent.map_or_else(|| "未知".to_string(), |p| format!("{p:.1}%")),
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
