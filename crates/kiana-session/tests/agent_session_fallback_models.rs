use crate::session_support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_agent_core::types::AgentMessage;
use kiana_ai::models::provider::{
    CreateProviderOptions, ProviderApiImpl, ProviderStreams, create_provider,
};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxCore, FauxModelDefinition, FauxResponseStep,
    FauxToolCallOptions, RegisterFauxProviderOptions, faux_assistant_message, faux_provider_with,
    faux_text, faux_thinking, faux_tool_call_with,
};
use kiana_ai::types::{AnyModel, AssistantContentBlock, Message, StopReason};
use kiana_policy::PermissionMode;
use kiana_session::agent_session::fallback_models::strip_signature_blocks;
use kiana_session::agent_session::{AgentSession, AgentSessionEvent, PromptOptions};
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::{SessionEntry, SessionManager};
use serde_json::{Value, json};
use session_support::{SdkFixture, lock, run, sdk_fixture, settings, subscribe_events};

const OVERLOAD: &str = "API error (529): capacity";
const PRIMARY: &str = "fallback-test/primary";
const BACKUP: &str = "fallback-test/backup";
const LAST: &str = "fallback-test/last";

#[derive(Clone)]
struct Request {
    model: String,
    messages: Vec<Message>,
    at: tokio::time::Instant,
}

struct Fixture {
    sdk: SdkFixture,
    session: AgentSession,
    faux: FauxCore,
    calls: Arc<Mutex<Vec<Request>>>,
    events: Arc<Mutex<Vec<AgentSessionEvent>>>,
}

impl Fixture {
    async fn new(references: &[&str]) -> Self {
        Self::new_with(references, json!({}), |_| {}).await
    }

    async fn new_with(
        references: &[&str],
        extra: Value,
        customize: impl FnOnce(&mut Vec<FauxModelDefinition>),
    ) -> Self {
        Self::new_with_tools(references, extra, customize, &["read"]).await
    }

    async fn new_with_tools(
        references: &[&str],
        extra: Value,
        customize: impl FnOnce(&mut Vec<FauxModelDefinition>),
        tools: &[&str],
    ) -> Self {
        let mut config = json!({
            "retry": {"enabled": true, "maxRetries": 2, "baseDelayMs": 1},
            "compaction": {"enabled": false},
            "fallbackModels": references,
        });
        if let Some(extra) = extra.as_object() {
            for (key, value) in extra {
                config[key] = value.clone();
            }
        }
        let sdk = sdk_fixture(Some(settings(config))).await;
        let mut definitions: Vec<FauxModelDefinition> = [
            ("primary", "Primary Example"),
            ("backup", "Backup Example"),
            ("last", "Last Example"),
        ]
        .into_iter()
        .map(|(id, name)| FauxModelDefinition {
            id: id.to_owned(),
            name: Some(name.to_owned()),
            ..Default::default()
        })
        .collect();
        customize(&mut definitions);
        let faux = faux_provider_with(RegisterFauxProviderOptions {
            provider: Some("fallback-test".to_owned()),
            models: Some(definitions),
            ..Default::default()
        });
        let core = faux.core().clone();
        sdk.model_runtime
            .register_native_provider(faux.provider)
            .unwrap();
        let manager = SessionManager::create(&sdk.cwd, Some(&sdk.agent_dir), None).unwrap();
        let mut options = session_options(&sdk, manager);
        options.model = core.get_model(Some("primary")).cloned();
        options.tools = Some(tools.iter().map(|tool| (*tool).to_owned()).collect());
        let session = create_agent_session(options).await.unwrap().session;
        let calls = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&calls);
        let scripted = core.clone();
        session
            .agent()
            .set_stream_function(Arc::new(move |model, context, options| {
                lock(&captured).push(Request {
                    model: model.id.clone(),
                    messages: context.as_context().messages.clone(),
                    at: tokio::time::Instant::now(),
                });
                let stream = scripted.stream_simple(&model, &context, options.unwrap_or_default());
                Box::pin(async move { Ok(stream) })
            }));
        let events = subscribe_events(&session);
        Self {
            sdk,
            session,
            faux: core,
            calls,
            events,
        }
    }

    async fn prompt(&self) {
        self.session
            .prompt("Go".to_owned(), PromptOptions::default())
            .await
            .unwrap();
    }

    fn models(&self) -> Vec<String> {
        lock(&self.calls)
            .iter()
            .map(|call| call.model.clone())
            .collect()
    }

    fn switches(&self) -> Vec<Value> {
        lock(&self.events)
            .iter()
            .filter(|event| matches!(event, AgentSessionEvent::FallbackModelSwitched { .. }))
            .map(|event| serde_json::to_value(event).unwrap())
            .collect()
    }

    fn candidate_warnings(&self) -> Vec<String> {
        lock(&self.events)
            .iter()
            .filter_map(|event| match event {
                AgentSessionEvent::HookNotification {
                    level,
                    hook_event,
                    message,
                } if level == "warning"
                    && hook_event == "fallback_models"
                    && !message.ends_with("这次由备用模型回答") =>
                {
                    Some(message.clone())
                }
                _ => None,
            })
            .collect()
    }

    fn append(&self, message: AgentMessage) {
        self.session
            .with_session_manager_mut(|manager| manager.append_message(message))
            .unwrap();
        self.session.refresh_context();
    }

    fn last_assistant_reason(&self) -> StopReason {
        self.session
            .agent()
            .messages()
            .iter()
            .rev()
            .find_map(|message| match message {
                AgentMessage::Standard(Message::Assistant(message)) => Some(message.stop_reason),
                _ => None,
            })
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.session.dispose();
    }
}

