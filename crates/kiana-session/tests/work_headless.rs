mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use common::*;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
use kiana_session::command_registry::HeadlessPolicy;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::panel_commands::{
    HeadlessWorkError, execute_headless, execute_work_headless, work_headless_policy,
};
use kiana_session::subagent::WorkId;
use kiana_session_core::session_manager::{SessionEntry, SessionManager};

async fn persisted_work_harness() -> Harness {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().to_str().unwrap();
    let sessions = temp.path().join("sessions");
    let manager = SessionManager::create(cwd, Some(sessions.to_str().unwrap()), None).unwrap();
    let continuity = ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..ContinuityOptions::new(temp.path().join("continuity"))
    };
    let harness = create_harness(HarnessOptions {
        temp_dir: Some(temp),
        session_manager: Some(manager),
        continuity: Some(continuity),
        ..Default::default()
    })
    .await;
    harness.append_session_message(AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text("Prepare the release".to_string()),
        timestamp: 1,
    })));
    let header = harness
        .session
        .create_work("Release", Vec::new())
        .await
        .unwrap();
    assert_eq!(header.work_id, WorkId(1));
    harness.session.submit_work(header.work_id).await.unwrap();
    harness
}

fn file_snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for child in fs::read_dir(root).unwrap() {
        let child = child.unwrap();
        let path = child.path();
        if child.file_type().unwrap().is_dir() {
            files.extend(file_snapshot(&path));
        } else {
            files.insert(path.clone(), fs::read(path).unwrap());
        }
    }
    files
}

#[tokio::test]
async fn read_text_write_unsupported_no_mutation() {
    run(async {
        let harness = persisted_work_harness().await;
        let session = &harness.session;
        let headers = session.work_headers().await.unwrap();
        let entries = session.session_manager().get_entries();
        let before = file_snapshot(harness.temp_dir.path());
        assert!(before.contains_key(Path::new(&session.session_file().unwrap())));

        let reads = [
            ("", "Active work: (none)"),
            ("list", "Works (1):"),
            ("status 1", "Work 1 [submitted]"),
            ("runs 1", "Work 1 has no runs."),
            ("focus", "Active work: (none)"),
            ("approvals", "No pending approvals."),
        ];
        for (args, prefix) in reads {
            assert_eq!(work_headless_policy(args), Some(HeadlessPolicy::Text));
            assert!(
                execute_work_headless(session, args)
                    .await
                    .unwrap()
                    .starts_with(prefix)
            );
        }
        for subcommand in [
            "receipts",
            "evidence",
            "facts",
            "budget",
            "compile",
            "subpm",
            "handoff",
            "inbox",
            "return",
            "decisions",
        ] {
            assert_eq!(work_headless_policy(subcommand), Some(HeadlessPolicy::Text));
            assert_eq!(
                execute_work_headless(session, subcommand).await,
                Err(HeadlessWorkError::ReadUnavailable {
                    subcommand: subcommand.to_string()
                })
            );
        }

        for subcommand in [
            "create",
            "use",
            "focus",
            "submit",
            "verify",
            "rework",
            "acceptance",
            "close",
            "archive",
            "fork",
            "plan",
            "contract",
            "pause",
            "resume",
            "run-now",
            "accept",
            "reject",
            "abandon",
            "approve",
            "deny",
            "board",
            "memory",
            "pin",
            "unpin",
            "link",
            "schedule",
            "profile",
            "workspace",
            "portfolio",
            "grants",
            "recovery",
            "connector",
            "audit",
            "model",
            "integration",
            "clear",
            "legacy",
        ] {
            let args = format!("{subcommand} 1");
            assert_eq!(
                work_headless_policy(&args),
                Some(HeadlessPolicy::Unsupported)
            );
            let error = execute_work_headless(session, &args).await.unwrap_err();
            assert_eq!(error.exit_code(), 2);
            assert!(matches!(
                &error,
                HeadlessWorkError::Unsupported { subcommand: name, .. } if name == subcommand
            ));
            assert!(error.to_string().contains(&format!("/work {subcommand}")));
        }

        session
            .settings_manager()
            .push_session_layer(serde_json::json!({"workbench": {"enabled": true}}));
        let error = execute_headless(session, "/work create blocked")
            .await
            .unwrap()
            .unwrap_err();
        assert!(error.contains("/work create is not available in non-interactive mode"));

        assert_eq!(session.active_work(), None);
        assert_eq!(session.work_headers().await.unwrap(), headers);
        assert_eq!(session.session_manager().get_entries(), entries);
        assert_eq!(file_snapshot(harness.temp_dir.path()), before);
        assert_eq!(harness.faux.state().call_count(), 0);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn bare_finish_commands_are_removed() {
    // Guard the call graph as well as the observable effect on a Submitted Work.
    let panel_source = include_str!("../src/panel_commands.rs");
    assert!(!panel_source.contains("finish_work_verification"));

    run(async {
        let harness = persisted_work_harness().await;
        let session = &harness.session;
        let before = file_snapshot(harness.temp_dir.path());
        let headers = session.work_headers().await.unwrap();
        let entries = session.session_manager().get_entries();
        for text in [
            "/work reject 1",
            "/work accept 1",
            "/work accept 1 --force --reason manual",
        ] {
            let error = execute_headless(session, text).await.unwrap().unwrap_err();
            assert!(error.contains("Usage error"));
            assert!(error.contains("AcceptanceGate"));
            assert!(error.contains("/work rework"));
        }
        assert_eq!(session.work_headers().await.unwrap(), headers);
        assert_eq!(session.session_manager().get_entries(), entries);
        assert_eq!(file_snapshot(harness.temp_dir.path()), before);
        assert_eq!(harness.faux.state().call_count(), 0);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn rework_records_a_change_request_without_finishing_verification() {
    run(async {
        let harness = persisted_work_harness().await;
        let session = &harness.session;
        let headers = session.work_headers().await.unwrap();
        let file = session.session_file().unwrap();
        let before = fs::read(&file).unwrap();

        assert!(
            execute_headless(session, "/work rework 99")
                .await
                .unwrap()
                .is_err()
        );
        assert_eq!(fs::read(&file).unwrap(), before);
        for (text, reason) in [
            (
                "/work rework 1 Add a regression check",
                Some("Add a regression check"),
            ),
            ("/work rework 1", None),
        ] {
            let output = execute_headless(session, text).await.unwrap().unwrap();
            assert_eq!(output, "Work 1: rework requested");
            let entries = session.session_manager().get_entries();
            let Some(SessionEntry::Custom(entry)) = entries.last() else {
                panic!("expected a rework request entry");
            };
            assert_eq!(entry.custom_type, "kiana.work.rework_requested");
            let data = entry.data.as_ref().unwrap();
            assert_eq!(data["command"], "review.request_change");
            assert_eq!(data["workUid"], headers[0].work_uid);
            assert_eq!(data["reason"], serde_json::json!(reason));
        }
        assert_eq!(session.work_headers().await.unwrap(), headers);
        let saved = fs::read_to_string(file).unwrap();
        assert_eq!(
            saved
                .matches("\"customType\":\"kiana.work.rework_requested\"")
                .count(),
            2
        );
        assert_eq!(harness.faux.state().call_count(), 0);
        harness.cleanup();
    })
    .await;
}
