use crate::common;

use std::fs;
use std::sync::Arc;

use common::*;
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::{SettingsManager, versioning::CURRENT_SETTINGS_VERSION};
use kiana_ext_api::types::ContextUsage;
use kiana_session::AgentSession;
use kiana_session::panel_commands::execute_headless;
use kiana_session::readonly_commands::{
    OutputFormat, execute, format_context, format_recent_cache_miss,
};
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::cache_stats::{CACHE_TTL_MS, CacheMissReason, RecentCacheMiss};
use kiana_session_core::session_manager::SessionManager;
use kiana_session_core::usage_totals::get_usage_cost_breakdown;
use serde_json::{Value, json};

fn command(session: &AgentSession, text: &str) -> String {
    execute(session, text).unwrap().unwrap()
}

fn json_output(session: &AgentSession, text: &str) -> Value {
    parse(&command(session, text))
}

fn parse(value: &str) -> Value {
    serde_json::from_str(value).unwrap()
}

fn keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect()
}

fn add_usage(session: &AgentSession, model: &str, input: u64, output: u64, cost: f64) {
    session
        .with_session_manager_mut(|manager| {
            manager.append_usage(
                "test",
                "fixture",
                model,
                kiana_ai::types::Usage {
                    input,
                    output,
                    cache_read: input,
                    cache_write: input * 2,
                    cache_read_evidence: Some(kiana_ai::types::CacheReadEvidence {
                        reported_read: input,
                        reported_prompt: input * 4,
                        reported_requests: 1,
                        ..Default::default()
                    }),
                    total_tokens: input * 4 + output,
                    cost: kiana_ai::types::UsageCost {
                        total: cost,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                None,
            )
        })
        .unwrap();
}

#[tokio::test]
async fn status_keys_exact() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_str().unwrap();
        let agent_dir = temp.path().join("agent");
        let settings = SettingsManager::create(cwd, agent_dir.to_str().unwrap());
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        let before = session.session_manager().get_entries();
        let text = command(session, "/status --json");
        assert_eq!(text, command(session, " /status\t--json "));
        assert_eq!(
            execute_headless(session, "/status --json").await,
            Some(Ok(text.clone()))
        );
        let value = parse(&text);
        assert_eq!(
            keys(&value),
            [
                "version",
                "model",
                "provider",
                "sessionId",
                "cwd",
                "permissionMode",
                "configFiles",
                "backgroundUsage"
            ]
        );
        assert_eq!(value["version"], kiana_core::config::VERSION);
        assert_eq!(value["sessionId"], session.session_id());
        assert_eq!(value["cwd"], harness.temp_dir.path().to_str().unwrap());
        let model = session.model().unwrap();
        let runtime = json_output(session, "/status --runtime --json");
        assert_eq!(runtime["model"]["id"], model.id);
        assert_eq!(runtime["model"]["api"], model.api);
        assert!(runtime["model"]["catalogSource"].is_string());
        assert!(runtime["telemetry"]["exportSignals"].is_array());
        assert!(runtime["telemetry"]["contentCapture"].is_boolean());
        assert!(runtime["telemetry"]["contentCaptureMaxChars"].is_u64());
        assert!(runtime["workEngagement"]["projectPmBudget"].is_number());
        assert!(!runtime.to_string().contains("baseUrl"));
        assert!(!runtime.to_string().contains(&session.session_id()));
        let runtime_text = command(session, "/status --runtime");
        assert!(runtime_text.contains("OTLP signals"));
        assert!(runtime_text.contains("content capture:"));
        assert!(runtime_text.contains("max 4096 chars"));
        assert_eq!(value["model"], model.id);
        assert_eq!(value["provider"], model.provider);
        assert_eq!(
            value["configFiles"],
            json!({
                "global": agent_dir.join("settings.json"),
                "project": harness.temp_dir.path().join(".kiana/settings.json"),
            })
        );
        assert!(!agent_dir.join("settings.json").exists());
        assert_eq!(session.session_manager().get_entries(), before);
        assert_eq!(harness.faux.state().call_count(), 0);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn status_without_a_selected_model() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_str().unwrap();
        let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            refresh_on_create: Some(false),
            ..CreateModelRuntimeOptions::with_credentials(Arc::new(AuthStorage::in_memory(
                Default::default(),
            )))
        })
        .await
        .unwrap();
        let session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.to_string()),
            agent_dir: Some(cwd.to_string()),
            model_runtime: Some(model_runtime),
            session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
            settings_manager: Some(SettingsManager::in_memory(Default::default())),
            no_tools: Some(NoTools::All),
            ..Default::default()
        })
        .await
        .unwrap()
        .session;
        let value = json_output(&session, "/status --json");
        assert!(value["model"].is_null());
        assert!(json_output(&session, "/status --runtime --json")["model"].is_null());
        assert!(value["provider"].is_null());
        assert_eq!(keys(&value["configFiles"]), ["global", "project"]);
        let context = command(&session, "/context");
        assert!(context.contains("Context tokens: unknown"));
        assert_eq!(
            execute_headless(&session, "/context").await,
            Some(Ok(context))
        );
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn cost_matches_usage_totals() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let session = &harness.session;
        add_usage(session, "model-a", 10, 7, 1.0);
        add_usage(session, "model-b", 4, 5, 0.25);

        let entries = session.session_manager().get_entries();
        let expected = get_usage_cost_breakdown(&entries);
        let raw = command(session, "/cost --json");
        assert!(raw.contains("\"cost\":1,"), "{raw}");
        let value = parse(&raw);
        let total: f64 = expected.iter().map(|entry| entry.cost).sum();
        assert!((value["totalCostUsd"].as_f64().unwrap() - total).abs() < 1e-9);
        assert_eq!(value["breakdown"].as_array().unwrap().len(), expected.len());
        for (actual, expected) in value["breakdown"].as_array().unwrap().iter().zip(expected) {
            assert_eq!(keys(actual), ["key", "cost", "tokens"]);
            assert_eq!(actual["key"], expected.key);
            assert_eq!(actual["cost"].as_f64(), Some(expected.cost));
            assert_eq!(actual["tokens"].as_f64(), Some(expected.tokens));
        }

        add_usage(session, "model-c", 12, 4, f64::NAN);
        let value = json_output(session, "/cost --json");
        assert!(value["totalCostUsd"].is_null());
        assert_eq!(value["breakdown"][2]["key"], "fixture/model-c");
        assert!(value["breakdown"][2]["cost"].is_null());
        assert!(command(session, "/cost").contains("Total cost: unknown"));
        assert_eq!(harness.faux.state().call_count(), 0);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn cost_empty_session() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        assert_eq!(
            command(&harness.session, "/cost --json"),
            r#"{"totalCostUsd":0,"breakdown":[]}"#,
        );
        assert_eq!(command(&harness.session, "/cost"), "Total cost: $0.00");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn usage_buckets_match_session_stats() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let session = &harness.session;
        add_usage(session, "model-a", 10, 7, 1.0);
        add_usage(session, "model-b", 4, 5, 0.25);
        let stats = session.get_session_stats();
        let value = json_output(session, "/usage --json");
        assert_eq!(
            keys(&value),
            [
                "input",
                "output",
                "cacheRead",
                "cacheWrite",
                "total",
                "cacheHitRate",
                "cacheReadEvidence",
                "contextPercent"
            ]
        );
        for (key, expected) in [
            ("input", stats.tokens.input),
            ("output", stats.tokens.output),
            ("cacheRead", stats.tokens.cache_read),
            ("cacheWrite", stats.tokens.cache_write),
            ("total", stats.tokens.total),
        ] {
            assert_eq!(value[key].as_f64(), Some(expected));
        }
        assert_eq!(value["cacheHitRate"], "25%");
        assert_eq!(
            value["contextPercent"].as_f64(),
            stats.context_usage.and_then(|usage| usage.percent)
        );
        assert_eq!(harness.faux.state().call_count(), 0);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn usage_zero_hit_rate() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let session = &harness.session;
        assert_eq!(json_output(session, "/usage --json")["cacheHitRate"], "n/a");
        add_usage(session, "model-a", 0, 10, 0.0);
        assert_eq!(json_output(session, "/usage --json")["cacheHitRate"], "n/a");

        let mut model = session.model().unwrap();
        model.context_window = Some(0);
        harness.agent.set_model(model);
        assert!(json_output(session, "/usage --json")["contextPercent"].is_null());
        let usage = command(session, "/usage");
        assert!(usage.contains("上下文占用 未知"));
        assert!(usage.contains("已报告请求的输入总量为 0"));
        let context = execute_headless(session, "/context --json")
            .await
            .unwrap()
            .unwrap();
        let context = parse(&context);
        assert_eq!(context["contextWindow"], 0);
        assert!(context["percent"].is_null());
        harness.cleanup();
    })
    .await;
}