fn session_options(sdk: &SdkFixture, manager: SessionManager) -> CreateAgentSessionOptions {
    CreateAgentSessionOptions {
        cwd: Some(sdk.cwd.clone()),
        agent_dir: Some(sdk.agent_dir.clone()),
        session_manager: Some(manager),
        model_runtime: Some(sdk.model_runtime.clone()),
        settings_manager: Some(sdk.settings_manager.clone()),
        no_tools: Some(NoTools::All),
        memory_enabled_override: Some(false),
        ..Default::default()
    }
}

fn error(content: &str, error: &str) -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message(
        content,
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::Error),
            error_message: Some(error.to_owned()),
            ..Default::default()
        },
    ))
}

fn overloaded() -> Vec<FauxResponseStep> {
    vec![error("partial from primary", OVERLOAD); 3]
}

fn done() -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message("done", Default::default()))
}

#[tokio::test(start_paused = true)]
async fn switches_after_three_consecutive_overloaded_responses() {
    run(async {
        let f = Fixture::new(&[BACKUP]).await;
        let switch_time = Arc::new(Mutex::new(None));
        let time = Arc::clone(&switch_time);
        let _unsubscribe = f.session.subscribe(Arc::new(move |event| {
            if matches!(event, AgentSessionEvent::FallbackModelSwitched { .. }) {
                *lock(&time) = Some(tokio::time::Instant::now());
            }
        }));
        let mut steps = overloaded();
        steps.push(done());
        f.faux.set_responses(steps);
        f.prompt().await;

        assert_eq!(f.models(), ["primary", "primary", "primary", "backup"]);
        assert_eq!(f.last_assistant_reason(), StopReason::Stop);
        assert!(lock(&f.calls)[3].at - lock(&switch_time).unwrap() <= Duration::from_millis(1));
        let events = lock(&f.events);
        let transitions = events
            .iter()
            .filter_map(|event| match event {
                AgentSessionEvent::AutoRetryStart { attempt, .. } => Some(*attempt),
                AgentSessionEvent::FallbackModelSwitched { .. } => Some(0),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(transitions, [1, 2, 0]);
        drop(events);
        assert_eq!(
            f.switches(),
            [json!({
                "type": "fallback_model_switched", "from": PRIMARY, "to": BACKUP,
                "reason": "overloaded", "attempts": 3,
                "warning": "主模型当前过载，这次由备用模型回答",
            })]
        );
    })
    .await;
}

#[tokio::test]
async fn service_and_network_errors_switch_after_retries_but_rate_limit_does_not() {
    run(async {
        let f = Fixture::new(&[BACKUP]).await;
        for (text, reason) in [
            ("API error (503): unavailable", "service_error"),
            ("request timed out after 529 ms", "network_error"),
            ("connection reset by peer", "network_error"),
        ] {
            let first_call = f.models().len();
            let switches_before = f.switches().len();
            let mut steps = vec![error("", text); 3];
            steps.push(done());
            f.faux.set_responses(steps);
            f.prompt().await;
            let models = f.models();
            let calls = &models[first_call..];
            assert_eq!(calls, ["primary", "primary", "primary", "backup"], "{text}");
            let switches = f.switches();
            assert_eq!(switches.len(), switches_before + 1, "{text}");
            assert_eq!(switches.last().unwrap()["reason"], reason, "{text}");
            assert_eq!(f.last_assistant_reason(), StopReason::Stop);
        }
        let first_call = f.models().len();
        let switches_before = f.switches().len();
        f.faux
            .set_responses(vec![error("", "HTTP 429: rate limited"); 3]);
        f.prompt().await;
        let models = f.models();
        let calls = &models[first_call..];
        assert_eq!(calls, ["primary", "primary", "primary"]);
        assert_eq!(f.switches().len(), switches_before);
        assert_eq!(f.last_assistant_reason(), StopReason::Error);
    })
    .await;
}

#[tokio::test]
async fn overload_counter_resets_on_success() {
    run(async {
        let f = Fixture::new(&[BACKUP]).await;
        f.faux
            .set_responses(vec![error("", OVERLOAD), error("", OVERLOAD), done()]);
        f.prompt().await;
        assert_eq!(f.models(), ["primary", "primary", "primary"]);
        assert!(f.switches().is_empty());

        let mut next = overloaded();
        next.push(done());
        f.faux.set_responses(next);
        f.prompt().await;
        assert_eq!(
            &f.models()[3..],
            ["primary", "primary", "primary", "backup"]
        );
    })
    .await;
}

#[tokio::test]
async fn overload_detected_from_body_type_without_status() {
    run(async {
        let f = Fixture::new(&[BACKUP]).await;
        let mut steps = vec![error("", r#"{"type":"overloaded_error"}"#); 3];
        steps.push(done());
        f.faux.set_responses(steps);
        f.prompt().await;
        assert_eq!(f.models(), ["primary", "primary", "primary", "backup"]);
        assert_eq!(f.switches().len(), 1);
    })
    .await;
}

#[tokio::test]
async fn strips_thinking_blocks_before_fallback() {
    run(async {
        let f = Fixture::new(&[BACKUP]).await;
        f.faux
            .set_responses(vec![FauxResponseStep::Message(faux_assistant_message(
                vec![
                    AssistantContentBlock::Thinking(faux_thinking("prior private reasoning")),
                    AssistantContentBlock::Thinking(kiana_ai::types::ThinkingContent {
                        redacted: Some(true),
                        thinking_signature: Some("prior encrypted reasoning".to_owned()),
                        ..Default::default()
                    }),
                    AssistantContentBlock::Text(faux_text("prior visible answer")),
                ],
                Default::default(),
            ))]);
        f.prompt().await;

        let raw = json!({"role":"assistant", "content":[
            {"type":"thinking", "thinking":"raw thinking"},
            {"type":"redacted_thinking", "data":"raw redacted"},
            {"type":"connector_text", "text":"connector private data"},
            {"type":"text", "text":"visible raw block"}
        ]});
        let mut copy = [serde_json::from_value::<AgentMessage>(raw.clone()).unwrap()];
        assert_eq!(strip_signature_blocks(&mut copy), 3);
        assert_eq!(
            serde_json::to_value(&copy[0]).unwrap()["content"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        f.append(serde_json::from_value(raw).unwrap());

        let mut steps = overloaded();
        steps.push(done());
        f.faux.set_responses(steps);
        f.prompt().await;
        let calls = lock(&f.calls);
        let sent = kiana_json::stringify_native(&json!(calls.last().unwrap().messages));
        assert!(sent.contains("prior visible answer"));
        for block in [
            "prior private reasoning",
            "prior encrypted reasoning",
            "connector private data",
        ] {
            assert!(!sent.contains(block), "{block}");
        }
        let path = f.session.session_file().unwrap();
        let stored = std::fs::read_to_string(path).unwrap();
        assert!(stored.contains("prior private reasoning"));
        assert!(stored.contains("prior encrypted reasoning"));
        assert!(stored.contains("connector private data"));
        assert!(lock(&f.events).iter().any(|event| matches!(
            event, AgentSessionEvent::HookNotification { message, .. }
                if message == "已移除 5 个模型专属块以切换备用模型。"
        )));
    })
    .await;
}

#[tokio::test]
async fn drops_partial_turn_state_on_fallback() {
    run(async {
        let f = Fixture::new(&[BACKUP]).await;
        std::fs::write(
            std::path::Path::new(&f.sdk.cwd).join("input.txt"),
            "fixture content",
        )
        .unwrap();
        let call = faux_tool_call_with(
            "read",
            [("path".to_owned(), json!("input.txt"))]
                .into_iter()
                .collect(),
            FauxToolCallOptions {
                id: Some("partial-tool-call".to_owned()),
            },
        );
        let mut steps = vec![FauxResponseStep::Message(faux_assistant_message(
            call,
            FauxAssistantMessageOptions {
                stop_reason: Some(StopReason::ToolUse),
                ..Default::default()
            },
        ))];
        steps.extend(overloaded());
        steps.push(done());
        f.faux.set_responses(steps);
        f.prompt().await;
        assert_eq!(
            f.models(),
            ["primary", "primary", "primary", "primary", "backup"]
        );
        let calls = lock(&f.calls);
        assert!(calls[1].messages.iter().any(|message| matches!(
            message, Message::ToolResult(result)
                if result.tool_call_id == "partial-tool-call" && !result.is_error
        )));
        let fallback_messages = &calls.last().unwrap().messages;
        let fallback = kiana_json::stringify_native(&json!(fallback_messages));
        assert!(fallback.contains("partial-tool-call"));
        assert!(!fallback.contains("partial from primary"));
        assert_eq!(
            fallback_messages
                .iter()
                .filter(|message| matches!(
                    message,
                    Message::ToolResult(result)
                        if result.tool_call_id == "partial-tool-call" && !result.is_error
                ))
                .count(),
            1
        );
        let path = f.session.session_file().unwrap();
        let stored = std::fs::read_to_string(path).unwrap();
        assert!(stored.contains("partial-tool-call"));
        assert!(!stored.contains("partial from primary"));
    })
    .await;
}

#[tokio::test]
async fn network_fallback_preserves_completed_command_and_allows_later_repeat() {
    run(async {
        let f = Fixture::new_with_tools(&[BACKUP], json!({}), |_| {}, &["bash"]).await;
        f.session
            .set_permission_mode(PermissionMode::BypassPermissions);
        let command = || {
            FauxResponseStep::Message(faux_assistant_message(
                faux_tool_call_with(
                    "bash",
                    [("command".to_owned(), json!("printf x >> effects.txt"))]
                        .into_iter()
                        .collect(),
                    FauxToolCallOptions {
                        id: Some("append-once".to_owned()),
                    },
                ),
                FauxAssistantMessageOptions {
                    stop_reason: Some(StopReason::ToolUse),
                    ..Default::default()
                },
            ))
        };
        let mut steps = vec![command()];
        steps.extend(vec![
            error(
                "partial from primary",
                "connection reset by peer"
            );
            3
        ]);
        steps.push(done());
        f.faux.set_responses(steps);
        f.prompt().await;
        let effect = std::path::Path::new(&f.sdk.cwd).join("effects.txt");
        assert_eq!(std::fs::read_to_string(&effect).unwrap(), "x");
        assert_eq!(
            f.models(),
            ["primary", "primary", "primary", "primary", "backup"]
        );
        let calls = lock(&f.calls);
        let fallback = &calls.last().unwrap().messages;
        assert_eq!(fallback.iter().filter(|message| matches!(message,
            Message::ToolResult(result) if result.tool_call_id == "append-once" && !result.is_error
        )).count(), 1);
        assert!(!kiana_json::stringify_native(&json!(fallback)).contains("partial from primary"));
        drop(calls);
        let stored = std::fs::read_to_string(f.session.session_file().unwrap()).unwrap();
        assert!(!stored.contains("partial from primary"));
        assert_eq!(f.switches()[0]["reason"], "network_error");
        assert_eq!(f.switches()[0]["to"], BACKUP);
        assert_eq!(
            f.switches()[0]["warning"],
            "主模型连不上，这次由备用模型回答"
        );

        f.faux.set_responses(vec![command(), done()]);
        f.session
            .prompt(
                "Please run the same command again".to_owned(),
                PromptOptions::default(),
            )
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(effect).unwrap(), "xx");
    })
    .await;
}

#[tokio::test]
async fn no_fallback_repeats_existing_529_error() {
    run(async {
        let f = Fixture::new(&[]).await;
        for refs in [None, Some(vec!["nope/unknown".to_owned()])] {
            let warning_count = usize::from(refs.is_some());
            f.session.set_fallback_models_override(refs);
            let first_call = f.models().len();
            f.faux.set_responses(overloaded());
            f.prompt().await;
            assert_eq!(f.models()[first_call..], ["primary", "primary", "primary"]);
            assert!(f.switches().is_empty());
            assert_eq!(f.last_assistant_reason(), StopReason::Error);
            let messages = f.session.agent().messages();
            let Some(AgentMessage::Standard(Message::Assistant(message))) = messages.last() else {
                panic!("expected final error");
            };
            assert_eq!(message.error_message.as_deref(), Some(OVERLOAD));
            assert_eq!(f.candidate_warnings().len(), warning_count);
        }
    })
    .await;
}

#[tokio::test]
async fn fallback_without_credentials_is_skipped_with_warning() {
    run(async {
        let f = Fixture::new(&["no-auth/candidate", BACKUP]).await;
        let mut model = f.faux.get_model(Some("backup")).unwrap().clone();
        model.provider = "no-auth".to_owned();
        model.id = "candidate".to_owned();
        let provider = create_provider(CreateProviderOptions {
            id: "no-auth".to_owned(),
            models: vec![AnyModel::Chat(model)],
            api: Some(ProviderApiImpl::Single(Arc::new(f.faux.clone()))),
            ..Default::default()
        })
        .unwrap();
        f.sdk
            .model_runtime
            .register_native_provider(provider)
            .unwrap();

        let mut steps = overloaded();
        steps.push(done());
        f.faux.set_responses(steps);
        f.prompt().await;
        assert_eq!(f.models(), ["primary", "primary", "primary", "backup"]);
        assert_eq!(
            f.candidate_warnings(),
            ["跳过备用模型 no-auth/candidate：no-auth 没有可用凭据"]
        );
    })
    .await;
}

#[tokio::test]
async fn fallback_chain_is_ordered_and_deduplicated() {
    run(async {
        let f = Fixture::new(&[LAST]).await;
        f.session.set_fallback_models_override(Some(
            [PRIMARY, "missing/model", BACKUP, "backup", LAST]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        ));
        let mut steps = overloaded();
        steps.extend(overloaded());
        steps.push(done());
        f.faux.set_responses(steps);
        f.prompt().await;
        assert_eq!(
            f.models(),
            [
                "primary", "primary", "primary", "backup", "backup", "backup", "last"
            ]
        );
        let switches = f.switches();
        assert_eq!(switches.len(), 2);
        assert_eq!(switches[0]["to"], BACKUP);
        assert_eq!(switches[1]["from"], BACKUP);
        assert_eq!(switches[1]["to"], LAST);
        assert_eq!(f.candidate_warnings(), ["未知的备用模型：missing/model"]);
    })
    .await;
}

#[tokio::test]
async fn fallback_does_not_persist_model_change() {
    run(async {
        let f = Fixture::new(&[BACKUP]).await;
        let mut steps = overloaded();
        steps.extend([done(), done()]);
        f.faux.set_responses(steps);
        f.prompt().await;
        assert_eq!(f.session.model().unwrap().id, "primary");
        f.prompt().await;
        assert_eq!(f.models().last().unwrap(), "primary");

        let path = f.session.session_file().unwrap();
        f.session.dispose();
        let reopened = SessionManager::open(&path, None, None).unwrap();
        let models = reopened
            .get_entries()
            .into_iter()
            .filter_map(|entry| match entry {
                SessionEntry::ModelChange(change) => Some(change.model_id),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(models, ["primary"]);
        let reopened = create_agent_session(session_options(&f.sdk, reopened))
            .await
            .unwrap()
            .session;
        assert_eq!(reopened.model().unwrap().id, "primary");
        reopened.dispose();
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn cancel_during_fallback_aborts_cleanly() {
    run(async {
        let f = Fixture::new(&[BACKUP, LAST]).await;
        let session = f.session.clone();
        let unsubscribe = f.session.subscribe(Arc::new(move |event| {
            if matches!(event, AgentSessionEvent::FallbackModelSwitched { .. }) {
                session.request_abort();
            }
        }));
        let mut steps = overloaded();
        steps.push(done());
        f.faux.set_responses(steps);
        tokio::time::timeout(Duration::from_millis(100), f.prompt())
            .await
            .unwrap();
        assert_eq!(f.models(), ["primary", "primary", "primary"]);
        assert_eq!(f.switches().len(), 1);
        assert!(
            lock(&f.events)
                .iter()
                .any(|event| matches!(event, AgentSessionEvent::AgentSettled { aborted: true }))
        );
        unsubscribe();
        f.prompt().await;
        assert_eq!(f.models().last().unwrap(), "primary");
        assert_eq!(f.last_assistant_reason(), StopReason::Stop);
    })
    .await;
}

#[tokio::test]
async fn balance_quota_and_offline_switch_immediately_without_retry() {
    run(async {
        let f = Fixture::new(&[BACKUP]).await;
        for (text, reason, warning) in [
            (
                "HTTP 402: payment required",
                "insufficient_balance",
                "主模型余额不足，这次由备用模型回答",
            ),
            (
                "HTTP 429: insufficient_quota",
                "quota_exhausted",
                "主模型额度已用完，这次由备用模型回答",
            ),
            (
                "HTTP 404: model not found",
                "model_offline",
                "主模型已下线，这次由备用模型回答",
            ),
        ] {
            let first_call = f.models().len();
            let switches_before = f.switches().len();
            let retries_before = lock(&f.events)
                .iter()
                .filter(|event| matches!(event, AgentSessionEvent::AutoRetryStart { .. }))
                .count();
            let mut failure = error("partial from primary", text);
            if reason == "quota_exhausted"
                && let FauxResponseStep::Message(message) = &mut failure
            {
                message.diagnostics = Some(vec![kiana_ai::types::AssistantMessageDiagnostic {
                    kind: "provider_rate_limit_retry".into(),
                    details: Some(
                        [
                            ("retryAtMs".into(), json!(9_007_199_254_740_991u64)),
                            ("blocked".into(), json!(true)),
                        ]
                        .into_iter()
                        .collect(),
                    ),
                    ..Default::default()
                }]);
            }
            f.faux.set_responses(vec![failure, done()]);
            f.prompt().await;
            let models = f.models();
            assert_eq!(&models[first_call..], ["primary", "backup"], "{text}");
            let switches = f.switches();
            assert_eq!(switches.len(), switches_before + 1, "{text}");
            assert_eq!(switches.last().unwrap()["reason"], reason, "{text}");
            assert_eq!(switches.last().unwrap()["warning"], warning, "{text}");
            assert_eq!(
                lock(&f.events)
                    .iter()
                    .filter(|event| matches!(event, AgentSessionEvent::AutoRetryStart { .. }))
                    .count(),
                retries_before,
                "{text}"
            );
            assert_eq!(f.last_assistant_reason(), StopReason::Stop, "{text}");
            let stored = std::fs::read_to_string(f.session.session_file().unwrap()).unwrap();
            assert!(!stored.contains("partial from primary"), "{text}");
            assert!(stored.contains("done"), "{text}");
        }
    })
    .await;
}

#[tokio::test]
async fn fallback_disabled_skips_that_reason_only() {
    run(async {
        let f = Fixture::new_with(
            &[BACKUP],
            json!({"fallbackDisabled": ["insufficient_balance"]}),
            |_| {},
        )
        .await;
        f.faux
            .set_responses(vec![error("", "HTTP 402: payment required")]);
        f.prompt().await;
        assert_eq!(f.models(), ["primary"]);
        assert!(f.switches().is_empty());
        assert_eq!(f.last_assistant_reason(), StopReason::Error);

        let mut steps = vec![error("", "HTTP 503: unavailable"); 3];
        steps.push(done());
        f.faux.set_responses(steps);
        f.prompt().await;
        assert_eq!(
            &f.models()[1..],
            ["primary", "primary", "primary", "backup"]
        );
        assert_eq!(f.switches().len(), 1);
        assert_eq!(f.switches()[0]["reason"], "service_error");
    })
    .await;
}

#[tokio::test]
async fn fallback_skips_candidate_without_image_input() {
    run(async {
        let f = Fixture::new_with(&[BACKUP, LAST], json!({}), |models| {
            models[1].input = Some(vec![kiana_ai::types::ModelInputModality::Text]);
        })
        .await;
        let image = serde_json::from_value::<AgentMessage>(json!({
            "role": "user",
            "content": [{"type": "image", "data": "AAAA", "mimeType": "image/png"}],
            "timestamp": 0
        }))
        .unwrap();
        f.append(image);
        let mut steps = overloaded();
        steps.push(done());
        f.faux.set_responses(steps);
        f.prompt().await;
        assert_eq!(f.models(), ["primary", "primary", "primary", "last"]);
        assert_eq!(f.switches().len(), 1);
        assert_eq!(f.switches()[0]["to"], LAST);
        assert_eq!(
            f.candidate_warnings(),
            ["跳过备用模型 fallback-test/backup：不支持图片输入"]
        );
    })
    .await;
}

#[tokio::test]
async fn fallback_skips_candidate_with_small_context_window() {
    run(async {
        let f = Fixture::new_with(&[BACKUP, LAST], json!({}), |models| {
            models[1].context_window = Some(1);
        })
        .await;
        f.append(AgentMessage::Standard(Message::User(
            kiana_ai::types::UserMessage {
                role: Default::default(),
                content: kiana_ai::types::UserContent::Text("long enough context".into()),
                timestamp: 0,
            },
        )));
        let mut steps = overloaded();
        steps.push(done());
        f.faux.set_responses(steps);
        f.prompt().await;
        assert_eq!(f.models(), ["primary", "primary", "primary", "last"]);
        assert_eq!(f.switches().len(), 1);
        assert_eq!(f.switches()[0]["to"], LAST);
        assert_eq!(
            f.candidate_warnings(),
            ["跳过备用模型 fallback-test/backup：上下文窗口不够"]
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn fallback_switches_display_model_during_run() {
    run(async {
        let f = Fixture::new(&[BACKUP]).await;
        let displayed = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&displayed);
        let session = f.session.clone();
        let unsubscribe = f.session.subscribe(Arc::new(move |event| {
            if matches!(event, AgentSessionEvent::FallbackModelSwitched { .. }) {
                lock(&captured).push(session.display_model().map(|model| model.id));
            }
        }));
        let mut steps = overloaded();
        steps.push(done());
        f.faux.set_responses(steps);
        f.prompt().await;
        unsubscribe();
        assert_eq!(&*lock(&displayed), &[Some("backup".to_owned())]);
        assert_eq!(f.session.model().unwrap().id, "primary");
    })
    .await;
}
