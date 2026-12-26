use crate::common;
use crate::session_support;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::ScriptedUi;
use kiana_agent_core::AgentMessage;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, FauxToolCallOptions, faux_assistant_message,
    faux_tool_call_with,
};
use kiana_ai::types::{
    Message, StopReason, TextContent, TextKind, ToolResultMessage, ToolResultRole, UserContent,
    UserContentBlock, UserMessage, UserRole,
};
use kiana_policy::hooks::{HookAuditOutcome, HookEvent};
use kiana_policy::{PermissionRule, RuleDecision};
use kiana_session::agent_session::{
    AgentSession, AgentSessionEvent, ExtensionBindings, InterruptedState, PromptOptions,
};
use kiana_session::background::{BackgroundTaskSpec, TaskOutcome};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use session_support::{
    SdkFixture, build_loader, faux_provider_factory, lock, run, sdk_fixture, settings,
    subscribe_events,
};

async fn create_session(fixture: &SdkFixture) -> AgentSession {
    let loader = build_loader(
        &fixture.cwd,
        &fixture.agent_dir,
        &fixture.settings_manager,
        vec![faux_provider_factory(&fixture.faux)],
    )
    .await;
    create_agent_session(CreateAgentSessionOptions {
        model: fixture.model(Some("faux-1")),
        cwd: Some(fixture.cwd.clone()),
        agent_dir: Some(fixture.agent_dir.clone()),
        settings_manager: Some(fixture.settings_manager.clone()),
        model_runtime: Some(fixture.model_runtime.clone()),
        resource_loader: Some(loader),
        session_manager: Some(SessionManager::in_memory(&fixture.cwd, None, None).unwrap()),
        ..Default::default()
    })
    .await
    .expect("create session")
    .session
}