#[test]
fn context_usage_variants() {
    let format = |usage, output| format_context(usage, 3, 1, output);
    let known = ContextUsage {
        tokens: Some(150),
        context_window: 100,
        percent: Some(150.0),
    };
    let value = parse(&format(Some(&known), OutputFormat::Json));
    assert_eq!(
        keys(&value),
        [
            "tokens",
            "contextWindow",
            "percent",
            "remaining",
            "messageCount",
            "toolResultCount"
        ]
    );
    assert_eq!(
        value,
        json!({
            "tokens": 150, "contextWindow": 100, "percent": 150, "remaining": 0,
            "messageCount": 3, "toolResultCount": 1
        })
    );

    let unknown_tokens = ContextUsage {
        tokens: None,
        ..known.clone()
    };
    let value = parse(&format(Some(&unknown_tokens), OutputFormat::Json));
    assert_eq!(value["contextWindow"], 100);
    for key in ["tokens", "percent", "remaining"] {
        assert!(value[key].is_null());
    }
    let text = format(Some(&unknown_tokens), OutputFormat::Text);
    assert!(text.contains("Context tokens: unknown"));
    assert!(!text.contains("0%"));

    let zero_window = ContextUsage {
        context_window: 0,
        ..known
    };
    let value = parse(&format(Some(&zero_window), OutputFormat::Json));
    assert_eq!(value["contextWindow"], 0);
    assert_eq!(value["remaining"], 0);
    assert!(value["percent"].is_null());
    assert!(parse(&format(None, OutputFormat::Json))["percent"].is_null());
}

