//! VER-01 / VER-02：统一 Verification Gate 的负例与用户覆盖语义。
//!
//! 这些测试只证明机制行为（证据复核、冻结 criteria、workspace revision 绑定、
//! 用户覆盖审计）；真实模型任务质量由 `docs/.../product-e2e` 另行验证。

use crate::common;
use crate::large_stack;
#[path = "verify_gate/protection.rs"]
mod protection;
#[path = "verify_gate/skills.rs"]
mod skills;

use std::path::Path;

use common::*;
use kiana_config::settings::{ConfigPaths, SettingsManager};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::receipt::{ReceiptContext, ReceiptSigner, WorkReceiptScope};
use kiana_session::subagent::WorkStore as _;
use kiana_session::subagent::result::sha256_json;
use kiana_session::subagent::work_store::WorkLifecycle;
use kiana_session::subagent::{
    RunId, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval, WorkEvidence, WorkId,
    WorkMode, WorkRecord, WorkRecovery, WorkRequest, WorkResult, WorkTerminal, WorkUsage,
    WorkVerdict,
};

fn work_continuity(state_dir: &Path) -> ContinuityOptions {
    ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..ContinuityOptions::new(state_dir)
    }
}

fn work_settings(state: &Path, cwd: &Path) -> SettingsManager {
    let agent_dir = state.join("agent");
    SettingsManager::create_with_config_paths(
        &cwd.to_string_lossy(),
        &agent_dir.to_string_lossy(),
        Default::default(),
        &ConfigPaths {
            system_dir: state.join("system"),
            managed_settings: state.join("managed.json"),
            enterprise_settings: state.join("enterprise.json"),
            user_settings: agent_dir.join("settings.json"),
        },
    )
}

fn request(work_id: WorkId, workdir: &Path) -> WorkRequest {
    WorkRequest {
        protocol: WORK_PROTOCOL_VERSION,
        work_id,
        run_id: RunId::new(format!("run-verify-{}", work_id.0)),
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
        receipt_scopes: Vec::new(),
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
        args_artifact: None,
        output_artifact: None,
        status: "succeeded".to_string(),
        failure_stage: None,
        host_builtin: Some(true),
        signed_receipt: None,
    }
}

