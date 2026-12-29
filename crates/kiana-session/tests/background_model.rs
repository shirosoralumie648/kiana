//! 后台小模型（#468）的会话级流程：关闭短路、首次使用提示、recap 去重、
//! 台账跨会话汇总与 auto 选同厂商小模型。

use crate::common;

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{HarnessOptions, create_harness, faux_text_response, run};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{FauxModelDefinition, FauxResponseStep, faux_assistant_message};
use kiana_ai::types::{Message, ModelCost, UserContent, UserMessage, UserRole};
use kiana_config::settings::SettingsManager;
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use serde_json::{Value, json};

fn write_agent_settings(agent_dir: &Path, value: Value) {
    fs::write(agent_dir.join("settings.json"), value.to_string()).unwrap();
}

fn settings_manager(cwd: &str, agent_dir: &Path) -> SettingsManager {
    SettingsManager::create(cwd, agent_dir.to_str().unwrap())
}

fn ledger_files(agent_dir: &Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = fs::read_dir(agent_dir.join("background-usage")) else {
        return Vec::new();
    };
    let mut files: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .collect();
    files.sort();
    files
}

fn read_ledger(agent_dir: &Path) -> Value {
    let files = ledger_files(agent_dir);
    assert_eq!(files.len(), 1, "expected one ledger file: {files:?}");
    serde_json::from_str(&fs::read_to_string(&files[0]).unwrap()).unwrap()
}

async fn wait_until(mut condition: impl FnMut() -> bool, what: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

/// 有界等待：background=off 时不能再冒出第二个 faux 调用。
async fn assert_background_off_stays_quiet(harness: &common::Harness) {
    let quiet = tokio::time::timeout(Duration::from_millis(200), async {
        while harness.faux.state().call_count() == 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        quiet.is_err(),
        "background off must not issue another request"
    );
    assert_eq!(harness.faux.state().call_count(), 1);
}

fn old_user_message(text: &str, timestamp_ms: i64) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text.to_string()),
        timestamp: timestamp_ms,
    }))
}

fn has_hook_notification(harness: &common::Harness, hook_event: &str) -> bool {
    harness
        .events_of_type("hook_notification")
        .iter()
        .any(|event| {
            matches!(
                event,
                AgentSessionEvent::HookNotification { hook_event: event_name, .. }
                    if event_name == hook_event
            )
        })
}