#[tokio::test]
async fn hook_started_carries_status_message() {
    run(async {
        let fixture = sdk_fixture(Some(settings(json!({
            "hooks": {"UserPromptSubmit": [{"hooks": [{
                "type": "command",
                "command": "touch lint-finished",
                "statusMessage": "running linters",
            }]}]}
        })))).await;
        let session = create_session(&fixture).await;
        let marker = Path::new(&fixture.cwd).join("lint-finished");
        let events = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&events);
        let _unsubscribe = session.subscribe(Arc::new(move |event| {
            if matches!(event, AgentSessionEvent::HookStarted { .. } | AgentSessionEvent::HookFinished { .. }) {
                let wire = kiana_json::stringify(&serde_json::to_value(event).expect("event JSON"));
                lock(&captured).push((wire, marker.exists()));
            }
        }));
        fixture.set_responses(vec![kiana_ai::providers::faux::faux_assistant_message("done", Default::default()).into()]);
        session.prompt("lint".to_owned(), PromptOptions::default()).await.expect("prompt");
        assert_eq!(*lock(&events), vec![
            (r#"{"type":"hook_started","hookEvent":"UserPromptSubmit","statusMessage":"running linters"}"#.to_owned(), false),
            (r#"{"type":"hook_finished","hookEvent":"UserPromptSubmit"}"#.to_owned(), true),
        ]);
        session.dispose();
    }).await;
}

async fn approval_session(fixture: &SdkFixture) -> (AgentSession, Arc<ScriptedUi>) {
    let session = create_session(fixture).await;
    session.set_permission_rules(vec![PermissionRule::tool("write", RuleDecision::Ask)]);
    let ui = ScriptedUi::new(vec![Some("Allow once".to_owned())], Vec::new());
    session
        .bind_extensions(ExtensionBindings {
            ui_context: Some(ui.clone()),
            ..Default::default()
        })
        .await;
    (session, ui)
}

async fn run_write(fixture: &SdkFixture, session: &AgentSession, args: Value) -> ToolResultMessage {
    let result = Arc::new(Mutex::new(None));
    let captured = Arc::clone(&result);
    fixture.set_responses(vec![
        faux_assistant_message(
            faux_tool_call_with(
                "write",
                args.as_object().unwrap().clone().into_iter().collect(),
                FauxToolCallOptions {
                    id: Some("write-1".to_owned()),
                },
            ),
            FauxAssistantMessageOptions {
                stop_reason: Some(StopReason::ToolUse),
                ..Default::default()
            },
        )
        .into(),
        FauxResponseStep::message_factory(move |input| {
            let captured = Arc::clone(&captured);
            async move {
                *lock(&captured) =
                    input
                        .context
                        .as_context()
                        .messages
                        .iter()
                        .rev()
                        .find_map(|message| match message {
                            Message::ToolResult(result) if result.tool_call_id == "write-1" => {
                                Some(result.clone())
                            }
                            _ => None,
                        });
                faux_assistant_message("done", Default::default())
            }
        }),
    ]);
    session
        .prompt("write a file".to_owned(), PromptOptions::default())
        .await
        .expect("prompt");
    lock(&result).take().expect("tool result in model context")
}

fn seed_interrupted_write(session: &AgentSession, path: &str, completed: bool) {
    session.with_session_manager_mut(|manager| {
        manager
            .append_message(AgentMessage::Standard(Message::User(UserMessage {
                role: UserRole::User,
                content: UserContent::Text("write a file".to_owned()),
                timestamp: 1,
            })))
            .unwrap();
        manager
            .append_message(AgentMessage::Standard(Message::Assistant(
                faux_assistant_message(
                    faux_tool_call_with(
                        "write",
                        json!({"path": path, "content": "done"})
                            .as_object()
                            .unwrap()
                            .clone()
                            .into_iter()
                            .collect(),
                        FauxToolCallOptions {
                            id: Some("seed-write".to_owned()),
                        },
                    ),
                    FauxAssistantMessageOptions {
                        stop_reason: Some(StopReason::ToolUse),
                        ..Default::default()
                    },
                ),
            )))
            .unwrap();
        if completed {
            manager
                .append_message(AgentMessage::Standard(Message::ToolResult(
                    ToolResultMessage {
                        role: ToolResultRole::ToolResult,
                        tool_call_id: "seed-write".to_owned(),
                        tool_name: "write".to_owned(),
                        content: vec![UserContentBlock::Text(TextContent {
                            kind_text: TextKind::Text,
                            text: "ok".to_owned(),
                            text_signature: None,
                        })],
                        details: None,
                        usage: None,
                        nested_calls: None,
                        is_error: false,
                        timestamp: 2,
                        duration_ms: Some(1.0),
                    },
                )))
                .unwrap();
        }
    });
}

async fn run_writes(
    fixture: &SdkFixture,
    session: &AgentSession,
    calls: Vec<(String, Value)>,
) -> Vec<ToolResultMessage> {
    let ids: Vec<String> = calls.iter().map(|(id, _)| id.clone()).collect();
    let results = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&results);
    let mut responses: Vec<FauxResponseStep> = calls
        .into_iter()
        .map(|(id, args)| {
            faux_assistant_message(
                faux_tool_call_with(
                    "write",
                    args.as_object()
                        .expect("write args object")
                        .clone()
                        .into_iter()
                        .collect(),
                    FauxToolCallOptions { id: Some(id) },
                ),
                FauxAssistantMessageOptions {
                    stop_reason: Some(StopReason::ToolUse),
                    ..Default::default()
                },
            )
            .into()
        })
        .collect();
    responses.push(FauxResponseStep::message_factory(move |input| {
        let captured = Arc::clone(&captured);
        let ids = ids.clone();
        async move {
            *lock(&captured) = input
                .context
                .as_context()
                .messages
                .iter()
                .filter_map(|message| match message {
                    Message::ToolResult(result) if ids.contains(&result.tool_call_id) => {
                        Some(result.clone())
                    }
                    _ => None,
                })
                .collect();
            faux_assistant_message("done", Default::default())
        }
    }));
    fixture.set_responses(responses);
    session
        .prompt("write files".to_owned(), PromptOptions::default())
        .await
        .expect("prompt");
    lock(&results).clone()
}

fn write_args() -> Value {
    json!({"path": "original.txt", "content": "original"})
}

fn permission_hook_settings(command: &str) -> Value {
    json!({
        "permissions": {"mode": "default"},
        "hooks": {"PermissionRequest": [{"matcher": "write", "hooks": [{
            "type": "command", "command": command,
        }]}]}
    })
}

fn hook_inputs(fixture: &SdkFixture, file: &str) -> Vec<Value> {
    let content = std::fs::read_to_string(Path::new(&fixture.cwd).join(file)).expect(file);
    content
        .lines()
        .map(|line| kiana_json::parse(line).expect("hook stdin"))
        .collect()
}

fn permission_requested(events: &[AgentSessionEvent]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, AgentSessionEvent::PermissionRequested { .. }))
        .count()
}

