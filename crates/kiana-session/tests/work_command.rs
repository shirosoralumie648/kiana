//! `/work` 产品命令（headless / print / TUI 共用 `execute_headless`）。
//!
//! 覆盖：空账本、列表、切换 active Work、非法 id、clear、无账本会话。

use crate::common;

use common::*;
use kiana_session::panel_commands::{RESTORE_COMMAND_USAGE, WORK_COMMAND_USAGE, execute_headless};
use kiana_session::subagent::{
    RunId, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval, WorkId, WorkMode, WorkRecord,
    WorkRecovery, WorkRequest, WorkResult, WorkStore,
};

fn work_continuity(state_dir: &std::path::Path) -> kiana_session::continuity::ContinuityOptions {
    kiana_session::continuity::ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..kiana_session::continuity::ContinuityOptions::new(state_dir)
    }
}

fn request(work_id: i64, prompt: &str) -> WorkRequest {
    WorkRequest {
        protocol: WORK_PROTOCOL_VERSION,
        work_id: WorkId(work_id),
        run_id: RunId::new(format!("run-{work_id}")),
        plan_id: None,
        profile: "general-purpose".to_string(),
        prompt: prompt.to_string(),
        mode: WorkMode::Task,
        approval: WorkApproval::Headless,
        recovery: WorkRecovery::Fail,
        acceptance_policy: WorkAcceptancePolicy::ReportOnly,
        acceptance_criteria: Vec::new(),
        workdir: None,
        isolation: None,
        depth: 1,
        max_turns: None,
        token_budget: None,
        timeout_seconds: None,
        max_calls: None,
        read_only: false,
        resumable: false,
        profile_hash: None,
    }
}

#[tokio::test]
async fn work_command_lists_and_switches_the_active_scope() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let session_id = harness.session.session_id();
        let store = harness.session.durable_work_store().expect("work store");

        let empty = execute_headless(&harness.session, "/work list")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(empty, "No works.");
        let status = execute_headless(&harness.session, "/work")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(status, "Active work: (none)");

        for (id, prompt) in [(1, "ship the release"), (2, "fix the flaky test")] {
            let request = request(id, prompt);
            store
                .begin(WorkRecord::new(
                    request.clone(),
                    session_id.clone(),
                    None,
                    None,
                    id as u64,
                ))
                .await
                .expect("begin");
            let result = WorkResult::failure(&request, "boom", 1, 2);
            store.finish(&session_id, &result).await.expect("finish");
        }

        let list = execute_headless(&harness.session, "/work list")
            .await
            .expect("panel command")
            .expect("ok");
        assert!(list.starts_with("Works (2):"), "{list}");
        assert!(list.contains("[1] submitted"), "{list}");
        assert!(list.contains("tip=failed"), "{list}");
        assert!(list.contains("ship the release"), "{list}");

        let used = execute_headless(&harness.session, "/work use 2")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(used, "Active work: 2");
        assert_eq!(harness.session.active_work(), Some(WorkId(2)));

        let status = execute_headless(&harness.session, "/work")
            .await
            .expect("panel command")
            .expect("ok");
        assert!(status.contains("Work 2 [submitted] (active)"), "{status}");
        assert!(status.contains("fix the flaky test"), "{status}");

        let list = execute_headless(&harness.session, "/work list")
            .await
            .expect("panel command")
            .expect("ok");
        assert!(list.contains("(active)"), "{list}");

        let missing = execute_headless(&harness.session, "/work use 99")
            .await
            .expect("panel command")
            .expect_err("missing work must be rejected");
        assert!(missing.contains("was not found"), "{missing}");

        execute_headless(&harness.session, "/work clear")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(harness.session.active_work(), None);

        let usage = execute_headless(&harness.session, "/work bogus")
            .await
            .expect("panel command")
            .expect_err("bad usage");
        assert_eq!(usage, WORK_COMMAND_USAGE);

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn work_command_reports_a_missing_ledger() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let list = execute_headless(&harness.session, "/work list")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(list, "Work ledger is not enabled for this session.");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn restore_requires_checkpoints_and_an_explicit_confirmation() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let preview = execute_headless(&harness.session, "/restore")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(preview, "Checkpoints are not enabled for this session.");
        let confirmed = execute_headless(&harness.session, "/restore confirm")
            .await
            .expect("panel command")
            .expect("ok");
        assert_eq!(confirmed, "Checkpoints are not enabled for this session.");
        let usage = execute_headless(&harness.session, "/restore bogus")
            .await
            .expect("panel command")
            .expect_err("bad usage");
        assert_eq!(usage, RESTORE_COMMAND_USAGE);
        harness.cleanup();
    })
    .await;
}

