use crate::common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use common::*;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{Message, UserContent, UserMessage, UserRole};
use kiana_session::command_registry::HeadlessPolicy;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::panel_commands::{
    HeadlessWorkError, execute_headless, execute_work, execute_work_headless, work_headless_policy,
};
use kiana_session::subagent::WorkId;
use kiana_session_core::session_manager::{SessionEntry, SessionManager};

async fn persisted_work_harness() -> Harness {
    persisted_work_harness_with_isolation(false).await
}

async fn persisted_work_harness_with_isolation(isolated: bool) -> Harness {
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().to_str().unwrap();
    let sessions = temp.path().join("sessions");
    let manager = SessionManager::create(cwd, Some(sessions.to_str().unwrap()), None).unwrap();
    let settings_manager = isolated.then(|| {
        let root = temp.path();
        let agent = root.join("agent");
        kiana_config::settings::SettingsManager::create_with_config_paths(
            cwd,
            agent.to_str().unwrap(),
            kiana_config::settings::SettingsManagerCreateOptions {
                project_trusted: Some(true),
            },
            &kiana_config::settings::ConfigPaths {
                system_dir: root.join("system"),
                managed_settings: root.join("managed.json"),
                enterprise_settings: root.join("enterprise.json"),
                user_settings: agent.join("settings.json"),
            },
        )
    });
    let continuity = ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..ContinuityOptions::new(temp.path().join("continuity"))
    };
    let harness = create_harness(HarnessOptions {
        temp_dir: Some(temp),
        session_manager: Some(manager),
        settings_manager,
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

        // A portfolio lookup is local and read-only. A project session
        // cannot inspect the independent PM's receipts or trigger fallback.
        for args in [
            "portfolio",
            "portfolio api",
            "portfolio 1",
            "portfolio api extra",
        ] {
            assert_eq!(work_headless_policy(args), Some(HeadlessPolicy::Text));
            assert!(matches!(
                execute_work_headless(session, args).await,
                Err(HeadlessWorkError::Command(_))
            ));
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
            "grants",
            "recovery",
            "connector",
            "audit",
            "model",
            "integration",
            "clear",
            "legacy",
            "batch",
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
            let updated = session.work_headers().await.unwrap();
            assert_eq!(updated[0].state, headers[0].state);
            assert_eq!(
                updated[0].control.review.disposition,
                kiana_session::work_d0::control::ReviewDisposition::ChangeRequested
            );
            assert_eq!(updated[0].control.review.reason.as_deref(), reason);
        }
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

#[tokio::test]
async fn same_session_name_in_two_projects_keeps_distinct_work_ledgers_after_reopen() {
    use kiana_session_core::session_manager::NewSessionOptions;
    run(async {
        let shared_agent = tempfile::tempdir().unwrap();
        let mut expected = Vec::new();
        let mut roots = Vec::new();
        for objective in ["first project", "second project"] {
            let project = tempfile::tempdir().unwrap();
            let cwd = project.path().to_str().unwrap();
            let sessions = project.path().join("sessions");
            let manager = SessionManager::create(
                cwd,
                sessions.to_str(),
                Some(NewSessionOptions {
                    id: Some("daily".into()),
                    parent_session: None,
                }),
            )
            .unwrap();
            let file = manager.get_session_file().unwrap().to_owned();
            let harness = create_harness(HarnessOptions {
                temp_dir: Some(project),
                session_manager: Some(manager),
                continuity: Some(ContinuityOptions::local_host(shared_agent.path())),
                ..Default::default()
            })
            .await;
            let header = harness
                .session
                .create_work(objective, vec![])
                .await
                .unwrap();
            assert_eq!(header.work_id, WorkId(1));
            assert!(Path::new(&file).is_file());
            roots.push(
                harness
                    .session
                    .durable_work_store()
                    .unwrap()
                    .root()
                    .to_path_buf(),
            );
            harness.cleanup();
            expected.push((harness.temp_dir, file, header));
        }
        assert_ne!(roots[0], roots[1]);
        for (project, file, header) in expected {
            let manager = SessionManager::open(&file, None, None).unwrap();
            let harness = create_harness(HarnessOptions {
                temp_dir: Some(project),
                session_manager: Some(manager),
                continuity: Some(ContinuityOptions::local_host(shared_agent.path())),
                ..Default::default()
            })
            .await;
            assert_eq!(harness.session.work_headers().await.unwrap(), vec![header]);
            harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn migrated_work_status_runs_and_rework_use_the_same_record() {
    use kiana_session::work_d0::ledger::DurableWorkLedgerV3;
    use kiana_session::work_d0::migration::adopt_v2_to_v3;
    run(async {
        let harness = persisted_work_harness().await;
        let session = &harness.session;
        let engine = session.work_engine();
        let work = engine.status(WorkId(1)).await.unwrap();
        let store = session.durable_work_store().unwrap();
        let ledger = DurableWorkLedgerV3::new(store.root(), session.session_id());
        let backup = tempfile::tempdir().unwrap();
        adopt_v2_to_v3(&ledger, backup.path(), "archive-read-test", |_| false)
            .await
            .unwrap();
        let migrated = engine.status(work.work_id).await.unwrap();
        assert_eq!(migrated.work_uid, work.work_uid);
        assert_eq!(migrated.state, work.state);
        assert!(session.work_runs(work.work_id).await.unwrap().is_empty());
        engine
            .rework(work.work_id, Some("new review".into()))
            .await
            .unwrap();
        let current = engine.status(work.work_id).await.unwrap();
        assert_eq!(current.control.review.reason.as_deref(), Some("new review"));
        assert_eq!(session.work_headers().await.unwrap(), vec![current]);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn work_history_commands_resolve_owner_and_keep_read_views_read_only() {
    run(async {
        let harness = persisted_work_harness().await;
        let session = &harness.session;
        let snapshot = file_snapshot(harness.temp_dir.path());
        let rendered = execute_work_headless(session, "run-log 1").await.unwrap();
        let value: serde_json::Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(value["revision"], 0);
        assert_eq!(value["timeline"], serde_json::json!([]));
        assert!(
            execute_work_headless(session, "run-log 1 goal unclassified 0")
                .await
                .is_ok()
        );
        assert!(
            execute_work_headless(session, "run-log never-owned")
                .await
                .is_err()
        );
        assert!(
            execute_work_headless(session, "run-original 1 never-owned 1")
                .await
                .is_err()
        );
        assert!(matches!(
            execute_work_headless(session, "run-annotate 1 0 {}").await,
            Err(HeadlessWorkError::Unsupported { .. })
        ));
        assert!(
            execute_work_headless(session, "rework-brief 1")
                .await
                .is_err()
        );
        assert_eq!(file_snapshot(harness.temp_dir.path()), snapshot);
    })
    .await;
}

#[tokio::test]
async fn batch_entry_imports_and_displays_status_without_a_model() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let manager = SessionManager::create(
            root.to_str().unwrap(),
            Some(root.join("sessions").to_str().unwrap()),
            None,
        )
        .unwrap();
        let settings = kiana_config::settings::SettingsManager::create(
            root.to_str().unwrap(),
            root.join("agent").to_str().unwrap(),
        );
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            session_manager: Some(manager),
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;
        let root = harness.temp_dir.path();
        fs::write(root.join("a.txt"), "source a").unwrap();
        let manifest = root.join("manifest.csv");
        fs::write(&manifest, "id,source,task\na,a.txt,read a\n").unwrap();
        let preview = execute_work(
            &harness.session,
            &format!("batch preview {} --concurrency 1", manifest.display()),
        )
        .await
        .unwrap();
        let batch_id = preview.split_whitespace().nth(1).unwrap();
        assert!(batch_id.starts_with("batch-"));
        assert!(preview.contains("a.txt"));
        let status = execute_work(&harness.session, &format!("batch status {batch_id}"))
            .await
            .unwrap();
        assert!(status.contains(batch_id));
        let export = root.join("export.csv");
        execute_work(
            &harness.session,
            &format!("batch export {batch_id} {}", export.display()),
        )
        .await
        .unwrap();
        let csv = fs::read_to_string(export).unwrap();
        assert!(csv.contains("a.txt"));
        harness
            .session
            .settings_manager()
            .push_session_layer(serde_json::json!({"workbench": {"enabled": true}}));
        let error = execute_headless(
            &harness.session,
            &format!("/work batch run {batch_id} --only-failed"),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(error.contains("/work batch is not available in non-interactive mode"));
        for args in [
            format!("batch preview {}", manifest.display()),
            format!("batch run {batch_id} --only-failed"),
            format!("batch status {batch_id}"),
            format!("batch export {batch_id}"),
        ] {
            assert_eq!(
                work_headless_policy(&args),
                Some(HeadlessPolicy::Unsupported)
            );
            assert!(matches!(
                execute_work_headless(&harness.session, &args).await,
                Err(HeadlessWorkError::Unsupported { .. })
            ));
        }
    })
    .await;
}

#[tokio::test]
async fn interactive_manual_event_inbox_requires_confirmation_and_refuses_stale_revisions() {
    run(async {
        let harness = persisted_work_harness_with_isolation(true).await;
        let session = &harness.session;
        assert!(
            execute_work_headless(session, "event draft test")
                .await
                .is_err()
        );
        execute_work(session, "use 1").await.unwrap();
        let engine = session.work_engine();
        let uid = engine.active_work_uid().await.unwrap().unwrap();
        let inbox = engine.open_external_event_inbox(&uid).await.unwrap();
        execute_work(session, "event draft inspect locally")
            .await
            .unwrap();
        let draft = inbox.subscriptions().await.unwrap().pop().unwrap();
        let send = |rev| format!("event send {} {rev} sample 123 local-data", draft.id);
        assert!(execute_work(session, &send(draft.revision)).await.is_err());
        assert!(
            execute_work(session, &format!("event confirm {} 999", draft.id))
                .await
                .is_err()
        );
        execute_work(
            session,
            &format!("event confirm {} {}", draft.id, draft.revision),
        )
        .await
        .unwrap();
        let active = inbox.subscriptions().await.unwrap().pop().unwrap();
        assert!(
            execute_work(session, &send(active.revision))
                .await
                .unwrap()
                .contains("已投递")
        );
        assert!(
            execute_work(session, &send(active.revision))
                .await
                .unwrap()
                .contains("重复")
        );
        let pending = execute_work(session, &format!("event pending {}", draft.id))
            .await
            .unwrap();
        assert!(pending.contains("local-data"));
        execute_work(
            session,
            &format!(
                "event ignore {} {} sample handled-manually",
                draft.id, active.revision
            ),
        )
        .await
        .unwrap();
        assert!(
            !execute_work(session, &format!("event pending {}", draft.id))
                .await
                .unwrap()
                .contains("local-data")
        );
        assert_eq!(
            engine
                .open_external_event_inbox(&uid)
                .await
                .unwrap()
                .receipts(&draft.id)
                .await
                .unwrap()
                .len(),
            1
        );
        execute_work(
            session,
            &format!("event pause {} {}", draft.id, active.revision),
        )
        .await
        .unwrap();
        assert!(execute_work(session, &send(active.revision)).await.is_err());
        let paused = inbox.subscriptions().await.unwrap().pop().unwrap();
        execute_work(
            session,
            &format!("event revoke {} {}", draft.id, paused.revision),
        )
        .await
        .unwrap();
        let revoked = inbox.subscriptions().await.unwrap().pop().unwrap();
        assert!(
            execute_work(
                session,
                &format!("event confirm {} {}", draft.id, revoked.revision)
            )
            .await
            .is_err()
        );
        assert_eq!(harness.faux.state().call_count(), 0);
        harness.cleanup();
    })
    .await;
}
