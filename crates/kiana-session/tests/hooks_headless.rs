#![cfg(unix)]

use crate::common;

use std::fs;
use std::time::Duration;

use common::{Harness, HarnessOptions, create_harness, run, settings_from_json};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxToolCallOptions, faux_assistant_message, faux_tool_call_with,
};
use kiana_ai::types::StopReason;
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::{ConfigPaths, SettingsManager, SettingsManagerCreateOptions};
use kiana_policy::hooks::{HookAuditOutcome, HookEvent, TrustHasher};
use kiana_session::agent_definition::builtin_agent_definitions;
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use kiana_session::panel_commands::{execute_headless, is_panel_command_text};
use kiana_session::subagent::{SubagentRuntimeOptions, SubagentTerminal};
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(10);

fn command(command: &str) -> Value {
    json!({"type": "command", "command": command})
}

async fn prompt(harness: &Harness, text: &str) {
    tokio::time::timeout(
        TIMEOUT,
        harness
            .session
            .prompt(text.to_owned(), PromptOptions::default()),
    )
    .await
    .expect("headless prompt completed without waiting for input")
    .unwrap();
}

fn read_tool_call(harness: &Harness, tool_use_id: &str) {
    let path = harness.temp_dir.path().join("readable.txt");
    fs::write(&path, "headless read fixture").unwrap();
    harness.set_responses(vec![
        faux_assistant_message(
            faux_tool_call_with(
                "read",
                json!({"path": path})
                    .as_object()
                    .unwrap()
                    .clone()
                    .into_iter()
                    .collect(),
                FauxToolCallOptions {
                    id: Some(tool_use_id.to_owned()),
                },
            ),
            FauxAssistantMessageOptions {
                stop_reason: Some(StopReason::ToolUse),
                ..Default::default()
            },
        )
        .into(),
        faux_assistant_message("done", Default::default()).into(),
    ]);
}

fn input(harness: &Harness, filename: &str) -> Value {
    let text = fs::read_to_string(harness.temp_dir.path().join(filename)).unwrap();
    kiana_json::parse(&text).unwrap()
}

fn assert_no_approval(harness: &Harness) {
    let events = harness.events.lock().unwrap();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, AgentSessionEvent::PermissionRequested { .. }))
    );
}

