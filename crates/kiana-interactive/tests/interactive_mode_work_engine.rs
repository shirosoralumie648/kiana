mod common;

use std::path::Path;

use kiana_config::settings::TuiMode;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_session::command_registry::command_registry;
use kiana_session::role_charter::RoleCharter;

fn mode(runtime: kiana_session::agent_session_runtime::AgentSessionRuntime) -> InteractiveMode {
    kiana_tui::theme::init_theme(Some("dark"), false);
    InteractiveMode::new(
        runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::new())),
            tui_mode: Some(TuiMode::Regular),
            ..Default::default()
        },
    )
}

async fn submit(mode: &mut InteractiveMode, command: &str) -> String {
    let before = mode.chat_render_text();
    mode.test_set_editor_text(command);
    mode.test_dispatch_submit(command);
    common::yield_tasks(12).await;
    assert_eq!(mode.test_editor_text(), "");
    assert_eq!(mode.test_pending_user_input_count(), 0);
    mode.chat_render_text()
        .strip_prefix(&before)
        .unwrap()
        .to_owned()
}

#[tokio::test(flavor = "current_thread")]
async fn fleet_submit_reports_workers_and_validates_dispatch() {
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
        let mut mode = mode(host.runtime);
        let list = submit(&mut mode, "/fleet").await;
        assert!(list.contains("No fleet workers"), "{list}");
        let bad = submit(&mut mode, "/fleet dispatch unknown-role inspect this").await;
        assert!(bad.contains("unknown-role"), "{bad}");
        assert!(bad.to_ascii_lowercase().contains("role"), "{bad}");
        let invalid_cancel = submit(&mut mode, "/fleet cancel not-an-id").await;
        assert!(invalid_cancel.contains("invalid"), "{invalid_cancel}");
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn workflow_submit_reads_and_cancels_a_persisted_run() {
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
        let directory = Path::new(&host.cwd).join(".kiana/workflows");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("review.yaml"),
            "schema_version: 1\nid: review\nentry: ask\nnodes:\n  - {id: ask, type: human_gate, prompt: \"Review?\", end: passed}\n",
        )
        .unwrap();
        let mut mode = mode(host.runtime);
        let started = submit(&mut mode, "/workflow start review").await;
        assert!(started.contains("Started workflow"), "{started}");
        assert!(started.contains("awaiting approval"), "{started}");
        let engine = mode.session().work_engine();
        let runs = engine.workflow_runs().unwrap();
        assert_eq!(runs.len(), 1);
        let id = &runs[0];
        let listed = submit(&mut mode, "/workflow list").await;
        assert!(listed.contains(id), "{listed}");
        let status = submit(&mut mode, &format!("/workflow status {id}")).await;
        assert!(status.contains("awaiting approval"), "{status}");
        let resumed = submit(&mut mode, &format!("/workflow resume {id}")).await;
        assert!(resumed.contains("Resumed workflow"), "{resumed}");
        let cancelled = submit(&mut mode, &format!("/workflow cancel {id}")).await;
        assert!(cancelled.contains("Cancelled workflow"), "{cancelled}");
        let status = submit(&mut mode, &format!("/workflow status {id}")).await;
        assert!(status.contains("workflow run cancelled"), "{status}");
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn workflow_approval_and_rerun_show_the_resulting_states() {
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
        let directory = Path::new(&host.cwd).join(".kiana/workflows");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("review.yaml"),
            "schema_version: 1\nid: review\nentry: ask\nnodes:\n  - {id: ask, type: human_gate, prompt: \"Review?\", output_schema: {type: string}, end: passed}\n",
        ).unwrap();
        let mut mode = mode(host.runtime);
        submit(&mut mode, "/workflow start review").await;
        let engine = mode.session().work_engine();
        let id = engine.workflow_runs().unwrap().pop().unwrap();
        let approved = submit(&mut mode, &format!("/workflow approve {id} \"reviewed\"")).await;
        assert!(approved.contains("Approved workflow") && approved.contains("finished · Passed"), "{approved}");
        let rerun = submit(&mut mode, &format!("/workflow rerun {id} ask")).await;
        assert!(rerun.contains("Rerunning workflow") && rerun.contains("awaiting approval"), "{rerun}");
    }).await;
}

#[tokio::test(flavor = "current_thread")]
async fn charter_submit_lists_and_selects_a_validated_role_charter() {
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
        let mut mode = mode(host.runtime);
        let engine = mode.session().work_engine();
        engine
            .set_charter(RoleCharter {
                charter_id: "review-scout".into(),
                issued_by: "master-pm".into(),
                base_template: "scout".into(),
                domain_expertise: "Code search".into(),
                mission: "Identify review evidence".into(),
                project_standards: Vec::new(),
                watch_outs: Vec::new(),
                frozen_interfaces: Vec::new(),
                deliverable_and_checks: Default::default(),
                overrides: Default::default(),
            })
            .unwrap();
        let listed = submit(&mut mode, "/charter list").await;
        assert!(listed.contains("review-scout"), "{listed}");
        let set = submit(&mut mode, "/charter set scout").await;
        assert!(set.contains("Active charter review-scout (scout)"), "{set}");
        let shown = submit(&mut mode, "/charter show").await;
        assert!(shown.contains("Prompt mode"), "{shown}");
        assert!(shown.contains("Identify review evidence"), "{shown}");
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}

#[test]
fn orchestration_commands_are_registered_for_help_and_completion() {
    for name in ["fleet", "workflow", "charter"] {
        let entry = command_registry()
            .iter()
            .find(|entry| entry.name == name)
            .unwrap();
        assert!(entry.argument_hint.is_some());
        assert_eq!(entry.surface.as_str(), "tui");
    }
}