#[tokio::test]
async fn autocompact_state() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_str().unwrap();
        let path = temp.path().join("settings.json");
        let initial = json!({
            "settingsVersion": CURRENT_SETTINGS_VERSION,
            "compaction": {"reserveTokens": 1200},
            "theme": "dark"
        });
        fs::write(&path, kiana_json::js_object::stringify(&initial)).unwrap();
        let settings = SettingsManager::create(cwd, cwd);
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;
        let session = &harness.session;

        let before = fs::read(&path).unwrap();
        assert_eq!(command(session, "/autocompact"), "auto-compact: on");
        assert!(
            execute(session, "/autocompact bogus")
                .unwrap()
                .unwrap_err()
                .contains("[on|off]")
        );
        assert_eq!(fs::read(&path).unwrap(), before);

        assert_eq!(command(session, "/autocompact off"), "auto-compact: off");
        assert!(!session.auto_compaction_enabled());
        let off = fs::read_to_string(&path).unwrap();
        let mut expected = initial;
        expected["compaction"]["enabled"] = json!(false);
        assert_eq!(parse(&off), expected);

        let writable = fs::metadata(&path).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&path, read_only).unwrap();
        assert!(execute(session, "/autocompact on").unwrap().is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), off);
        assert!(!session.auto_compaction_enabled());
        fs::set_permissions(&path, writable).unwrap();

        assert_eq!(command(session, "/autocompact on"), "auto-compact: on");
        assert!(session.auto_compaction_enabled());

        // Persistent writes must fail closed after an external change or a corrupt load.
        fs::write(&path, b"{\"compaction\":").unwrap();
        let error = execute(session, "/autocompact off").unwrap().unwrap_err();
        assert!(error.contains("settings_conflict"), "{error}");
        assert!(session.auto_compaction_enabled());
        let cwd = harness.temp_dir.path().to_str().unwrap();
        let settings = SettingsManager::create(cwd, cwd);
        let corrupt = create_harness(HarnessOptions {
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;
        assert!(
            execute(&corrupt.session, "/autocompact off")
                .unwrap()
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"{\"compaction\":");
        assert!(corrupt.session.auto_compaction_enabled());
        assert_eq!(harness.faux.state().call_count(), 0);
        corrupt.cleanup();
        harness.cleanup();
    })
    .await;
}

#[test]
fn recent_cache_miss_summary_names_the_cause_and_the_cost() {
    let miss = RecentCacheMiss {
        cause: CacheMissReason::UpstreamTtlExpired,
        missed_tokens: 100_000.0,
        missed_cost: 0.345,
        idle_ms: 400_000.0,
        timestamp_ms: 0.0,
        ttl_ms: CACHE_TTL_MS,
        ttl_from_snapshot: true,
    };
    let text = format_recent_cache_miss(&miss);
    assert!(text.contains("最近一次缓存未命中"), "{text}");
    assert!(text.contains("空闲太久过期"), "{text}");
    assert!(text.contains("已空闲 7 分钟"), "{text}");
    assert!(text.contains("阈值 5 分钟"), "{text}");
    assert!(text.contains("100000 token"), "{text}");
    assert!(text.contains("$0.35"), "{text}");
    assert!(text.contains("时间未知"), "{text}");
    assert!(!text.contains("按当前设置估算"), "{text}");
    let estimated = RecentCacheMiss {
        ttl_from_snapshot: false,
        ..miss
    };
    let text = format_recent_cache_miss(&estimated);
    assert!(text.contains("阈值 5 分钟，按当前设置估算"), "{text}");
    let suffix = RecentCacheMiss {
        cause: CacheMissReason::NormalSuffixGrowth,
        ..miss
    };
    let text = format_recent_cache_miss(&suffix);
    assert!(text.contains("新增内容未缓存"), "{text}");
}