/// P1：用户直接创建 Work、追加 Run、独立验证、关闭/归档与 fork_copy。
#[tokio::test]
async fn work_command_creates_runs_verifies_closes_and_forks() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let session_id = harness.session.session_id();
        let store = harness.session.durable_work_store().expect("work store");

        let created = execute_headless(
            &harness.session,
            "/work create ship the release --accept tests_passed:cargo test --accept file:README exists",
        )
        .await
        .expect("panel command")
        .expect("create");
        assert!(created.contains("Created work 1"), "{created}");
        assert!(created.contains("state: open"), "{created}");

        let list = execute_headless(&harness.session, "/work list")
            .await
            .expect("panel command")
            .expect("ok");
        assert!(list.contains("[1] open"), "{list}");
        assert!(list.contains("runs=0"), "{list}");

        // 通过账本 API 追加 Run（模型路径由 task 工具/子代理写入同一 Work）。
        let request = request(1, "ship the release");
        store
            .begin_run(WorkRecord::new(
                request.clone(),
                session_id.clone(),
                None,
                None,
                1,
            ))
            .await
            .expect("begin run");
        let result = WorkResult::failure(&request, "boom", 1, 2);
        store.finish(&session_id, &result).await.expect("finish");

        let status = execute_headless(&harness.session, "/work status 1")
            .await
            .expect("panel command")
            .expect("ok");
        assert!(status.contains("Work 1 [submitted]"), "{status}");
        assert!(status.contains("runs: 1"), "{status}");

        let runs = execute_headless(&harness.session, "/work runs 1")
            .await
            .expect("panel command")
            .expect("ok");
        assert!(runs.contains("run-1"), "{runs}");
        assert!(runs.contains("failed"), "{runs}");
        assert!(runs.contains("1 ms") && runs.contains("evidence=0"), "{runs}");
        assert!(!runs.contains("ship the release") && !runs.contains("boom"), "{runs}");

        let refused = execute_headless(&harness.session, "/work accept 1")
            .await
            .expect("panel command")
            .expect_err("bare accept was removed");
        assert!(refused.contains("AcceptanceGate"), "{refused}");
        let verification = execute_headless(&harness.session, "/work verify 1")
            .await
            .expect("panel command")
            .expect("gate verdict");
        assert!(verification.contains("Work 1: rejected"), "{verification}");
        let overridden = harness
            .session
            .force_accept_work(WorkId(1), "manual review")
            .await
            .expect("audited user override via the legacy API");
        assert_eq!(overridden.state.as_str(), "user_accepted_unverified");

        let forked = execute_headless(&harness.session, "/work fork 1")
            .await
            .expect("panel command")
            .expect("fork");
        assert!(forked.contains("Forked work 1 -> 2"), "{forked}");
        let headers = harness.session.work_headers().await.expect("headers");
        let fork = headers
            .iter()
            .find(|header| header.work_id == WorkId(2))
            .expect("forked header");
        let original = headers
            .iter()
            .find(|header| header.work_id == WorkId(1))
            .expect("original header");
        assert_ne!(fork.work_uid, original.work_uid);
        assert_eq!(fork.forked_from.as_deref(), Some(original.work_uid.as_str()));
        assert_eq!(fork.runs.len(), 1, "fork copies the run snapshot");

        let closed = execute_headless(&harness.session, "/work close 1")
            .await
            .expect("panel command")
            .expect("close");
        assert_eq!(closed, "Work 1: closed");
        let archived = execute_headless(&harness.session, "/work archive 1")
            .await
            .expect("panel command")
            .expect("archive");
        assert_eq!(archived, "Work 1: archived");

        let usage = execute_headless(&harness.session, "/work create")
            .await
            .expect("panel command")
            .expect_err("missing objective must be a usage error");
        assert_eq!(usage, WORK_COMMAND_USAGE);

        harness.cleanup();
    })
    .await;
}
