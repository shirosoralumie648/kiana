//! WP05-AC16：旧 settings、旧 session、旧 journal 的兼容性回归。
#![allow(clippy::arc_with_non_send_sync)]

use crate::common;
use crate::session_support;

use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use kiana_ai::types::UserContentBlock;
use kiana_config::settings::{DiagnosticKind, SettingsManager};
use kiana_json::stringify;
use kiana_session::agent_session::AgentSession;
use kiana_session::background::{
    BackgroundTaskJournal, BackgroundTaskManager, BackgroundTaskOptions, BackgroundTaskRecord,
    BackgroundTaskStatus, BackgroundTaskTerminal, MemoryTaskJournal, RecordingNotifier, TaskUsage,
};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;

use common::{HarnessOptions, create_harness, strip_elapsed_note};
use session_support::{SdkFixture, empty_loader, run, sdk_fixture, settings};

const DAY: u64 = 86_400_000;

#[tokio::test]
async fn legacy_settings_load_and_start_session() {
    run(async {
        let temp = tempfile::tempdir().expect("temporary settings directory");
        let project = temp.path().join("project");
        let agent = temp.path().join("agent");
        std::fs::create_dir(&project).expect("project directory");
        std::fs::create_dir(&agent).expect("agent directory");
        std::fs::write(
            agent.join("settings.json"),
            br#"{"shellPath":"/opt/bash","shellCommandPrefix":"set -x"}"#,
        )
        .expect("write legacy settings");

        let manager = SettingsManager::create(&project.to_string_lossy(), &agent.to_string_lossy());
        assert!(manager.drain_errors().is_empty());
        let shell = manager.get_shell_settings();
        assert_eq!(shell.path.as_deref(), Some("/opt/bash"));
        assert_eq!(shell.command_prefix.as_deref(), Some("set -x"));
        assert_eq!(manager.get_shell_path().as_deref(), Some("/opt/bash"));
        let diagnostics = manager.shell_settings_diagnostics();
        assert_eq!(diagnostics.len(), 2);
        assert!(
            diagnostics
                .iter()
                .all(|d| d.kind == DiagnosticKind::Warning)
        );
        assert_eq!(
            diagnostics[0].message,
            "shellPath is deprecated; use shell.path"
        );
        assert_eq!(
            diagnostics[1].message,
            "shellCommandPrefix is deprecated; use shell.commandPrefix"
        );

        let harness = create_harness(HarnessOptions {
            settings_manager: Some(manager),
            ..Default::default()
        })
        .await;
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn legacy_session_resume_starts_in_the_recorded_cwd() {
    run(async {
        let fixture = sdk_fixture(Some(settings(json!({
            "permissions": {"mode": "bypass"},
            "shell": {"snapshot": {"enabled": false}, "login": false},
        }))))
        .await;
        let sessions = fixture.temp_dir.path().join("sessions");
        let sub = Path::new(&fixture.cwd).join("sub");
        std::fs::create_dir(&sessions).expect("sessions directory");
        std::fs::create_dir(&sub).expect("subdirectory");
        let session_path = sessions.join("old.jsonl");
        let header = stringify(&json!({
            "type": "session",
            "id": "old-session",
            "cwd": fixture.cwd,
        }));
        std::fs::write(&session_path, format!("{header}\n")).expect("write v1 session");

        let project_cwd = std::fs::canonicalize(&fixture.cwd).expect("canonical project cwd");
        let sub_cwd = std::fs::canonicalize(&sub).expect("canonical subdirectory");
        let session = open_recorded_session(&fixture, &session_path, &sessions).await;
        assert_eq!(session.session_cwd(), fixture.cwd);
        let output = run_bash(&session, "initial-cwd", "pwd").await;
        assert_eq!(
            std::fs::canonicalize(output.trim()).expect("canonical initial pwd"),
            project_cwd
        );

        run_bash(&session, "change-cwd", "cd sub").await;
        assert_eq!(
            std::fs::canonicalize(session.session_cwd()).expect("canonical session cwd"),
            sub_cwd
        );
        let output = run_bash(&session, "changed-cwd", "pwd").await;
        assert_eq!(
            std::fs::canonicalize(output.trim()).expect("canonical changed pwd"),
            sub_cwd
        );

        let session_file = session.session_file().expect("session file");
        session.dispose();

        let resumed = open_recorded_session(&fixture, Path::new(&session_file), &sessions).await;
        assert_eq!(resumed.session_cwd(), fixture.cwd);
        let output = run_bash(&resumed, "resumed-cwd", "pwd").await;
        assert_eq!(
            std::fs::canonicalize(output.trim()).expect("canonical resumed pwd"),
            project_cwd
        );
        resumed.dispose();
        fixture.cleanup();
    })
    .await;
}

async fn open_recorded_session(fixture: &SdkFixture, path: &Path, sessions: &Path) -> AgentSession {
    let manager = SessionManager::open(
        &path.to_string_lossy(),
        Some(&sessions.to_string_lossy()),
        None,
    )
    .expect("open recorded session");
    let loader = empty_loader(&fixture.cwd, &fixture.agent_dir, &fixture.settings_manager).await;
    create_agent_session(CreateAgentSessionOptions {
        agent_dir: Some(fixture.agent_dir.clone()),
        model: fixture.model(Some("faux-1")),
        model_runtime: Some(fixture.model_runtime.clone()),
        settings_manager: Some(fixture.settings_manager.clone()),
        session_manager: Some(manager),
        resource_loader: Some(loader),
        ..Default::default()
    })
    .await
    .expect("create session with recorded cwd")
    .session
}

async fn run_bash(session: &AgentSession, call_id: &str, command: &str) -> String {
    let bash = session
        .state()
        .tools
        .into_iter()
        .find(|tool| tool.name == "bash")
        .expect("bash tool");
    let result = (bash.execute)
        .execute(call_id, json!({"command": command}), None, None)
        .await
        .expect("execute bash");
    strip_elapsed_note(&tool_output_text(&result))
}

fn tool_output_text(
    result: &kiana_agent_core::types::AgentToolResult<serde_json::Value>,
) -> String {
    result
        .content
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("")
}

#[tokio::test(flavor = "current_thread")]
async fn legacy_background_journal_is_readable_and_pruned_by_retention() {
    let dir = tempfile::tempdir().expect("temporary output directory");
    let stale = now_ms() - 30 * DAY;
    let running_output = b"running";
    let running = serde_json::from_value::<BackgroundTaskRecord>(json!({
        "version": 1,
        "taskId": "R",
        "parentSessionId": "parent",
        "parentTurnId": "turn-1",
        "tool": "bash",
        "status": "running",
        "terminalSeq": 0,
        "outputPath": dir.path().join("R.output"),
        "outputBytes": running_output.len(),
        "outputTruncated": false,
        "notified": false,
        "attempts": 1,
        "createdAtMs": 2,
        "updatedAtMs": stale,
    }))
    .expect("read legacy journal record");
    assert!(running.description.is_none());
    assert!(running.terminal.is_none());
    assert!(running.pid.is_none());
    assert!(!running.work_backed);
    assert!(running.work_id.is_none());
    assert!(running.run_id.is_none());
    assert_eq!(running.terminal_seq, 0);

    let journal = Arc::new(MemoryTaskJournal::new());
    let manager = BackgroundTaskManager::new(BackgroundTaskOptions::new(
        dir.path().to_path_buf(),
        journal.clone(),
        Arc::new(RecordingNotifier::new()),
    ));
    let completed = BackgroundTaskRecord {
        task_id: "A".to_owned(),
        status: BackgroundTaskStatus::Completed,
        terminal_seq: 1,
        terminal: Some(BackgroundTaskTerminal {
            status: BackgroundTaskStatus::Completed,
            reason: None,
            exit_code: Some(0),
            usage: TaskUsage::default(),
            verification: None,
            acceptance: None,
            finished_at_ms: stale,
        }),
        output_path: dir.path().join("A.output").to_string_lossy().into_owned(),
        output_bytes: 3,
        notified: true,
        created_at_ms: 1,
        ..running.clone()
    };
    save_record(&journal, &completed, b"abc").await;
    assert_eq!(
        manager.list("parent").await.unwrap().as_slice(),
        std::slice::from_ref(&completed)
    );
    assert_eq!(manager.task("A").await.unwrap().as_ref(), Some(&completed));
    save_record(&journal, &running, running_output).await;
    assert_eq!(
        manager.list("parent").await.unwrap(),
        [completed.clone(), running.clone()]
    );

    let before = now_ms();
    let (sweep, prune) = manager
        .sweep_and_prune(Some("parent"), 7 * DAY)
        .await
        .expect("sweep and prune legacy tasks");
    let after = now_ms();
    assert_eq!(sweep.terminalized, ["R"]);
    assert_eq!(prune.removed, ["A"]);
    assert!(prune.missing.is_empty());
    assert_eq!(prune.removed_bytes, 3);

    let interrupted = manager.task("R").await.unwrap().expect("running record");
    assert_eq!(interrupted.status, BackgroundTaskStatus::Interrupted);
    let terminal = interrupted.terminal.expect("interrupted terminal");
    assert_eq!(terminal.status, BackgroundTaskStatus::Interrupted);
    assert_eq!(terminal.reason.as_deref(), Some("process_lost"));
    assert!((before..=after).contains(&terminal.finished_at_ms));

    let error = tokio::fs::read(&completed.output_path)
        .await
        .expect_err("stale output should be removed");
    assert_eq!(error.kind(), ErrorKind::NotFound);
    let output = tokio::fs::read(&running.output_path)
        .await
        .expect("interrupted task output should be retained");
    assert_eq!(output, running_output);
    assert_eq!(interrupted.output_bytes, running.output_bytes);
    assert!(manager.task("A").await.unwrap().is_some());
}

async fn save_record(journal: &MemoryTaskJournal, record: &BackgroundTaskRecord, output: &[u8]) {
    tokio::fs::write(&record.output_path, output)
        .await
        .expect("write task output");
    journal
        .save(record.clone())
        .await
        .expect("save task record");
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time after Unix epoch")
        .as_millis()
        .try_into()
        .expect("system time fits in u64 milliseconds")
}
