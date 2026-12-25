#![cfg(unix)]

use crate::common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Harness, HarnessOptions, create_harness, get_message_text, run, settings_from_json};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message,
};
use kiana_ai::types::{Message, StopReason};
use kiana_policy::hooks::HookEvent;
use kiana_session::agent_definition::builtin_agent_definitions;
use kiana_session::agent_session::AgentSessionEvent;
use kiana_session::subagent::{SubagentRunOutcome, SubagentRuntimeOptions, SubagentTerminal};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const TASK: &str = "Run the delegated task";

async fn fixture(hooks: Value) -> Harness {
    create_harness(HarnessOptions {
        provider: Some(format!("faux-subagent-lifecycle-{}", uuid::Uuid::new_v4())),
        settings: Some(settings_from_json(json!({"hooks": hooks}))),
        ..Default::default()
    })
    .await
}

fn command(command: &str) -> Value {
    json!({"type": "command", "command": command})
}

fn hook(handler: Value) -> Value {
    json!([{"matcher": "general", "hooks": [handler]}])
}

fn record_requests(harness: &Harness, replies: &[&str]) -> Arc<Mutex<Vec<Vec<String>>>> {
    let requests = Arc::new(Mutex::new(Vec::new()));
    harness.set_responses(
        replies
            .iter()
            .map(|reply| {
                let requests = Arc::clone(&requests);
                let reply = reply.to_string();
                FauxResponseStep::message_factory(move |input| {
                    let requests = Arc::clone(&requests);
                    let reply = reply.clone();
                    async move {
                        let users = input
                            .context
                            .as_context()
                            .messages
                            .iter()
                            .filter(|message| matches!(message, Message::User(_)))
                            .map(|message| {
                                get_message_text(&AgentMessage::Standard(message.clone()))
                            })
                            .collect();
                        requests.lock().unwrap().push(users);
                        faux_assistant_message(reply, Default::default())
                    }
                })
            })
            .collect(),
    );
    requests
}

async fn spawn(harness: &Harness, cancel: Option<CancellationToken>) -> SubagentRunOutcome {
    let mut definition = builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == "general-purpose")
        .unwrap();
    definition.name = "general".to_owned();
    harness
        .session
        .spawn_subagent(
            definition,
            SubagentRuntimeOptions {
                session_dir: Some(harness.temp_dir.path().join("children")),
                ..Default::default()
            },
            TASK,
            cancel,
        )
        .await
        .expect("subagent run")
}

fn inputs(harness: &Harness, filename: &str) -> Vec<Value> {
    std::fs::read_to_string(harness.temp_dir.path().join(filename))
        .expect("hook input log")
        .lines()
        .map(|line| kiana_json::parse(line).expect("hook input JSON"))
        .collect()
}

fn warnings(harness: &Harness, event: HookEvent) -> Vec<String> {
    harness
        .events_of_type("hook_notification")
        .into_iter()
        .filter_map(|notification| match notification {
            AgentSessionEvent::HookNotification {
                hook_event,
                level,
                message,
            } if hook_event == event.as_str() && level == "warning" => Some(message),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn subagent_start_context_reaches_first_request() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let parent_dir = dir.path().to_str().unwrap();
        for hook_command in ["printf 'be terse & clear'", "cat start-output.json"] {
            let harness = create_harness(HarnessOptions {
                provider: Some(format!("faux-subagent-start-{}", uuid::Uuid::new_v4())),
                session_manager: Some(SessionManager::create(parent_dir, Some(parent_dir), None).unwrap()),
                settings: Some(settings_from_json(json!({
                    "hooks": {"SubagentStart": hook(command(&format!("cat >> start.jsonl; {hook_command}")))}
                }))),
                ..Default::default()
            }).await;
            std::fs::write(
                harness.temp_dir.path().join("start-output.json"),
                kiana_json::stringify(&json!({
                    "hookSpecificOutput": {
                        "hookEventName": "SubagentStart",
                        "additionalContext": "be terse & clear",
                    },
                })),
            ).unwrap();

            let requests = record_requests(&harness, &["done"]);
            let outcome = spawn(&harness, None).await;
            assert_eq!(outcome.terminal.terminal, SubagentTerminal::Completed);
            assert_eq!(*requests.lock().unwrap(), vec![vec![
                format!("{TASK}\n\n<hook-context>be terse &amp; clear</hook-context>")
            ]]);

            let events = inputs(&harness, "start.jsonl");
            let parent = harness.session_manager();
            assert_eq!(events, vec![json!({
                "session_id": parent.get_session_id(),
                "transcript_path": parent.get_session_file().unwrap(),
                "cwd": harness.temp_dir.path().to_str().unwrap(),
                "hook_event_name": "SubagentStart",
                    "permission_mode": "workspace",
                "agent_id": outcome.link.child_session_id,
                "agent_type": "general",
            })]);
            harness.cleanup();
        }
    }).await;
}