#[tokio::test]
async fn background_model_off_short_circuits_background_work() {
    run(async {
        let workspace = tempfile::tempdir().unwrap();
        let agent_dir = tempfile::tempdir().unwrap();
        write_agent_settings(
            agent_dir.path(),
            json!({"permissions": {"mode": "bypass"}, "background": {"model": "off"}}),
        );
        let cwd = workspace.path().to_str().unwrap().to_string();
        // 主模型是已知厂商家族（claude-sonnet-5），存在合格的候选 claude-haiku-5-5：
        // 若 off 短路失效，auto 标题会同步记下一次 title attempt（写台账）并发出请求。
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            models: Some(background_test_models()),
            settings_manager: Some(settings_manager(&cwd, agent_dir.path())),
            ..Default::default()
        })
        .await;

        harness.set_responses(vec![
            faux_text_response("hello"),
            faux_text_response("should not be requested"),
        ]);
        harness
            .session
            .prompt("first question".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        assert!(ledger_files(agent_dir.path()).is_empty());
        assert_eq!(harness.faux.state().call_count(), 1);
        assert!(harness.session.session_name().is_none());
        assert!(harness.session.take_pending_background_notice().is_none());
        assert_eq!(harness.session.background_usage_summary().requests, 0);

        harness.session.maybe_emit_recap();
        assert_background_off_stays_quiet(&harness).await;
        assert!(ledger_files(agent_dir.path()).is_empty());

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn first_background_use_emits_and_persists_notice_until_acknowledged() {
    run(async {
        let workspace = tempfile::tempdir().unwrap();
        let agent_dir = tempfile::tempdir().unwrap();
        write_agent_settings(
            agent_dir.path(),
            json!({"permissions": {"mode": "bypass"}, "background": {"model": "faux-1"}}),
        );
        let cwd = workspace.path().to_str().unwrap().to_string();
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            settings_manager: Some(settings_manager(&cwd, agent_dir.path())),
            ..Default::default()
        })
        .await;

        harness.set_responses(vec![
            faux_text_response("hello"),
            faux_text_response("Fix the parser bug"),
        ]);
        harness
            .session
            .prompt(
                "please fix the parser".to_string(),
                PromptOptions::default(),
            )
            .await
            .expect("prompt");
        wait_until(
            || harness.session.session_name().is_some(),
            "auto title session name",
        )
        .await;

        assert_eq!(
            harness.session.session_name().as_deref(),
            Some("Fix the parser bug")
        );
        assert_eq!(harness.faux.state().call_count(), 2);

        let notice = harness
            .session
            .take_pending_background_notice()
            .expect("first-use notice");
        assert!(notice.contains("faux/faux-1"), "notice: {notice}");
        assert!(
            has_hook_notification(&harness, "background_model"),
            "missing background_model hook notification"
        );

        let ledger = read_ledger(agent_dir.path());
        assert_eq!(ledger["noticePending"], json!(true));
        assert_eq!(ledger["noticeAcknowledged"], json!(false));
        assert_eq!(ledger["titleAttempted"], json!(true));

        harness.session.acknowledge_background_model_notice();
        assert!(harness.session.take_pending_background_notice().is_none());
        let ledger = read_ledger(agent_dir.path());
        assert_eq!(ledger["noticePending"], json!(false));
        assert_eq!(ledger["noticeAcknowledged"], json!(true));

        let summary = harness.session.background_usage_summary();
        assert!(summary.requests >= 1, "{summary:?}");
        assert!(summary.successes >= 1, "{summary:?}");
        assert!(summary.tasks.iter().any(|task| task.operation == "title"));
        assert_eq!(summary.models, vec!["faux/faux-1".to_string()]);

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn recap_runs_once_per_idle_period() {
    run(async {
        let workspace = tempfile::tempdir().unwrap();
        let agent_dir = tempfile::tempdir().unwrap();
        write_agent_settings(
            agent_dir.path(),
            json!({"permissions": {"mode": "bypass"}, "background": {"model": "faux-1"}}),
        );
        let cwd = workspace.path().to_str().unwrap().to_string();
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            settings_manager: Some(settings_manager(&cwd, agent_dir.path())),
            ..Default::default()
        })
        .await;

        let idle_since = chrono::Utc::now().timestamp_millis() - 31 * 60 * 1000;
        for text in ["one", "two", "three"] {
            harness.append_session_message(old_user_message(text, idle_since));
        }
        harness.set_responses(vec![faux_text_response("where we stopped")]);

        let messages_before = harness.session.messages();
        harness.session.maybe_emit_recap();
        wait_until(
            || has_hook_notification(&harness, "background_recap"),
            "background recap notification",
        )
        .await;

        assert_eq!(harness.faux.state().call_count(), 1);
        assert_eq!(
            harness.session.messages(),
            messages_before,
            "recap must not change session messages"
        );
        let ledger = read_ledger(agent_dir.path());
        assert_eq!(ledger["lastRecapActivityMs"], json!(idle_since));

        harness.session.maybe_emit_recap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(harness.faux.state().call_count(), 1);

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn ledger_totals_span_sessions_for_status() {
    run(async {
        let workspace = tempfile::tempdir().unwrap();
        let agent_dir = tempfile::tempdir().unwrap();
        write_agent_settings(
            agent_dir.path(),
            json!({"permissions": {"mode": "bypass"}, "background": {"model": "faux-1"}}),
        );
        let cwd = workspace.path().to_str().unwrap().to_string();
        let first = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            settings_manager: Some(settings_manager(&cwd, agent_dir.path())),
            ..Default::default()
        })
        .await;
        first.set_responses(vec![
            faux_text_response("hello"),
            faux_text_response("First session title"),
        ]);
        first
            .session
            .prompt("hello there".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        wait_until(
            || first.session.background_usage_summary().requests >= 1,
            "first session title usage",
        )
        .await;
        let a = first.session.background_usage_summary();
        assert_eq!(a.sessions, 1);
        assert!(a.requests >= 1);
        assert!(a.total_tokens > 0, "{a:?}");
        assert_eq!(a.all_requests, a.requests);
        assert_eq!(a.all_total_tokens, a.total_tokens);
        first.cleanup();

        let workspace2 = tempfile::tempdir().unwrap();
        let cwd2 = workspace2.path().to_str().unwrap().to_string();
        let second = create_harness(HarnessOptions {
            temp_dir: Some(workspace2),
            settings_manager: Some(settings_manager(&cwd2, agent_dir.path())),
            ..Default::default()
        })
        .await;
        let b = second.session.background_usage_summary();
        assert_eq!(b.requests, 0);
        assert_eq!(b.sessions, 1);
        assert_eq!(b.all_requests, a.requests);
        assert_eq!(b.all_total_tokens, a.total_tokens);
        assert_eq!(b.all_cost_usd, a.cost_usd);
        second.cleanup();
    })
    .await;
}

#[tokio::test]
async fn auto_setting_picks_same_vendor_small_model() {
    run(async {
        let workspace = tempfile::tempdir().unwrap();
        let agent_dir = tempfile::tempdir().unwrap();
        write_agent_settings(
            agent_dir.path(),
            json!({"permissions": {"mode": "bypass"}, "background": {"model": "auto"}}),
        );
        let cwd = workspace.path().to_str().unwrap().to_string();
        let models = vec![
            FauxModelDefinition {
                id: "claude-sonnet-5".to_string(),
                cost: Some(ModelCost {
                    input: 3.0,
                    output: 15.0,
                    ..Default::default()
                }),
                ..Default::default()
            },
            FauxModelDefinition {
                id: "gpt-6-luna".to_string(),
                cost: Some(ModelCost {
                    input: 1.0,
                    output: 2.0,
                    ..Default::default()
                }),
                ..Default::default()
            },
            FauxModelDefinition {
                id: "claude-haiku-5-5".to_string(),
                cost: Some(ModelCost {
                    input: 0.5,
                    output: 1.0,
                    ..Default::default()
                }),
                ..Default::default()
            },
        ];
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            models: Some(models),
            settings_manager: Some(settings_manager(&cwd, agent_dir.path())),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            faux_text_response("hello"),
            faux_text_response("Auto picks haiku"),
        ]);
        harness
            .session
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        wait_until(
            || harness.session.background_usage_summary().requests >= 1,
            "auto title usage",
        )
        .await;
        let summary = harness.session.background_usage_summary();
        assert_eq!(summary.models, vec!["faux/claude-haiku-5-5".to_string()]);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn auto_setting_never_picks_another_vendor_or_a_cheaper_non_allowlisted_model() {
    run(async {
        let workspace = tempfile::tempdir().unwrap();
        let agent_dir = tempfile::tempdir().unwrap();
        write_agent_settings(
            agent_dir.path(),
            json!({"permissions": {"mode": "bypass"}, "background": {"model": "auto"}}),
        );
        let cwd = workspace.path().to_str().unwrap().to_string();
        let models = vec![
            FauxModelDefinition {
                id: "gpt-5.5".to_string(),
                cost: Some(ModelCost {
                    input: 1.0,
                    output: 2.0,
                    ..Default::default()
                }),
                ..Default::default()
            },
            FauxModelDefinition {
                id: "claude-haiku-5-5".to_string(),
                cost: Some(ModelCost {
                    input: 0.1,
                    output: 0.5,
                    ..Default::default()
                }),
                ..Default::default()
            },
            FauxModelDefinition {
                id: "gpt-6-luna".to_string(),
                cost: Some(ModelCost {
                    input: 0.5,
                    output: 1.0,
                    ..Default::default()
                }),
                ..Default::default()
            },
            FauxModelDefinition {
                id: "gpt-5-nano".to_string(),
                cost: Some(ModelCost {
                    input: 0.1,
                    output: 0.3,
                    ..Default::default()
                }),
                ..Default::default()
            },
        ];
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            models: Some(models),
            settings_manager: Some(settings_manager(&cwd, agent_dir.path())),
            ..Default::default()
        })
        .await;
        harness.set_responses(vec![
            faux_text_response("hello"),
            faux_text_response("OpenAI picks luna"),
        ]);
        harness
            .session
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        wait_until(
            || harness.session.background_usage_summary().requests >= 1,
            "auto title usage",
        )
        .await;
        let summary = harness.session.background_usage_summary();
        assert_eq!(summary.models, vec!["faux/gpt-6-luna".to_string()]);
        harness.cleanup();
    })
    .await;
}

fn background_test_models() -> Vec<FauxModelDefinition> {
    vec![
        FauxModelDefinition {
            id: "claude-sonnet-5".to_string(),
            cost: Some(ModelCost {
                input: 3.0,
                output: 15.0,
                ..Default::default()
            }),
            ..Default::default()
        },
        FauxModelDefinition {
            id: "claude-haiku-5-5".to_string(),
            cost: Some(ModelCost {
                input: 0.5,
                output: 1.0,
                ..Default::default()
            }),
            ..Default::default()
        },
    ]
}

/// 只把 `timestamp` 字段归零：两次运行的时间戳必然不同，其余字段必须逐字节相同。
fn zero_timestamps(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if map.contains_key("timestamp") {
                map.insert("timestamp".to_string(), json!(0));
            }
            for child in map.values_mut() {
                zero_timestamps(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                zero_timestamps(item);
            }
        }
        _ => {}
    }
}

/// 主请求 payload 一致性的代理指标：`TranscriptContext` 的 kiana-json 序列化（时间戳归零后）。
/// 真实 HTTP 请求体在更外层拼出来，这里只比较上下文部分。
fn normalized_context_json(context: &kiana_ai::types::TranscriptContext) -> String {
    let mut value = serde_json::to_value(context).expect("context json");
    zero_timestamps(&mut value);
    kiana_json::stringify_native(&value)
}

/// 后台请求大小的代理指标：`TranscriptContext` 的 kiana-json 字节数。
/// 真正的 5120 字节上限由 `SizeLimitedHttpClient` 强制（见 `size_limited_client_*` 单测）。
fn context_wire_bytes(context: &kiana_ai::types::TranscriptContext) -> usize {
    let value = serde_json::to_value(context).expect("context json");
    kiana_json::stringify_native(&value).len()
}

#[tokio::test]
async fn prewarm_background_transport_makes_no_requests() {
    run(async {
        let workspace = tempfile::tempdir().unwrap();
        let agent_dir = tempfile::tempdir().unwrap();
        write_agent_settings(
            agent_dir.path(),
            json!({"permissions": {"mode": "bypass"}, "background": {"model": "faux-1"}}),
        );
        let cwd = workspace.path().to_str().unwrap().to_string();
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            settings_manager: Some(settings_manager(&cwd, agent_dir.path())),
            ..Default::default()
        })
        .await;

        harness.session.prewarm_background_transport();
        harness.session.prewarm_background_transport();
        tokio::time::sleep(Duration::from_millis(50)).await;

        assert_eq!(harness.faux.state().call_count(), 0);
        assert!(ledger_files(agent_dir.path()).is_empty());
        assert!(harness.session.session_name().is_none());
        assert!(harness.session.take_pending_background_notice().is_none());
        assert_eq!(harness.session.background_usage_summary().requests, 0);

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn background_request_stays_within_five_kilobytes_and_main_payload_is_byte_identical() {
    run(async {
        let workspace = tempfile::tempdir().unwrap();
        let cwd = workspace.path().to_str().unwrap().to_string();

        let off_agent_dir = tempfile::tempdir().unwrap();
        write_agent_settings(
            off_agent_dir.path(),
            json!({"permissions": {"mode": "bypass"}, "background": {"model": "off"}}),
        );
        let mut off = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            models: Some(background_test_models()),
            settings_manager: Some(settings_manager(&cwd, off_agent_dir.path())),
            ..Default::default()
        })
        .await;

        let off_payload: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let off_payload_for_response = Arc::clone(&off_payload);
        off.set_responses(vec![FauxResponseStep::message_factory(move |input| {
            let slot = Arc::clone(&off_payload_for_response);
            async move {
                *slot.lock().unwrap() = Some(normalized_context_json(&input.context));
                faux_assistant_message("hello", Default::default())
            }
        })]);
        off.session
            .prompt("hello there".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        assert_background_off_stays_quiet(&off).await;
        let off_payload = off_payload
            .lock()
            .unwrap()
            .clone()
            .expect("main request payload (off)");
        off.cleanup();

        let workspace = std::mem::replace(&mut off.temp_dir, tempfile::tempdir().unwrap());
        let on_agent_dir = tempfile::tempdir().unwrap();
        write_agent_settings(
            on_agent_dir.path(),
            json!({"permissions": {"mode": "bypass"}, "background": {"model": "auto"}}),
        );
        let on = create_harness(HarnessOptions {
            temp_dir: Some(workspace),
            models: Some(background_test_models()),
            settings_manager: Some(settings_manager(&cwd, on_agent_dir.path())),
            ..Default::default()
        })
        .await;

        let on_payload: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let background_model: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let background_bytes: Arc<Mutex<Option<usize>>> = Arc::new(Mutex::new(None));
        let on_payload_for_response = Arc::clone(&on_payload);
        let background_model_for_response = Arc::clone(&background_model);
        let background_bytes_for_response = Arc::clone(&background_bytes);
        on.set_responses(vec![
            FauxResponseStep::message_factory(move |input| {
                let slot = Arc::clone(&on_payload_for_response);
                async move {
                    *slot.lock().unwrap() = Some(normalized_context_json(&input.context));
                    faux_assistant_message("hello", Default::default())
                }
            }),
            FauxResponseStep::message_factory(move |input| {
                let model_slot = Arc::clone(&background_model_for_response);
                let bytes_slot = Arc::clone(&background_bytes_for_response);
                async move {
                    *model_slot.lock().unwrap() = Some(input.model.id.clone());
                    *bytes_slot.lock().unwrap() = Some(context_wire_bytes(&input.context));
                    faux_assistant_message("Hello there", Default::default())
                }
            }),
        ]);
        on.session
            .prompt("hello there".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        wait_until(
            || on.session.background_usage_summary().requests >= 1,
            "auto title usage",
        )
        .await;

        assert_eq!(on.faux.state().call_count(), 2);
        assert_eq!(
            background_model.lock().unwrap().as_deref(),
            Some("claude-haiku-5-5"),
            "background request must use the selected small model"
        );
        let bytes = background_bytes
            .lock()
            .unwrap()
            .expect("background context bytes");
        // 代理指标：测的是 TranscriptContext 的 kiana-json 字节数；真实 5120 上限由
        // SizeLimitedHttpClient 强制（见 size_limited_client_* 单测）。
        assert!(
            bytes <= 5 * 1024,
            "background request context is {bytes} bytes"
        );
        assert_eq!(
            on_payload.lock().unwrap().as_deref(),
            Some(off_payload.as_str()),
            "main request payload must be byte-identical with background off/on"
        );
        on.cleanup();
    })
    .await;
}