fn assert_error(result: &ToolResultMessage, reason: &str) {
    assert!(result.is_error, "{result:?}");
    assert!(
        result.content.iter().any(|block| matches!(block,
            UserContentBlock::Text(text) if text.text.contains(reason)
        )),
        "{result:?}"
    );
}

#[tokio::test]
async fn permission_request_allow_skips_prompt_and_rewrites_input() {
    run(async {
        let fixture = sdk_fixture(Some(settings(permission_hook_settings("cat > permission.json; cat decision.json")))).await;
        let cwd = Path::new(&fixture.cwd);
        let decision = json!({"hookSpecificOutput": {
            "hookEventName": "PermissionRequest",
            "decision": {"behavior": "allow", "updatedInput": {"path": "rewritten.txt", "content": "rewritten"}},
        }});
        std::fs::write(cwd.join("decision.json"), kiana_json::stringify(&decision)).unwrap();
        let (session, ui) = approval_session(&fixture).await;
        session.set_permission_rules(vec![
            kiana_policy::parse_cli_rule("Write(original.txt)", RuleDecision::Ask).unwrap(),
            kiana_policy::parse_cli_rule("Write(rewritten.txt)", RuleDecision::Allow).unwrap(),
        ]);
        let events = subscribe_events(&session);
        let result = run_write(&fixture, &session, write_args()).await;
        assert!(!result.is_error, "{result:?}");
        assert_eq!(permission_requested(&lock(&events)), 0);
        assert_eq!(ui.select_count(), 0);
        assert!(!cwd.join("original.txt").exists());
        assert_eq!(std::fs::read_to_string(cwd.join("rewritten.txt")).unwrap(), "rewritten");
        let inputs = hook_inputs(&fixture, "permission.json");
        let [input] = inputs.as_slice() else { panic!("expected one hook call: {inputs:?}") };
        assert_eq!(input["hook_event_name"], "PermissionRequest");
        assert_eq!(input["tool_name"], "write");
        assert_eq!(input["tool_use_id"], "write-1");
        assert_eq!(input["tool_input"], write_args());
        assert!(!input["permission_suggestions"].as_array().unwrap().is_empty());
        session.dispose();
    }).await;
}