#[tokio::test]
async fn subagent_start_exit_two_is_ignored_with_warning() {
    run(async {
        let harness = fixture(json!({
            "SubagentStart": [{"matcher": "general", "hooks": [
                command("cat >> start.jsonl; cat rejected-output.json; printf 'rejected' >&2; exit 2"),
                command("cat >/dev/null; printf 'keep this context'"),
            ]}],
        })).await;
        std::fs::write(
            harness.temp_dir.path().join("rejected-output.json"),
            kiana_json::stringify(&json!({
                "decision": "block",
                "reason": "rejected",
                "hookSpecificOutput": {"additionalContext": "ignore this context"},
            })),
        ).unwrap();

        let requests = record_requests(&harness, &["done"]);
        let outcome = spawn(&harness, None).await;
        assert_eq!(outcome.terminal.terminal, SubagentTerminal::Completed);
        assert_eq!(*requests.lock().unwrap(), vec![vec![
            format!("{TASK}\n\n<hook-context>keep this context</hook-context>")
        ]]);
        assert_eq!(inputs(&harness, "start.jsonl").len(), 1);

        let warnings = warnings(&harness, HookEvent::SubagentStart);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("exit code 2"));
        let records = harness.session.hook_audit_records();
        let record = records.iter().find(|record| record.event == HookEvent::SubagentStart && record.exit_code == Some(2)).expect("ignored hook audit");
        assert_eq!(record.warnings, warnings);
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn subagent_stop_feedback_reruns_subagent() {
    run(async {
        for blocking_command in ["printf 'add tests' >&2; exit 2", "cat block.json"] {
            let harness = fixture(json!({
                "SubagentStop": hook(command(&format!(
                    "cat >> stop.jsonl; if ! test -f stop-seen; then touch stop-seen; {blocking_command}; fi"
                ))),
            })).await;
            std::fs::write(
                harness.temp_dir.path().join("block.json"),
                kiana_json::stringify(&json!({"decision": "block", "reason": "add tests"})),
            ).unwrap();

            let requests = record_requests(&harness, &["draft", "revised"]);
            let outcome = spawn(&harness, None).await;
            assert_eq!(outcome.terminal.terminal, SubagentTerminal::Completed);
            assert_eq!(outcome.terminal.result.as_deref(), Some("revised"));
            assert_eq!(*requests.lock().unwrap(), vec![vec![TASK], vec![TASK, "add tests"]]);
            let inputs = inputs(&harness, "stop.jsonl");
            assert_eq!(inputs.len(), 2);
            for (input, (active, last_message)) in inputs.iter().zip([(false, "draft"), (true, "revised")]) {
                assert_eq!(input["stop_hook_active"], active);
                assert_eq!(input["last_assistant_message"], last_message);
                assert_eq!(input["agent_id"], outcome.link.child_session_id);
                assert_eq!(input["agent_type"], "general");
                assert_eq!(input["agent_transcript_path"], outcome.session_file.as_deref().unwrap());
            }
            harness.cleanup();
        }
    }).await;
}

#[tokio::test]
async fn subagent_stop_retries_are_bounded() {
    run(async {
        let harness = fixture(json!({
            "SubagentStop": hook(command("cat >> stop.jsonl; printf 'retry' >&2; exit 2")),
        }))
        .await;
        let requests = record_requests(
            &harness,
            &["initial", "first", "second", "third", "unexpected"],
        );
        let outcome = tokio::time::timeout(Duration::from_secs(30), spawn(&harness, None))
            .await
            .expect("subagent stop hooks must finish within 30 seconds");
        assert_eq!(outcome.terminal.terminal, SubagentTerminal::Completed);
        assert_eq!(outcome.terminal.result.as_deref(), Some("third"));
        assert_eq!(requests.lock().unwrap().len(), 4);
        assert_eq!(harness.faux.state().call_count(), 4);
        let inputs = inputs(&harness, "stop.jsonl");
        assert_eq!(
            inputs
                .iter()
                .map(|input| input["stop_hook_active"].as_bool().unwrap())
                .collect::<Vec<_>>(),
            vec![false, true, true, true]
        );
        let warnings = warnings(&harness, HookEvent::SubagentStop);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("retry limit (3) reached"));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn failed_subagent_does_not_run_stop_hook() {
    run(async {
        let harness = fixture(json!({
            "SubagentStop": hook(command("cat >> stop.jsonl; exit 2")),
        }))
        .await;
        harness.set_responses(vec![
            faux_assistant_message(
                "truncated",
                FauxAssistantMessageOptions {
                    stop_reason: Some(StopReason::Length),
                    ..Default::default()
                },
            )
            .into(),
        ]);
        let outcome = spawn(&harness, None).await;
        assert_eq!(outcome.terminal.terminal, SubagentTerminal::Failed);
        assert!(!harness.temp_dir.path().join("stop.jsonl").exists());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn cancelling_subagent_during_stop_hook_prevents_rerun() {
    run(async {
        let harness = fixture(json!({
            "SubagentStop": hook(command("cat >> stop.jsonl; sleep 30; exit 2")),
        }))
        .await;
        let requests = record_requests(&harness, &["done", "unexpected"]);
        let cancel = CancellationToken::new();
        let marker = harness.temp_dir.path().join("stop.jsonl");
        let (outcome, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(spawn(&harness, Some(cancel.clone())), async {
                while !marker.exists() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                cancel.cancel();
            })
        })
        .await
        .expect("cancellation must interrupt the hook");
        assert_eq!(outcome.terminal.terminal, SubagentTerminal::Cancelled);
        assert_eq!(requests.lock().unwrap().len(), 1);
        harness.cleanup();
    })
    .await;
}