fn sign_result(harness: &Harness, result: &mut WorkResult, uid: &str, workdir: &Path) {
    let Some(last_seq) = result.evidence.last().map(|receipt| receipt.seq) else {
        return;
    };
    let signer = ReceiptSigner::load_or_create(&harness.settings_manager.agent_dir())
        .expect("receipt signer");
    let mut context = ReceiptContext::for_session(&harness.session.session_id(), "child", workdir);
    context.bind_work(
        uid,
        result.work_id.0,
        &result.run_id.as_ref().expect("run").0,
    );
    for evidence in &mut result.evidence {
        evidence.signed_receipt = Some(signer.sign(&evidence.binding(&context)));
    }
    result.receipt_scopes.push(WorkReceiptScope {
        first_seq: 1,
        last_seq,
        context,
    });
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
    let mut run = WorkRecord::new(request.clone(), harness.session.session_id(), None, None, 1);
    run.worker_session_ids = vec!["child".into()];
    store.begin_run(run).await.expect("begin");
    let mut result = success_result(&request, evidence);
    sign_result(harness, &mut result, &header.work_uid, workdir);
    store
        .finish(&harness.session.session_id(), &result)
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
            settings_manager: Some(work_settings(state.path(), workdir.path())),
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
    use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message};
    use kiana_ai::types::{TextContent, UserContentBlock};
    use kiana_memory::{MemoryConfig, MemoryScope, MemoryStore, ScopePaths};
    use kiana_session::agent_session::PromptOptions;
    use kiana_session::subagent::isolation::IsolationBackend;
    use kiana_session::subagent::result::{
        EVIDENCE_RAW_CAP_BYTES, ReceiptAccumulator, ReceiptStatus, SubagentStreamChunk,
    };
    use kiana_session::subagent::work::WorkIsolation;
    use kiana_session::{memory_wiring::MemoryWiringOptions, panel_commands::execute_work};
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

        let memory = ScopePaths::at_root(MemoryScope::Project, state.path().join("project-memory"));
        let harness = create_harness(HarnessOptions {
            memory: Some(MemoryWiringOptions {
                enabled: true,
                root: Some(memory.root.clone()),
                ..Default::default()
            }),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            settings_manager: Some(work_settings(state.path(), &checkout)),
            ..Default::default()
        }).await;
        harness.session.settings_manager().set_project_trusted(true);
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
        sign_result(&harness, &mut result, &created.work_uid, &worktree);
        store.finish(&session_id, &result).await.unwrap();

        let decision = harness.session.verify_work(created.work_id).await.unwrap();
        assert_eq!(decision.verdict, WorkVerdict::Accepted, "{decision:?}");
        assert_eq!(decision.evidence_verified, 1);
        assert_eq!(decision.evidence_unverifiable, 1);
        let revision = decision.workspace_revision.unwrap();
        assert!(revision.contains("+dirty:"));
        assert_eq!(Some(revision.clone()), kiana_session::receipt::workspace_fingerprint(&worktree));
        std::fs::write(worktree.join("isolated.txt"), "different dirty bytes").unwrap();
        assert_ne!(Some(revision), kiana_session::receipt::workspace_fingerprint(&worktree));
        std::fs::write(worktree.join("isolated.txt"), "written in worktree").unwrap();
        let engine = harness.session.work_engine();
        engine.focus(created.work_id).await.unwrap();
        let header = engine.status(created.work_id).await.unwrap();
        assert_eq!(header.control.candidates.len(),1);
        let candidate = header.control.candidates.values().next().unwrap();
        let id = &candidate.candidate_id;
        assert!(candidate.summary_ref.ends_with("cargo test"));
        let review = execute_work(&harness.session, "memory").await.unwrap();
        assert!(review.contains(id));
        assert!(!review.contains("metadata"));
        let store = MemoryStore::open(memory,MemoryConfig::default()).unwrap();
        assert!(store.list_entries().unwrap().is_empty());
        assert!(execute_work(&harness.session,&format!("memory approve {id}")).await.is_err());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        harness.set_responses((0..16).map(|_| {
            let seen = seen.clone();
            FauxResponseStep::message_factory(move |input| {
                let seen = seen.clone();
                async move {
                    let request = common::json_text(&input.context).unwrap_or_default();
                    seen.lock().unwrap().push(request);
                    faux_assistant_message("ok", Default::default())
                }
            })
        }).collect());
        let check_request = |prompt: &str, expected: bool| {
            let requests = seen.lock().unwrap();
            let request = requests.iter().rev().find(|request| request.contains(prompt) && request.contains("Work Mode (Master PM)")).expect("PM request");
            assert_eq!(request.contains("reviewed_project_checks"), expected, "{prompt}");
            if expected {
                assert!(request.contains("cargo test"));
                assert!(!request.contains("running 1 test"));
            }
        };
        engine.open_pm_home().unwrap();
        harness.session.prompt("check before review".into(), PromptOptions::default()).await.unwrap();
        check_request("check before review", false);
        engine.focus(created.work_id).await.unwrap();
        let confirmed = format!("memory approve {id} confirm");
        execute_work(&harness.session,&confirmed).await.unwrap();
        assert!(execute_work(&harness.session,&confirmed).await.is_err());
        let learned = store.list_entries().unwrap();
        assert_eq!(learned.len(),1);
        assert!(learned[0].body.contains("cargo test"));
        assert!(!learned[0].body.contains("running 1 test"));
        assert!(!learned[0].body.contains("metadata"));
        engine.open_pm_home().unwrap();
        harness.session.prompt("check after review".into(), PromptOptions::default()).await.unwrap();
        check_request("check after review", true);
        harness.session.settings_manager().set_project_trusted(false);
        harness.session.prompt("check after revoking trust".into(), PromptOptions::default()).await.unwrap();
        check_request("check after revoking trust", false);
        harness.session.settings_manager().set_project_trusted(true);
        kiana_memory::MemoryService::trusted(store).forget(&learned[0].id, "removed by reviewer", 1, kiana_memory::WriteSource::Approval).unwrap();
        harness.session.prompt("check after forgetting".into(), PromptOptions::default()).await.unwrap();
        check_request("check after forgetting", false);
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn modified_signed_receipts_are_rejected_even_when_the_raw_digests_match() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let workdir = tempfile::tempdir().expect("workdir");
        init_git_repo(workdir.path(), "artifact.txt");
        let harness = create_harness(HarnessOptions {
            settings_manager: Some(work_settings(state.path(), workdir.path())),
            temp_dir: Some(workdir),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let cwd = harness.temp_dir.path();
        let created = harness
            .session
            .create_work("inspect artifact", vec!["file:artifact.txt exists".into()])
            .await
            .unwrap();
        let request = request(created.work_id, cwd);
        let store = harness.session.durable_work_store().unwrap();
        let session_id = harness.session.session_id();
        store
            .begin_run(WorkRecord::new(request.clone(), &session_id, None, None, 1))
            .await
            .unwrap();
        let mut result = success_result(&request, vec![verified_evidence("artifact.txt")]);
        sign_result(&harness, &mut result, &created.work_uid, cwd);
        let rewritten_output = serde_json::json!("forged content");
        result.evidence[0].output_sha256 = sha256_json(&rewritten_output);
        result.evidence[0].output = Some(rewritten_output);
        store.finish(&session_id, &result).await.unwrap();
        let decision = harness.session.verify_work(created.work_id).await.unwrap();
        assert_eq!(decision.verdict, WorkVerdict::Rejected, "{decision:?}");
        assert_eq!(decision.evidence_mismatches, 1);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn receipts_cannot_be_replayed_across_work_repository_and_session() {
    use kiana_session::subagent::WorkState;
    use kiana_session::work_ops::{CheckWorkOutcome, verify_work_header};

    run(async {
        let state = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        init_git_repo(checkout.path(), "artifact.txt");
        init_git_repo(other.path(), "artifact.txt");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            settings_manager: Some(work_settings(state.path(), checkout.path())),
            ..Default::default()
        })
        .await;
        let work_id = submitted_work(
            &harness,
            checkout.path(),
            vec![verified_evidence("artifact.txt")],
        )
        .await;
        let store = harness.session.durable_work_store().unwrap();
        let session_id = harness.session.session_id();
        let header = store
            .load_work(&session_id, work_id)
            .await
            .unwrap()
            .unwrap();
        let agent_dir = harness.settings_manager.agent_dir();
        let check = |header, cwd| verify_work_header(header, Some(cwd), None, &agent_dir, true);
        assert_eq!(
            check(&header, checkout.path()).status,
            CheckWorkOutcome::Pass
        );
        assert_eq!(check(&header, other.path()).status, CheckWorkOutcome::Fail);

        let mut other_work = header.clone();
        other_work.work_uid = "different-work-uid".into();
        assert_eq!(
            check(&other_work, checkout.path()).status,
            CheckWorkOutcome::Fail
        );

        let mut other_session = header.clone();
        let run = other_session.runs.values_mut().next().unwrap();
        run.parent_session_id = "different-parent".into();
        assert_eq!(
            check(&other_session, checkout.path()).status,
            CheckWorkOutcome::Fail
        );

        let mut other_child = header.clone();
        let run = other_child.runs.values_mut().next().unwrap();
        let WorkState::Terminal { result, .. } = &mut run.state else {
            panic!("terminal run")
        };
        let context = &mut result.receipt_scopes[0].context;
        context.child_session_id = "different-child".into();
        let signer = ReceiptSigner::load_or_create(&agent_dir).unwrap();
        let item = &mut result.evidence[0];
        item.signed_receipt = Some(signer.sign(&item.binding(context)));
        assert!(
            kiana_session::subagent::verify::verify_work_at_agent_dir(result, &agent_dir).verified
        );
        assert_eq!(
            check(&other_child, checkout.path()).status,
            CheckWorkOutcome::Fail
        );

        let missing_checkout = state.path().join("missing-checkout");
        let report = check(&header, &missing_checkout);
        assert_eq!(
            report.evidence.unwrap().evidence[0].detail,
            "Work receipt workspace is unavailable"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn authenticated_failure_supersedes_a_pass_when_its_output_exceeds_the_cap() {
    use kiana_session::subagent::result::{
        EVIDENCE_RAW_CAP_BYTES, ReceiptAccumulator, ReceiptStatus, SubagentStreamChunk,
    };
    use kiana_session::work_ops::{CheckWorkOutcome, verify_work_header};
    use serde_json::json;

    run(async {
        let state = tempfile::tempdir().unwrap();
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(state.path())),
            settings_manager: Some(work_settings(state.path(), state.path())),
            ..Default::default()
        })
        .await;
        let criteria = vec!["tests_passed:cargo test".to_owned()];
        let created = harness
            .session
            .create_work("run tests", criteria.clone())
            .await
            .unwrap();
        let cwd = harness.temp_dir.path();
        init_git_repo(cwd, "artifact.txt");
        let mut request = request(created.work_id, cwd);
        request.acceptance_criteria = criteria;
        let store = harness.session.durable_work_store().unwrap();
        let session_id = harness.session.session_id();
        store
            .begin_run(WorkRecord::new(request.clone(), &session_id, None, None, 1))
            .await
            .unwrap();
        let mut receipts = ReceiptAccumulator::new();
        for (id, output, status) in [
            (
                "pass",
                "test result: ok. 1 passed; 0 failed".to_owned(),
                ReceiptStatus::Succeeded,
            ),
            (
                "fail",
                "x".repeat(EVIDENCE_RAW_CAP_BYTES + 1),
                ReceiptStatus::Failed,
            ),
        ] {
            receipts.observe_tool_started_with_origin(
                id.into(),
                "bash".into(),
                &json!({"command": "cargo test"}),
                true,
            );
            receipts.observe(&SubagentStreamChunk::ToolCallFinished {
                tool_call_id: id.into(),
                output: json!(output),
                status,
            });
        }
        let mut result = success_result(
            &request,
            receipts.receipts().iter().map(WorkEvidence::from).collect(),
        );
        assert!(result.evidence[1].output.is_none());
        sign_result(&harness, &mut result, &created.work_uid, cwd);
        store.finish(&session_id, &result).await.unwrap();

        let header = store
            .load_work(&session_id, created.work_id)
            .await
            .unwrap()
            .unwrap();
        let proof = verify_work_header(
            &header,
            Some(cwd),
            None,
            &harness.settings_manager.agent_dir(),
            true,
        );
        assert_eq!(proof.status, CheckWorkOutcome::Fail);
        assert_eq!(proof.criteria[0].code, "recorded_tests_failed");
        assert!(proof.criteria[0].detail.contains("status=failed"));
        assert_eq!(proof.evidence.unwrap().unverifiable, 1);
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

#[tokio::test]
async fn only_tests_on_the_final_authenticated_checkout_prove_acceptance() {
    use kiana_session::subagent::result::{ReceiptAccumulator, ReceiptStatus};
    use kiana_session::work_ops::{CheckWorkOutcome, verify_work_header};
    use serde_json::json;

    run(async {
        let state = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        let cwd = checkout.path();
        init_git_repo(cwd, "artifact.txt");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(state.path())),
            settings_manager: Some(work_settings(state.path(), cwd)),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        let session_id = session.session_id();
        let criteria = vec![
            "tests_passed:cargo test -p alpha".into(),
            "tests_passed:cargo test -p beta".into(),
        ];
        let created = session
            .create_work("verify both packages", criteria.clone())
            .await
            .unwrap();
        let mut req = request(created.work_id, cwd);
        req.acceptance_criteria = criteria;
        let store = session.durable_work_store().unwrap();
        let mut record = WorkRecord::new(req.clone(), &session_id, None, None, 1);
        record.worker_session_ids = vec!["child".into()];
        store.begin_run(record).await.unwrap();
        let agent_dir = harness.settings_manager.agent_dir();
        let signer = ReceiptSigner::load_or_create(&agent_dir).unwrap();
        let mut accumulator = ReceiptAccumulator::new();
        let mut scopes = Vec::new();
        for (seq, package) in [(1, "old"), (2, "alpha"), (3, "beta")] {
            if seq == 2 {
                std::fs::write(cwd.join("artifact.txt"), "new").unwrap();
            }
            let mut context = ReceiptContext::for_session(&session_id, "child", cwd);
            context.bind_work(&created.work_uid, created.work_id.0, &req.run_id.0);
            context
                .workspace_revision_before
                .clone_from(&context.workspace_revision);
            let id = format!("call-{seq}");
            accumulator.observe_tool_started_with_origin(
                id.clone(),
                "bash".into(),
                &json!({"command":format!("cargo test -p {package}")}),
                true,
            );
            accumulator.finish_tool(
                &id,
                &json!("test result: ok. 1 passed; 0 failed"),
                ReceiptStatus::Succeeded,
                None,
                Some((&signer, &context)),
            );
            scopes.push(WorkReceiptScope {
                first_seq: seq,
                last_seq: seq,
                context,
            });
        }
        let mut result = success_result(
            &req,
            accumulator
                .receipts()
                .iter()
                .map(WorkEvidence::from)
                .collect(),
        );
        result.receipt_scopes = scopes;
        store.finish(&session_id, &result).await.unwrap();
        let mut header = store
            .load_work(&session_id, created.work_id)
            .await
            .unwrap()
            .unwrap();
        let check = |header: &kiana_session::subagent::work_store::WorkHeader| {
            verify_work_header(header, Some(cwd), None, &agent_dir, true)
        };
        let report = check(&header);
        assert_eq!(report.status, CheckWorkOutcome::Pass, "{report:?}");
        let proof = report.evidence.unwrap();
        assert_eq!(proof.unverifiable, 1);
        assert_eq!(proof.mismatches, 0);
        header
            .acceptance_criteria
            .push("tests_passed:cargo test -p old".into());
        assert_ne!(check(&header).status, CheckWorkOutcome::Pass);
        header.acceptance_criteria.pop();
        std::fs::write(cwd.join("artifact.txt"), "edited after test").unwrap();
        assert_eq!(check(&header).status, CheckWorkOutcome::Fail);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn unknown_workspace_revision_on_both_sides_is_not_proof() {
    run(async {
        let state = tempfile::tempdir().unwrap();
        let checkout = tempfile::tempdir().unwrap();
        std::fs::write(checkout.path().join("artifact.txt"), "artifact").unwrap();
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(state.path())),
            settings_manager: Some(work_settings(state.path(), checkout.path())),
            ..Default::default()
        })
        .await;
        let work = submitted_work(
            &harness,
            checkout.path(),
            vec![verified_evidence("artifact.txt")],
        )
        .await;
        let decision = harness.session.verify_work(work).await.unwrap();
        assert_eq!(decision.verdict, WorkVerdict::Unverified);
        assert_eq!(decision.evidence_verified, 0);
        harness.cleanup();
    })
    .await;
}
