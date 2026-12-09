//! VER-01 / VER-02：统一 Verification Gate 的负例与用户覆盖语义。
//!
//! 这些测试只证明机制行为（证据复核、冻结 criteria、workspace revision 绑定、
//! 用户覆盖审计）；真实模型任务质量由 `docs/.../product-e2e` 另行验证。

mod common;

use std::path::Path;

use common::*;
use kiana_config::settings::{ConfigPaths, SettingsManager};
use kiana_session::agent_definition::builtin_agent_definitions;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::subagent::WorkStore as _;
use kiana_session::subagent::result::sha256_json;
use kiana_session::subagent::work_store::WorkLifecycle;
use kiana_session::subagent::{
    IsolationMode, RunId, SubagentRuntimeOptions, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy,
    WorkApproval, WorkEvidence, WorkId, WorkMode, WorkRecord, WorkRecovery, WorkRequest,
    WorkResult, WorkTerminal, WorkUsage, WorkVerdict,
};

fn work_continuity(state_dir: &Path) -> ContinuityOptions {
    ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..ContinuityOptions::new(state_dir)
    }
}

fn request(work_id: WorkId, workdir: &Path) -> WorkRequest {
    WorkRequest {
        protocol: WORK_PROTOCOL_VERSION,
        work_id,
        run_id: RunId::new("run-verify"),
        plan_id: None,
        profile: "general-purpose".to_string(),
        prompt: "produce artifact".to_string(),
        mode: WorkMode::Task,
        approval: WorkApproval::Headless,
        recovery: WorkRecovery::Fail,
        acceptance_policy: WorkAcceptancePolicy::RequirePassed,
        acceptance_criteria: vec!["file:artifact.txt exists".to_string()],
        workdir: Some(workdir.display().to_string()),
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

fn success_result(request: &WorkRequest, evidence: Vec<WorkEvidence>) -> WorkResult {
    WorkResult {
        protocol: request.protocol,
        work_id: request.work_id,
        run_id: Some(request.run_id.clone()),
        terminal: WorkTerminal::Success { output: None },
        usage: WorkUsage::default(),
        acceptance: None,
        evidence,
        session_file: None,
        isolation: None,
        review_gate: None,
        started_at_ms: 1,
        finished_at_ms: 2,
    }
}

fn verified_evidence(path: &str) -> WorkEvidence {
    let arguments = serde_json::json!({ "path": path });
    let output = serde_json::json!("file contents");
    WorkEvidence {
        seq: 1,
        tool: "read".to_string(),
        tool_call_id: Some("call-1".to_string()),
        args_sha256: sha256_json(&arguments),
        output_sha256: sha256_json(&output),
        arguments: Some(arguments),
        output: Some(output),
        status: "succeeded".to_string(),
        host_builtin: Some(true),
        signed_receipt: None,
    }
}

fn init_git_repo(path: &Path, file: &str) {
    std::fs::write(path.join(file), "artifact").expect("artifact");
    let run = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(path)
            .args(args)
            .env("GIT_AUTHOR_NAME", "test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?} failed");
    };
    run(&["init", "-q"]);
    run(&["add", "."]);
    run(&["commit", "-q", "-m", "fixture"]);
}

async fn submitted_work(harness: &Harness, workdir: &Path, evidence: Vec<WorkEvidence>) -> WorkId {
    let header = harness
        .session
        .create_work(
            "produce artifact",
            vec!["file:artifact.txt exists".to_string()],
        )
        .await
        .expect("create work");
    let store = harness.session.durable_work_store().expect("store");
    let request = request(header.work_id, workdir);
    store
        .begin_run(WorkRecord::new(
            request.clone(),
            harness.session.session_id(),
            None,
            None,
            1,
        ))
        .await
        .expect("begin");
    store
        .finish(
            &harness.session.session_id(),
            &success_result(&request, evidence),
        )
        .await
        .expect("finish");
    header.work_id
}

#[tokio::test]
async fn a_success_claim_without_recheckable_evidence_stays_unverified() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let workdir = tempfile::tempdir().expect("workdir");
        init_git_repo(workdir.path(), "artifact.txt");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let work_id = submitted_work(&harness, workdir.path(), Vec::new()).await;

        let decision = harness.session.verify_work(work_id).await.expect("verify");
        assert_eq!(decision.verdict, WorkVerdict::Unverified, "{decision:?}");
        assert!(decision.evidence_verified == 0);
        let header = harness
            .session
            .work_headers()
            .await
            .expect("headers")
            .into_iter()
            .find(|header| header.work_id == work_id)
            .expect("header");
        assert_eq!(header.state, WorkLifecycle::Submitted);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn a_rechecked_success_claim_is_accepted_and_bound_to_the_git_revision() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let workdir = tempfile::tempdir().expect("workdir");
        init_git_repo(workdir.path(), "artifact.txt");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let work_id = submitted_work(
            &harness,
            workdir.path(),
            vec![verified_evidence("artifact.txt")],
        )
        .await;

        let decision = harness.session.verify_work(work_id).await.expect("verify");
        assert_eq!(decision.verdict, WorkVerdict::Accepted, "{decision:?}");
        assert!(
            decision
                .workspace_revision
                .as_deref()
                .is_some_and(|rev| rev.starts_with("git:"))
        );
        assert_eq!(decision.evidence_verified, 1);
        let header = harness
            .session
            .work_headers()
            .await
            .expect("headers")
            .into_iter()
            .find(|header| header.work_id == work_id)
            .expect("header");
        assert_eq!(header.state, WorkLifecycle::Accepted);
        // 审计条目必须存在，且绑定 verdict 与 revision。
        let audit = harness
            .session
            .session_manager()
            .get_entries()
            .into_iter()
            .find(|entry| {
                matches!(
                    entry,
                    kiana_session_core::session_manager::SessionEntry::Custom(custom)
                        if custom.custom_type == "kiana.work.verification"
                )
            })
            .expect("verification audit entry");
        let json = common::json_text(&audit).expect("audit json");
        assert!(json.contains("\"verdict\":\"accepted\""), "{json}");
        assert!(json.contains("\"workspaceRevision\":\"git:"), "{json}");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn persisted_agent_tool_result_verifies_in_worktree_with_capped_unrelated_output() {
    use kiana_agent_core::types::AgentToolResult;
    use kiana_ai::types::{TextContent, UserContentBlock};
    use kiana_session::subagent::isolation::IsolationBackend;
    use kiana_session::subagent::result::{
        EVIDENCE_RAW_CAP_BYTES, ReceiptAccumulator, ReceiptStatus, SubagentStreamChunk,
    };
    use kiana_session::subagent::work::WorkIsolation;
    use serde_json::json;

    run(async {
        let state = tempfile::tempdir().unwrap();
        let checkout = state.path().join("checkout");
        let worktree = state.path().join("isolated");
        std::fs::create_dir(&checkout).unwrap();
        init_git_repo(&checkout, "original.txt");
        assert!(std::process::Command::new("git")
            .arg("-C").arg(&checkout)
            .args(["worktree", "add", "-q", "--detach"])
            .arg(&worktree)
            .status().unwrap().success());
        std::fs::write(worktree.join("isolated.txt"), "written in worktree").unwrap();

        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        }).await;
        let criteria = vec!["file:isolated.txt exists".to_owned(), "tests_passed:cargo test".to_owned()];
        let created = harness.session.create_work("verify isolated output", criteria.clone()).await.unwrap();
        let mut request = request(created.work_id, &checkout);
        request.acceptance_criteria = criteria;
        let mut receipts = ReceiptAccumulator::new();
        for (id, command, text) in [
            ("tests", "cargo test", "running 1 test\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n".to_owned()),
            ("unrelated", "cargo metadata", "x".repeat(EVIDENCE_RAW_CAP_BYTES + 1)),
        ] {
            let result = AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent { text, ..Default::default() })],
                details: serde_json::Value::Null,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            };
            receipts.observe_tool_started_with_origin(id.into(), "bash".into(), &json!({"command": command}), true);
            receipts.observe(&SubagentStreamChunk::ToolCallFinished {
                tool_call_id: id.into(), output: json!(result), status: ReceiptStatus::Succeeded,
            });
        }
        let evidence: Vec<_> = receipts.receipts().iter().map(WorkEvidence::from).collect();
        assert!(evidence[0].output.is_some());
        assert!(evidence[1].output.is_none());

        let store = harness.session.durable_work_store().unwrap();
        let session_id = harness.session.session_id();
        store.begin_run(WorkRecord::new(request.clone(), &session_id, None, None, 1)).await.unwrap();
        let mut result = success_result(&request, evidence);
        result.isolation = Some(WorkIsolation {
            path: worktree.to_string_lossy().into_owned(),
            backend: IsolationBackend::GitWorktree,
            retained: true,
            retain_error: None,
            delta: None,
            delta_error: None,
        });
        store.finish(&session_id, &result).await.unwrap();

        let decision = harness.session.verify_work(created.work_id).await.unwrap();
        assert_eq!(decision.verdict, WorkVerdict::Accepted, "{decision:?}");
        assert_eq!(decision.evidence_verified, 1);
        assert_eq!(decision.evidence_unverifiable, 1);
        assert!(decision.workspace_revision.unwrap().ends_with("+dirty"));
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn modified_signed_receipts_are_rejected_even_when_the_raw_digests_match() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let workdir = tempfile::tempdir().expect("workdir");
        init_git_repo(workdir.path(), "artifact.txt");
        let agent_dir = state.path().join("agent");
        let paths = ConfigPaths {
            system_dir: state.path().join("system"),
            managed_settings: state.path().join("managed.json"),
            enterprise_settings: state.path().join("enterprise.json"),
            user_settings: agent_dir.join("settings.json"),
        };
        let settings = SettingsManager::create_with_config_paths(
            workdir.path().to_str().unwrap(),
            agent_dir.to_str().unwrap(),
            Default::default(),
            &paths,
        );
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(workdir),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;
        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.name == "general-purpose")
            .unwrap();
        let runtime = harness
            .session
            .prepare_subagent(
                definition,
                SubagentRuntimeOptions {
                    isolation: Some(IsolationMode::Shared),
                    ..Default::default()
                },
            )
            .unwrap();
        runtime
            .dispatch_tool(
                "read-1",
                "read",
                serde_json::json!({"path": "artifact.txt"}),
            )
            .await
            .unwrap();
        let mut evidence = WorkEvidence::from(&runtime.receipts()[0]);
        let signed = evidence
            .signed_receipt
            .as_ref()
            .expect("dispatch signature");
        assert_eq!(signed.receipt_id, "read-1");

        let cwd = harness.temp_dir.path();
        let work_id = submitted_work(&harness, cwd, vec![evidence.clone()]).await;
        let decision = harness.session.verify_work(work_id).await.unwrap();
        assert_eq!(decision.verdict, WorkVerdict::Accepted, "{decision:?}");

        let rewritten_output = serde_json::json!("forged content");
        evidence.output_sha256 = sha256_json(&rewritten_output);
        evidence.output = Some(rewritten_output);
        let work_id = submitted_work(&harness, cwd, vec![evidence]).await;
        let decision = harness.session.verify_work(work_id).await.unwrap();
        assert_eq!(decision.verdict, WorkVerdict::Rejected, "{decision:?}");
        assert_eq!(decision.evidence_mismatches, 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn a_failed_run_cannot_be_accepted() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let workdir = tempfile::tempdir().expect("workdir");
        init_git_repo(workdir.path(), "artifact.txt");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let header = harness
            .session
            .create_work(
                "produce artifact",
                vec!["file:artifact.txt exists".to_string()],
            )
            .await
            .expect("create");
        let request = request(header.work_id, workdir.path());
        let store = harness.session.durable_work_store().expect("store");
        store
            .begin_run(WorkRecord::new(
                request.clone(),
                harness.session.session_id(),
                None,
                None,
                1,
            ))
            .await
            .expect("begin");
        store
            .finish(
                &harness.session.session_id(),
                &WorkResult::failure(&request, "tests failed", 1, 2),
            )
            .await
            .expect("finish");

        let decision = harness
            .session
            .verify_work(header.work_id)
            .await
            .expect("verify");
        assert_eq!(decision.verdict, WorkVerdict::Rejected, "{decision:?}");
        let header = harness
            .session
            .work_headers()
            .await
            .expect("headers")
            .into_iter()
            .find(|header| header.work_id == decision.work_id)
            .expect("header");
        assert_eq!(header.state, WorkLifecycle::Rejected);
        // 裸 accept 不能把这个 Work 变成 Accepted。
        assert!(
            harness
                .session
                .finish_work_verification(decision.work_id, true)
                .await
                .is_err()
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn a_user_override_is_recorded_as_unverified_not_accepted() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let workdir = tempfile::tempdir().expect("workdir");
        init_git_repo(workdir.path(), "artifact.txt");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let work_id = submitted_work(&harness, workdir.path(), Vec::new()).await;

        let header = harness
            .session
            .force_accept_work(work_id, "user inspected the artifact manually")
            .await
            .expect("force accept");
        assert_eq!(header.state, WorkLifecycle::UserAcceptedUnverified);
        assert_ne!(header.state, WorkLifecycle::Accepted);
        let audit = harness
            .session
            .session_manager()
            .get_entries()
            .into_iter()
            .find(|entry| {
                matches!(
                    entry,
                    kiana_session_core::session_manager::SessionEntry::Custom(custom)
                        if custom.custom_type == "kiana.work.user_acceptance"
                )
            })
            .expect("user acceptance audit entry");
        let json = common::json_text(&audit).expect("audit json");
        assert!(json.contains("user_accepted_unverified"), "{json}");
        assert!(
            json.contains("user inspected the artifact manually"),
            "{json}"
        );
        harness.cleanup();
    })
    .await;
}