#[tokio::test]
async fn hooks_run_in_headless_session() {
    run(async {
        let pre = command("cat > pre.json");
        let stop = command("cat > subagent-stop.json");
        let hasher = TrustHasher::default();
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "hooksRequireApproval": true,
                "hookTrust": [
                    hasher.hash(HookEvent::PreToolUse, Some("read"), &pre).unwrap(),
                    hasher.hash(HookEvent::SubagentStop, None, &stop).unwrap(),
                ],
                "hooks": {
                    "PreToolUse": [{"matcher": "read", "hooks": [pre]}],
                    "SubagentStop": [{"hooks": [stop]}],
                },
            }))),
            ..Default::default()
        })
        .await;

        read_tool_call(&harness, "headless-read");
        prompt(&harness, "read the fixture").await;
        let pre = input(&harness, "pre.json");
        assert_eq!(pre["hook_event_name"], "PreToolUse");
        assert_eq!(pre["tool_use_id"], "headless-read");
        assert_eq!(pre["tool_name"], "read");
        assert!(
            pre["tool_input"]["path"]
                .as_str()
                .unwrap()
                .ends_with("readable.txt")
        );
        assert!(!pre["session_id"].as_str().unwrap().is_empty());

        harness.set_responses(vec![
            faux_assistant_message("child done", Default::default()).into(),
        ]);
        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.name == "general-purpose")
            .unwrap();
        let child = tokio::time::timeout(
            TIMEOUT,
            harness.session.spawn_subagent(
                definition,
                SubagentRuntimeOptions {
                    session_dir: Some(harness.temp_dir.path().join("children")),
                    ..Default::default()
                },
                "finish the delegated task",
                None,
            ),
        )
        .await
        .expect("headless subagent completed")
        .unwrap();
        assert_eq!(child.terminal.terminal, SubagentTerminal::Completed);
        let stop = input(&harness, "subagent-stop.json");
        assert_eq!(stop["hook_event_name"], "SubagentStop");
        assert_eq!(stop["agent_type"], "general-purpose");
        assert!(!stop["agent_id"].as_str().unwrap().is_empty());
        assert!(!stop["agent_transcript_path"].as_str().unwrap().is_empty());
        assert_eq!(stop["last_assistant_message"], "child done");
        assert_eq!(stop["stop_hook_active"], false);

        let records = harness.session.hook_audit_records();
        assert_eq!(
            records
                .iter()
                .map(|record| record.event)
                .collect::<Vec<_>>(),
            [HookEvent::PreToolUse, HookEvent::SubagentStop]
        );
        assert!(records.iter().all(
            |record| record.outcome == HookAuditOutcome::Success && record.exit_code == Some(0)
        ));
        assert_no_approval(&harness);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn unapproved_hook_is_skipped_in_headless() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("project");
        let agent_dir = dir.path().join("agent");
        let paths = ConfigPaths {
            system_dir: agent_dir.join("system"),
            managed_settings: agent_dir.join("managed.json"),
            enterprise_settings: agent_dir.join("enterprise.json"),
            user_settings: agent_dir.join("settings.json"),
        };
        let project_path = ConfigLayerSource::Project.standard_path_with(&paths, &cwd).unwrap();
        for (path, value) in [
            (&paths.user_settings, json!({"hooksRequireApproval": true})),
            (&project_path, json!({"hooks": {"PreToolUse": [{"hooks": [command("echo unexpected >&2; exit 2")]}]}})),
        ] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, kiana_json::stringify(&value)).unwrap();
        }
        let settings = SettingsManager::create_with_config_paths(
            cwd.to_str().unwrap(),
            agent_dir.to_str().unwrap(),
            SettingsManagerCreateOptions { project_trusted: Some(true) },
            &paths,
        );
        let harness = create_harness(HarnessOptions {
            settings_manager: Some(settings),
            ..Default::default()
        }).await;
        assert!(!is_panel_command_text("/hooks"));
        assert!(execute_headless(&harness.session, "/hooks").await.is_none());
        assert!(harness.session.hook_listing_snapshot().events.iter().any(|(event, entries)|
            *event == HookEvent::PreToolUse
                && entries.iter().any(|entry| entry.pending_approval_hash().is_some())
        ));
        read_tool_call(&harness, "unapproved-read");
        prompt(&harness, "/hooks").await;
        assert!(harness.session.messages().iter().any(|message| common::get_message_text(message) == "/hooks"));
        assert_eq!(harness.get_pending_response_count(), 0);
        assert!(harness.session.hook_audit_records().is_empty());
        assert_no_approval(&harness);
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn notification_is_audit_only_in_headless() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "hooks": {
                    "Notification": [{
                        "matcher": "idle_prompt",
                        "hooks": [command(r#"cat > notification.json; printf '%s' '{"continue":false,"decision":"deny"}'; echo 'headless notification' >&2; exit 2"#)],
                    }],
                },
            }))),
            ..Default::default()
        }).await;
        harness.set_responses(vec![faux_assistant_message("settled", Default::default()).into()]);
        prompt(&harness, "finish this turn").await;

        let notification = input(&harness, "notification.json");
        assert_eq!(notification["hook_event_name"], "Notification");
        assert_eq!(notification["notification_type"], "idle_prompt");
        assert!(!notification["message"].as_str().unwrap().is_empty());
        let records = harness.session.hook_audit_records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].event, HookEvent::Notification);
        assert_eq!(records[0].exit_code, Some(2));
        assert_eq!(records[0].outcome, HookAuditOutcome::Warning);
        assert!(records[0].warnings.iter().any(|warning| warning.contains("headless notification")));
        assert_eq!(harness.events_of_type("agent_settled").len(), 1);
        assert_no_approval(&harness);
        harness.cleanup();
    }).await;
}