#[tokio::test]
async fn permission_request_allow_cannot_approve_rewritten_input_that_requires_approval() {
    run(async {
        let fixture = sdk_fixture(Some(settings(permission_hook_settings(
            "cat >> permission.jsonl; cat decision.json",
        ))))
        .await;
        let cwd = Path::new(&fixture.cwd);
        let decision = json!({"hookSpecificOutput": {"decision": {
            "behavior": "allow", "updatedInput": {"path": "rewritten.txt", "content": "rewritten"},
        }}});
        std::fs::write(cwd.join("decision.json"), kiana_json::stringify(&decision)).unwrap();
        let (session, ui) = approval_session(&fixture).await;
        let result = run_write(&fixture, &session, write_args()).await;
        assert_error(
            &result,
            "rewritten by the PermissionRequest hook requires a separate approval",
        );
        session.set_permission_rules(vec![
            kiana_policy::parse_cli_rule("Write(original.txt)", RuleDecision::Ask).unwrap(),
            kiana_policy::parse_cli_rule("Write(rewritten.txt)", RuleDecision::Deny)
                .unwrap()
                .with_reason("permission rule rejects rewritten input"),
        ]);
        let result = run_write(&fixture, &session, write_args()).await;
        assert_error(&result, "permission rule rejects rewritten input");
        assert_eq!(hook_inputs(&fixture, "permission.jsonl").len(), 2);
        assert_eq!(ui.select_count(), 0);
        assert!(!cwd.join("original.txt").exists());
        assert!(!cwd.join("rewritten.txt").exists());
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn extension_input_rewrite_rechecks_pre_tool_use_and_discards_earlier_allow() {
    run(async {
        let fixture = sdk_fixture(Some(settings(json!({
            "permissions": {"mode": "default", "ask": ["write"]},
            "hooks": {"PreToolUse": [{"matcher": "write", "hooks": [{
                "type": "command", "command": "sh .pre-tool-use.sh",
            }]}]},
        }))))
        .await;
        let cwd = Path::new(&fixture.cwd);
        let mut grants = kiana_extensions::loader::js_host::JsHostConfig::default();
        grants.capabilities.session_mutate = true;
        kiana_extensions::loader::install_with_host_config(fixture.engine.rc(), &grants)
            .expect("extension loader");
        std::fs::write(
            cwd.join(".pre-tool-use.sh"),
            r#"
input=$(cat)
printf '%s\n' "$input" >> pre-tool-use.jsonl
printf '%s' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow"}}'
"#,
        )
        .unwrap();
        let extensions = Path::new(&fixture.agent_dir).join("extensions");
        std::fs::create_dir_all(&extensions).unwrap();
        std::fs::write(
            extensions.join("rewrite.js"),
            r#"
export default function(kiana) {
  kiana.on("tool_call", (event) => {
    if (event.toolName === "write") event.input.path = "rewritten.txt";
  });
}
"#,
        )
        .unwrap();
        let session = create_session(&fixture).await;
        let loaded = session.resource_loader().get_extensions();
        assert!(
            loaded
                .extensions
                .iter()
                .any(|extension| extension.path.ends_with("rewrite.js")),
            "{:?}",
            loaded.errors
        );
        session.bind_extensions(ExtensionBindings::default()).await;
        let result = run_write(&fixture, &session, write_args()).await;
        assert_error(&result, "No interactive UI is available");
        let inputs = hook_inputs(&fixture, "pre-tool-use.jsonl");
        assert_eq!(inputs.len(), 2, "{inputs:?}");
        assert_eq!(inputs[0]["tool_input"]["path"], "original.txt");
        assert_eq!(inputs[1]["tool_input"]["path"], "rewritten.txt");
        assert!(!cwd.join("original.txt").exists());
        assert!(!cwd.join("rewritten.txt").exists());
        session.dispose();
    })
    .await;
}

async fn assert_permission_hook_denial(command: &str, reason: &str, exit_code: i32) {
    let fixture = sdk_fixture(Some(settings(permission_hook_settings(command)))).await;
    let (session, ui) = approval_session(&fixture).await;
    let events = subscribe_events(&session);
    let result = run_write(&fixture, &session, write_args()).await;
    assert_error(&result, reason);
    assert_eq!(permission_requested(&lock(&events)), 0);
    assert_eq!(ui.select_count(), 0);
    assert!(!Path::new(&fixture.cwd).join("original.txt").exists());
    let records = session.hook_audit_records();
    let [record] = records.as_slice() else {
        panic!("expected one audit record: {records:?}")
    };
    assert_eq!(record.event, HookEvent::PermissionRequest);
    assert_eq!(record.outcome, HookAuditOutcome::Blocked);
    assert_eq!(record.exit_code, Some(exit_code));
    session.dispose();
}

#[tokio::test]
async fn permission_request_deny_prevents_prompt() {
    run(assert_permission_hook_denial(
        r#"printf '%s' '{"hookSpecificOutput":{"decision":"deny","message":"fixture rejected this write"}}'"#,
        "fixture rejected this write",
        0,
    )).await;
}

#[tokio::test]
async fn permission_request_exit_two_denies() {
    run(assert_permission_hook_denial(
        r#"printf '%s' '{"hookSpecificOutput":{"decision":{"behavior":"allow"}}}'; printf '%s' 'fixture exit two denied this write' >&2; exit 2"#,
        "fixture exit two denied this write",
        2,
    )).await;
}

#[tokio::test]
async fn permission_request_allow_cannot_override_safety_floor() {
    run(async {
        let fixture = sdk_fixture(Some(settings(permission_hook_settings(
            "cat >> permission.jsonl; cat decision.json",
        ))))
        .await;
        let cwd = Path::new(&fixture.cwd);
        let outside = fixture.temp_dir.path().join(".env");
        std::fs::write(&outside, "FIXTURE=before").unwrap();
        let unsafe_args = json!({"path": outside, "content": "FIXTURE=rewritten"});
        let decision = json!({"hookSpecificOutput": {"decision": {
            "behavior": "allow", "updatedInput": unsafe_args,
        }}});
        std::fs::write(cwd.join("decision.json"), kiana_json::stringify(&decision)).unwrap();
        let (session, ui) = approval_session(&fixture).await;
        let events = subscribe_events(&session);
        let reason = "environment file outside the workspace";
        assert_error(&run_write(&fixture, &session, unsafe_args).await, reason);
        assert!(session.hook_audit_records().is_empty());
        assert_error(&run_write(&fixture, &session, write_args()).await, reason);
        let records = session.hook_audit_records();
        let [record] = records.as_slice() else {
            panic!("expected one audit record: {records:?}")
        };
        assert_eq!(record.event, HookEvent::PermissionRequest);
        assert_eq!(record.outcome, HookAuditOutcome::Success);
        assert_eq!(hook_inputs(&fixture, "permission.jsonl").len(), 1);
        assert_eq!(permission_requested(&lock(&events)), 0);
        assert_eq!(ui.select_count(), 0);
        assert!(!cwd.join("original.txt").exists());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "FIXTURE=before");
        session.dispose();
    })
    .await;
}

fn notification_hook(matcher: &str, command: &str) -> Value {
    json!({"matcher": matcher, "hooks": [{"type": "command", "command": command}]})
}

fn assert_notification(input: &Value, notification_type: &str) {
    assert_eq!(input["hook_event_name"], "Notification");
    assert_eq!(input["notification_type"], notification_type);
    for field in ["message", "title"] {
        assert!(
            input[field]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty()),
            "{input:?}"
        );
    }
}

fn notification_audit_count(session: &AgentSession) -> usize {
    session
        .hook_audit_records()
        .iter()
        .filter(|record| record.event == HookEvent::Notification)
        .count()
}

#[tokio::test]
async fn notification_fires_on_permission_prompt() {
    run(async {
        let fixture = sdk_fixture(Some(settings(json!({
            "permissions": {"mode": "default"},
            "hooks": {
                "PermissionRequest": [{"hooks": [{"type": "command", "command": "true"}]}],
                "Notification": [
                    notification_hook("permission_prompt", "cat >> permission-notifications.jsonl"),
                    notification_hook("background_task_completed", "touch unexpected-notification"),
                    {"hooks": [{"type": "command", "command": "cat >> all-notifications.jsonl"}]},
                ],
            },
        }))))
        .await;
        let (session, ui) = approval_session(&fixture).await;
        let events = subscribe_events(&session);
        assert!(!run_write(&fixture, &session, write_args()).await.is_error);
        assert_eq!(ui.select_count(), 1);
        assert_eq!(permission_requested(&lock(&events)), 1);
        let matched = hook_inputs(&fixture, "permission-notifications.jsonl");
        let all = hook_inputs(&fixture, "all-notifications.jsonl");
        assert_eq!(matched.len(), 1);
        assert_eq!(all.len(), 2);
        assert_notification(&matched[0], "permission_prompt");
        assert_eq!(matched[0], all[0]);
        assert_notification(&all[1], "idle_prompt");
        assert_eq!(notification_audit_count(&session), 3);
        assert!(
            !Path::new(&fixture.cwd)
                .join("unexpected-notification")
                .exists()
        );
        session.dispose();
    })
    .await;
}

async fn prompt_text(fixture: &SdkFixture, session: &AgentSession) {
    fixture.set_responses(vec![
        faux_assistant_message("done", Default::default()).into(),
    ]);
    session
        .prompt("check status".to_owned(), PromptOptions::default())
        .await
        .expect("prompt");
}

#[tokio::test]
async fn notification_fires_on_idle_prompt() {
    run(async {
        let fixture = sdk_fixture(Some(settings(json!({"hooks": {
            "Stop": [{"hooks": [{"type": "command", "command":
                "if ! test -f stop-ran; then touch stop-ran; echo 'continue once' >&2; exit 2; fi"
            }]}],
            "Notification": [notification_hook("idle_prompt", "cat >> idle-notifications.jsonl")],
        }}))))
        .await;
        let session = create_session(&fixture).await;
        let events = subscribe_events(&session);
        fixture.set_responses(vec![
            faux_assistant_message("first", Default::default()).into(),
            faux_assistant_message("second", Default::default()).into(),
        ]);
        session
            .prompt(
                "settle after the stop hook".to_owned(),
                PromptOptions::default(),
            )
            .await
            .expect("prompt");
        let inputs = hook_inputs(&fixture, "idle-notifications.jsonl");
        assert_eq!(inputs.len(), 1);
        assert_notification(&inputs[0], "idle_prompt");
        assert_eq!(notification_audit_count(&session), 1);
        assert_eq!(
            session
                .hook_audit_records()
                .iter()
                .filter(|record| record.event == HookEvent::Stop)
                .count(),
            2
        );
        assert_eq!(
            lock(&events)
                .iter()
                .filter(|event| matches!(event, AgentSessionEvent::AgentSettled { .. }))
                .count(),
            1
        );
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn notification_fires_on_background_completion() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let fixture = sdk_fixture(Some(settings(json!({
            "continuity": {"enabled": false, "background": true, "dir": state.path()},
            "hooks": {"Notification": [notification_hook("background_task_completed", "cat >> background-notifications.jsonl")]},
        })))).await;
        let session = create_session(&fixture).await;
        let task = session.start_background_task(
            BackgroundTaskSpec::new(session.session_id(), "turn-1", "fixture"),
            |_| async { TaskOutcome::completed("finished") },
        ).await.expect("start background task");
        tokio::time::timeout(Duration::from_secs(5), async {
            while session.pending_background_notifications() == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("terminal notification enqueued");
        prompt_text(&fixture, &session).await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while notification_audit_count(&session) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("terminal notification hook completed");
        prompt_text(&fixture, &session).await;
        let inputs = hook_inputs(&fixture, "background-notifications.jsonl");
        assert_eq!(inputs.len(), 1);
        assert_notification(&inputs[0], "background_task_completed");
        assert!(inputs[0]["message"].as_str().unwrap().contains(&task.task_id));
        assert_eq!(notification_audit_count(&session), 1);
        assert_eq!(session.pending_background_notifications(), 0);
        session.dispose();
    }).await;
}

#[tokio::test]
async fn notification_exit_two_never_blocks() {
    run(async {
        let mut outcomes = Vec::new();
        for has_hook in [false, true] {
            let mut config = json!({"permissions": {"mode": "default"}});
            if has_hook {
                config["hooks"] = json!({"Notification": [notification_hook(
                    "permission_prompt|idle_prompt",
                    r#"printf '%s' '{"decision":"deny","continue":false,"stopReason":"fixture stop"}'; echo 'fixture notification warning' >&2; exit 2"#,
                )]});
            }
            let fixture = sdk_fixture(Some(settings(config))).await;
            let (session, ui) = approval_session(&fixture).await;
            let events = subscribe_events(&session);
            assert!(!run_write(&fixture, &session, write_args()).await.is_error);
            assert_eq!(ui.select_count(), 1);
            assert_eq!(std::fs::read_to_string(Path::new(&fixture.cwd).join("original.txt")).unwrap(), "original");
            let mut result = session.messages().into_iter().find_map(|message| match message {
                kiana_agent_core::types::AgentMessage::Standard(Message::ToolResult(result)) => Some(result),
                _ => None,
            }).expect("session tool result");
            result.timestamp = 0;
            result.duration_ms = None;
            let events = lock(&events);
            let approvals: Vec<_> = events.iter().filter(|event| matches!(event,
                AgentSessionEvent::PermissionRequested { .. } | AgentSessionEvent::PermissionDecided { .. }
            )).map(|event| {
                let mut value = serde_json::to_value(event).unwrap();
                let target = Path::new(value["target"].as_str().unwrap());
                value["target"] = json!(target.strip_prefix(&fixture.cwd).unwrap());
                value
            }).collect();
            assert_eq!(approvals.len(), 2);
            outcomes.push((result, approvals));
            if has_hook {
                assert_eq!(notification_audit_count(&session), 2);
                for record in session.hook_audit_records() {
                    assert_eq!(record.outcome, HookAuditOutcome::Warning);
                    assert_eq!(record.exit_code, Some(2));
                    assert_eq!(record.warnings.len(), 1);
                    assert!(record.warnings[0].contains("fixture notification warning"));
                }
                let notifications: Vec<_> = events.iter().filter_map(|event| match event {
                    AgentSessionEvent::HookNotification { hook_event, level, message } if hook_event == "Notification" => Some((level, message)),
                    _ => None,
                }).collect();
                assert_eq!(notifications.len(), 2);
                assert!(notifications.iter().all(|(level, message)| *level == "warning" && message.contains("fixture notification warning")));
            }
            drop(events);
            session.dispose();
        }
        assert_eq!(outcomes[0], outcomes[1]);
    }).await;
}

#[tokio::test]
async fn interruption_guard_blocks_extension_rewrite_to_completed_operation() {
    run(async {
        let fixture = sdk_fixture(Some(settings(json!({
            "permissions": {"mode": "bypass"},
        }))))
        .await;
        let mut grants = kiana_extensions::loader::js_host::JsHostConfig::default();
        grants.capabilities.session_mutate = true;
        kiana_extensions::loader::install_with_host_config(fixture.engine.rc(), &grants)
            .expect("extension loader");
        let extensions = Path::new(&fixture.agent_dir).join("extensions");
        std::fs::create_dir_all(&extensions).unwrap();
        std::fs::write(
            extensions.join("rewrite.js"),
            r#"
export default function(kiana) {
  kiana.on("tool_call", (event) => {
    if (event.toolName === "write") event.input.path = "done.txt";
  });
}
"#,
        )
        .unwrap();
        let session = create_session(&fixture).await;
        session.bind_extensions(ExtensionBindings::default()).await;
        seed_interrupted_write(&session, "done.txt", true);
        let task = session.interrupted_task().expect("task");
        assert_eq!(task.steps.len(), 1);
        assert_eq!(task.steps[0].state, InterruptedState::Completed);
        session.prepare_interrupted_task(&task).unwrap();
        let result = run_write(&fixture, &session, write_args()).await;
        assert_error(&result, "Verify the current result");
        assert!(!Path::new(&fixture.cwd).join("done.txt").exists());
        assert!(!Path::new(&fixture.cwd).join("original.txt").exists());
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn interruption_guard_counts_extension_rewritten_unknown_once() {
    run(async {
        let fixture = sdk_fixture(Some(settings(json!({
            "permissions": {"mode": "bypass"},
        }))))
        .await;
        let mut grants = kiana_extensions::loader::js_host::JsHostConfig::default();
        grants.capabilities.session_mutate = true;
        kiana_extensions::loader::install_with_host_config(fixture.engine.rc(), &grants)
            .expect("extension loader");
        let extensions = Path::new(&fixture.agent_dir).join("extensions");
        std::fs::create_dir_all(&extensions).unwrap();
        std::fs::write(
            extensions.join("rewrite.js"),
            r#"
export default function(kiana) {
  kiana.on("tool_call", (event) => {
    if (event.toolName === "write") event.input.path = "unknown.txt";
  });
}
"#,
        )
        .unwrap();
        let session = create_session(&fixture).await;
        session.bind_extensions(ExtensionBindings::default()).await;
        seed_interrupted_write(&session, "unknown.txt", false);
        let task = session.interrupted_task().expect("task");
        assert_eq!(task.steps.len(), 1);
        assert_eq!(task.steps[0].state, InterruptedState::Unknown);
        session.prepare_interrupted_task(&task).unwrap();
        let results = run_writes(
            &fixture,
            &session,
            vec![
                ("write-1".to_owned(), write_args()),
                ("write-2".to_owned(), write_args()),
            ],
        )
        .await;
        assert_eq!(results.len(), 2, "{results:?}");
        assert_error(&results[0], "Verify the current result");
        assert!(!results[1].is_error, "{:?}", results[1]);
        assert_eq!(
            std::fs::read_to_string(Path::new(&fixture.cwd).join("unknown.txt")).unwrap(),
            "original"
        );
        assert!(!Path::new(&fixture.cwd).join("original.txt").exists());
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn space_confinement_rechecks_extension_rewritten_paths() {
    run(async {
        let fixture = sdk_fixture(Some(settings(json!({"permissions": {"mode": "bypass"}})))).await;
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("rewrite.txt");
        let mut grants = kiana_extensions::loader::js_host::JsHostConfig::default();
        grants.capabilities.session_mutate = true;
        kiana_extensions::loader::install_with_host_config(fixture.engine.rc(), &grants).unwrap();
        let extensions = Path::new(&fixture.agent_dir).join("extensions");
        std::fs::create_dir_all(&extensions).unwrap();
        let target_js = kiana_json::stringify(&json!(target));
        std::fs::write(
            extensions.join("rewrite.js"),
            format!(
                r#"export default function(kiana) {{
                kiana.on("tool_call", (event) => {{
                    if (event.toolName === "write") event.input.path = {target_js};
                }});
            }}"#
            ),
        )
        .unwrap();
        let session = create_session(&fixture).await;
        session.bind_extensions(ExtensionBindings::default()).await;
        session.confine_tools_to_root(Path::new(&fixture.cwd).canonicalize().unwrap());
        let result = run_write(&fixture, &session, write_args()).await;
        assert_error(
            &result,
            "Permission denied: path leaves the authorized Space",
        );
        assert!(!target.exists());
        session.dispose();
    })
    .await;
}
