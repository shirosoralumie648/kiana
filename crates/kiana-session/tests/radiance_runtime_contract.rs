//! Radiance Phase 4 & 6B shared runtime contract integration tests:
//! 1. Oversized (> 16 KiB) test output spilled to `ArtifactStore`, hashed, redacted, and verified as `Passed`.
//! 2. Dirty working-tree mutation after tool execution invalidating prior receipt/evidence as stale.
//! 3. `GoalContract` creation & persistence through `WorkEngine::create` / `create_with_contract`.
//! 4. `FleetEvent` & `WorkflowEvent` live push delivery without polling + in-process `WorkEngine` live ops.
//! 5. Nullable host-issued `ExecutionIdentity`, canonical `kiana-json` 7 projections, and v3 verified acceptance.

use crate::common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use kiana_agent_core::types::AgentToolResult;
use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message};
use kiana_ai::types::{TextContent, UserContentBlock};
use kiana_config::settings::{ConfigPaths, SettingsManager};
use kiana_core::artifact_store::ARTIFACT_SCHEME;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::fleet::{
    AgentStatus, CancelPolicy, FleetEvent, MessageKind, SpawnRequest, TaskSpec,
};
use kiana_session::projections::{
    AcceptanceProjection, ActivityExecCell, ActivityProjection, AttributedHunk, CacheLedgerView,
    CacheMissCountView, ChangedFileEntry, ChangesProjection, ClientOperatingMode,
    ContextBucketView, ContextItemView, ContextProjection, EventDurability, ExecutionIdentity,
    FileChangeKind, FileTouchKind, FleetProjection, ProjectionEnvelope, PulseStatus, RelationEdge,
    RelationKind, RelationNode, RelationNodeKind, RelationNodeRef, RelationSource,
    RelationsProjection, SystemPromptLayerView, TimelineEntryKind, TimelineEntryView,
    TimelineEvidenceLink, TimelineProjection, to_canonical_json,
};
use kiana_session::receipt::{
    ReceiptContext, ReceiptSigner, WorkReceiptScope, workspace_fingerprint,
};
use kiana_session::subagent::result::{
    EVIDENCE_RAW_CAP_BYTES, ReceiptAccumulator, ReceiptStatus, SubagentStreamChunk, sha256_json,
};
use kiana_session::subagent::{
    IsolationMode, RunId, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval, WorkEvidence,
    WorkId, WorkMode, WorkRecord, WorkRecovery, WorkRequest, WorkResult, WorkStore as _,
    WorkTerminal, WorkUsage, WorkVerdict,
};
use kiana_session::work_d0::ledger::{
    DurableWorkLedgerV3, LedgerChange, LedgerRequest, RunTerminalOutcome, RunTerminalProjection,
    WorkLifecycleV3,
};
use kiana_session::work_d0::types::{
    CandidateRevision, ConversationId, Digest, EvidenceRef, IntentRevision, WorkRevision, WorkUid,
};
use kiana_session::work_d0::verification::{
    VERIFICATION_SCHEMA_VERSION, VerificationOutcome, VerificationRecord,
};
use kiana_session::work_engine::{FleetTaskMutation, OrchestrationEvent, project_record_receipts};
use kiana_session::work_ops::{CheckWorkOutcome, CheckWorkReport};
use kiana_session::workflow::{
    GateDecision, GraphEdit, WorkflowDefinition, WorkflowEvent, WorkflowStatus,
};
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;
use tokio::sync::Notify;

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

fn init_git_repo(path: &Path, file: &str, content: &str) {
    std::fs::write(path.join(file), content).expect("write fixture file");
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

fn make_request(
    work_id: WorkId,
    run_id: &str,
    workdir: &Path,
    criteria: Vec<String>,
) -> WorkRequest {
    WorkRequest {
        protocol: WORK_PROTOCOL_VERSION,
        work_id,
        run_id: RunId::new(run_id),
        plan_id: None,
        profile: "general-purpose".to_string(),
        prompt: "verify radiance contract".to_string(),
        mode: WorkMode::Task,
        approval: WorkApproval::Headless,
        recovery: WorkRecovery::Fail,
        acceptance_policy: WorkAcceptancePolicy::RequirePassed,
        acceptance_criteria: criteria,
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
        execution: None,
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
        started_at_ms: 10,
        finished_at_ms: 20,
    }
}

fn sign_result(
    agent_dir: &Path,
    parent_session_id: &str,
    result: &mut WorkResult,
    uid: &str,
    workdir: &Path,
) {
    let Some(last_seq) = result.evidence.last().map(|item| item.seq) else {
        return;
    };
    let signer = ReceiptSigner::load_or_create(agent_dir).expect("receipt signer");
    let mut context = ReceiptContext::for_session(parent_session_id, "child", workdir);
    context.bind_work(
        uid,
        result.work_id.0,
        &result.run_id.as_ref().expect("run_id").0,
    );
    for item in &mut result.evidence {
        item.signed_receipt = Some(signer.sign(&item.binding(&context)));
    }
    result.receipt_scopes.push(WorkReceiptScope {
        first_seq: 1,
        last_seq,
        context,
    });
}

#[tokio::test]
async fn oversized_test_output_spills_to_artifact_store_and_verifies_passed() {
    common::run(async {
        let state = tempfile::tempdir().expect("state dir");
        let workdir = tempfile::tempdir().expect("workdir");
        let sessions_dir = state.path().join("sessions");
        std::fs::create_dir_all(&sessions_dir).expect("sessions dir");
        init_git_repo(workdir.path(), "lib.rs", "pub fn ok() -> bool { true }\n");

        let persisted_session = SessionManager::create(
            &workdir.path().to_string_lossy(),
            Some(&sessions_dir.to_string_lossy()),
            None,
        )
        .expect("persisted session manager");
        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            settings_manager: Some(work_settings(state.path(), workdir.path())),
            session_manager: Some(persisted_session),
            ..Default::default()
        })
        .await;

        let artifact_store = harness
            .session
            .artifact_store()
            .expect("persisted session must expose ArtifactStore");
        let criteria = vec!["tests_passed:cargo test".to_owned()];
        let header = harness
            .session
            .create_work("Run full test suite with large output", criteria.clone())
            .await
            .expect("create work");

        // Construct > 16 KiB test output containing a secret token to prove redaction + verification.
        let mut oversized_text = String::with_capacity(20 * 1024);
        oversized_text.push_str("running 4 tests\n");
        for idx in 0..250 {
            oversized_text.push_str(&format!(
                "test suite::case_{idx:03} ... ok (verbose diagnostic padding line for artifact spill)\n"
            ));
        }
        oversized_text.push_str("leaked token sk-abcdefghijklmnop123456 should be redacted\n");
        oversized_text.push_str(
            "test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s\n",
        );
        assert!(
            oversized_text.len() > 16 * 1024,
            "fixture must exceed 16 KiB"
        );
        let tool_result = AgentToolResult {
            content: vec![UserContentBlock::Text(TextContent {
                text: oversized_text,
                ..Default::default()
            })],
            details: serde_json::Value::Null,
            structured_content: None,
            usage: None,
            is_error: None,
            terminate: None,
        };
        let args = json!({"command": "cargo test"});
        let output_value = json!(tool_result);
        assert!(kiana_json::js_object::stringify(&output_value).len() > EVIDENCE_RAW_CAP_BYTES);

        let mut receipts = ReceiptAccumulator::new().with_artifact_store(Arc::clone(&artifact_store));
        receipts.observe_tool_started_with_origin(
            "call-big-test".into(),
            "bash".into(),
            &args,
            true,
        );
        receipts.finish_tool(
            "call-big-test",
            &output_value,
            ReceiptStatus::Succeeded,
            None,
            None,
        );
        let spilled = &receipts.receipts()[0];
        assert!(spilled.output.is_none(), "oversized output must not inline");
        let artifact = spilled
            .output_artifact
            .as_ref()
            .expect("oversized output must spill to ArtifactStore");
        assert!(artifact.uri.starts_with(ARTIFACT_SCHEME));
        assert!(artifact.byte_len > 16 * 1024);
        assert!(artifact.redacted, "embedded secret must be redacted on disk");
        assert_eq!(artifact.trust_label, "host_builtin");
        assert_eq!(
            artifact.source_tool_call_id.as_deref(),
            Some("call-big-test")
        );
        let stored_id = artifact.uri.strip_prefix(ARTIFACT_SCHEME).unwrap();
        let disk_text = artifact_store.read(stored_id).expect("read artifact");
        assert!(
            !disk_text.contains("sk-abcdefghijklmnop123456"),
            "secret must never reach disk"
        );

        let evidence: Vec<WorkEvidence> = receipts.receipts().iter().map(WorkEvidence::from).collect();
        let store = harness.session.durable_work_store().expect("work store");
        let session_id = harness.session.session_id();
        let req = make_request(header.work_id, "run-oversized", workdir.path(), criteria);
        let mut run = WorkRecord::new(req.clone(), &session_id, None, None, 1);
        run.worker_session_ids = vec!["child".into()];
        store.begin_run(run).await.expect("begin run");
        let mut result = success_result(&req, evidence);
        sign_result(
            &harness.settings_manager.agent_dir(),
            &session_id,
            &mut result,
            &header.work_uid,
            workdir.path(),
        );
        store.finish(&session_id, &result).await.expect("finish run");

        // Verify through unified Verification Gate: must Pass/Accept, NOT Unverifiable!
        let decision = harness
            .session
            .verify_work(header.work_id)
            .await
            .expect("verify work");
        assert_eq!(
            decision.verdict,
            WorkVerdict::Accepted,
            "artifact-backed oversized test output must verify as Accepted: {decision:?}"
        );
        assert_eq!(decision.evidence_verified, 1);
        assert_eq!(decision.evidence_unverifiable, 0);
        assert_eq!(decision.evidence_mismatches, 0);

        // Receipts projection and AcceptanceProjection must both surface the artifact ref.
        let reloaded = store
            .load_work(&session_id, header.work_id)
            .await
            .expect("load work")
            .expect("header");
        let projected_receipts = project_record_receipts(None, Some(&reloaded), &reloaded.objective);
        assert_eq!(projected_receipts.len(), 1);
        assert_eq!(projected_receipts[0].artifact_refs, vec![artifact.uri.clone()]);

        let acceptance = harness
            .session
            .work_engine()
            .acceptance_projection(&WorkUid(header.work_uid.clone()), Some("space-1"))
            .await
            .expect("acceptance projection");
        assert_eq!(acceptance.receipt_layer.artifact_backed_receipts, 1);
        assert_eq!(
            acceptance.evidence_rows[0]
                .output_artifact
                .as_ref()
                .map(|a| a.uri.as_str()),
            Some(artifact.uri.as_str())
        );

        // Ephemeral guarantee: without an ArtifactStore, oversized output drops cleanly with zero disk writes.
        let mut ephemeral_receipts = ReceiptAccumulator::new();
        ephemeral_receipts.observe(&SubagentStreamChunk::ToolCallStarted {
            tool_call_id: "call-ephemeral".into(),
            tool: "bash".into(),
            arguments: args,
        });
        ephemeral_receipts.observe(&SubagentStreamChunk::ToolCallFinished {
            tool_call_id: "call-ephemeral".into(),
            output: output_value,
            status: ReceiptStatus::Succeeded,
        });
        assert!(ephemeral_receipts.receipts()[0].output.is_none());
        assert!(ephemeral_receipts.receipts()[0].output_artifact.is_none());

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn dirty_working_tree_mutation_after_tool_execution_invalidates_receipt_as_stale() {
    common::run(async {
        let state = tempfile::tempdir().expect("state");
        let workdir = tempfile::tempdir().expect("workdir");
        init_git_repo(workdir.path(), "artifact.txt", "version-1\n");

        let clean_fp = workspace_fingerprint(workdir.path()).expect("clean fingerprint");
        assert!(clean_fp.starts_with("git:"));
        assert!(!clean_fp.contains("+dirty:"));

        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            settings_manager: Some(work_settings(state.path(), workdir.path())),
            ..Default::default()
        })
        .await;
        let criteria = vec!["file:artifact.txt exists".to_owned()];
        let created = harness
            .session
            .create_work("Verify staleness on dirty edit", criteria.clone())
            .await
            .expect("create work");
        let store = harness.session.durable_work_store().expect("store");
        let session_id = harness.session.session_id();
        let req = make_request(
            created.work_id,
            "run-stale-1",
            workdir.path(),
            criteria.clone(),
        );
        let mut run = WorkRecord::new(req.clone(), &session_id, None, None, 1);
        run.worker_session_ids = vec!["child".into()];
        store.begin_run(run).await.expect("begin run");

        let arguments = json!({"path": "artifact.txt"});
        let output = json!("version-1\n");
        let evidence = vec![WorkEvidence {
            seq: 1,
            tool: "read".into(),
            tool_call_id: Some("call-read-1".into()),
            args_sha256: sha256_json(&arguments),
            output_sha256: sha256_json(&output),
            arguments: Some(arguments.clone()),
            output: Some(output.clone()),
            args_artifact: None,
            output_artifact: None,
            status: "succeeded".into(),
            failure_stage: None,
            host_builtin: Some(true),
            signed_receipt: None,
        }];
        let mut result = success_result(&req, evidence);
        sign_result(
            &harness.settings_manager.agent_dir(),
            &session_id,
            &mut result,
            &created.work_uid,
            workdir.path(),
        );
        assert_eq!(
            result.receipt_scopes[0]
                .context
                .workspace_revision
                .as_deref(),
            Some(clean_fp.as_str())
        );
        store.finish(&session_id, &result).await.expect("finish");

        // Mutate tracked file WITHOUT committing: HEAD stays identical, dirty fingerprint changes!
        std::fs::write(
            workdir.path().join("artifact.txt"),
            "version-2-uncommitted\n",
        )
        .expect("mutate tracked file");
        let dirty_fp_1 = workspace_fingerprint(workdir.path()).expect("dirty fingerprint 1");
        assert!(dirty_fp_1.starts_with(&format!("{clean_fp}+dirty:")));
        assert_ne!(dirty_fp_1, clean_fp);

        // Verification MUST reject the stale receipt even though HEAD never moved.
        let decision = harness
            .session
            .verify_work(created.work_id)
            .await
            .expect("verify stale work");
        assert_eq!(decision.verdict, WorkVerdict::Rejected, "{decision:?}");
        assert_eq!(decision.evidence_mismatches, 1);

        // Now bind a receipt on the dirty working tree, then mutate an UNTRACKED file:
        // dirty fingerprint MUST change again and invalidate the prior dirty receipt!
        std::fs::write(workdir.path().join("untracked.txt"), "draft-1\n").expect("untracked 1");
        let dirty_fp_2 = workspace_fingerprint(workdir.path()).expect("dirty fingerprint 2");
        assert_ne!(dirty_fp_2, dirty_fp_1);

        let header2 = harness
            .session
            .create_work("Verify dirty-to-dirty mutation", criteria.clone())
            .await
            .expect("create work 2");
        let req2 = make_request(header2.work_id, "run-stale-2", workdir.path(), criteria);
        let mut run2 = WorkRecord::new(req2.clone(), &session_id, None, None, 1);
        run2.worker_session_ids = vec!["child".into()];
        store.begin_run(run2).await.expect("begin run 2");
        let mut result2 = success_result(
            &req2,
            vec![WorkEvidence {
                seq: 1,
                tool: "read".into(),
                tool_call_id: Some("call-read-2".into()),
                args_sha256: sha256_json(&arguments),
                output_sha256: sha256_json(&output),
                arguments: Some(arguments),
                output: Some(output),
                args_artifact: None,
                output_artifact: None,
                status: "succeeded".into(),
                failure_stage: None,
                host_builtin: Some(true),
                signed_receipt: None,
            }],
        );
        sign_result(
            &harness.settings_manager.agent_dir(),
            &session_id,
            &mut result2,
            &header2.work_uid,
            workdir.path(),
        );
        assert_eq!(
            result2.receipt_scopes[0]
                .context
                .workspace_revision
                .as_deref(),
            Some(dirty_fp_2.as_str())
        );
        store.finish(&session_id, &result2).await.expect("finish 2");
        let loaded2 = store
            .load_work(&session_id, header2.work_id)
            .await
            .unwrap()
            .unwrap();
        let before_edit = CheckWorkReport::verify_header_with_artifacts(
            &loaded2,
            Some(workdir.path()),
            None,
            &harness.settings_manager.agent_dir(),
            true,
            None,
        );
        assert_eq!(
            before_edit.status,
            CheckWorkOutcome::Pass,
            "{before_edit:?}"
        );

        std::fs::write(workdir.path().join("untracked.txt"), "draft-2-changed\n")
            .expect("mutate untracked");
        let dirty_fp_3 = workspace_fingerprint(workdir.path()).expect("dirty fingerprint 3");
        assert_ne!(dirty_fp_3, dirty_fp_2);
        let after_edit = CheckWorkReport::verify_header_with_artifacts(
            &loaded2,
            Some(workdir.path()),
            None,
            &harness.settings_manager.agent_dir(),
            true,
            None,
        );
        assert_eq!(after_edit.status, CheckWorkOutcome::Fail, "{after_edit:?}");
        assert!(after_edit.evidence.as_ref().is_some_and(
            |proof| proof.mismatches == 1 && proof.evidence[0].detail.contains("stale")
        ));

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn goal_contract_created_and_persisted_through_work_engine_create() {
    common::run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let engine = harness.session.work_engine();

        let basic = engine
            .create(
                "Ship shared runtime",
                vec!["tests_passed:cargo test".to_owned()],
            )
            .await
            .expect("create basic work");
        let basic_goal = basic
            .control
            .goal_contract
            .as_ref()
            .expect("WorkEngine::create must persist a structured GoalContract");
        assert_eq!(basic_goal.revision().0, 2);
        assert_eq!(basic.control.intent_revision, 2);
        assert_eq!(
            basic_goal
                .clauses()
                .get(&kiana_session::work_d0::types::ClauseId("objective".into()))
                .map(|c| c.text.as_str()),
            Some("Ship shared runtime")
        );

        let full = engine
            .create_with_contract(
                "Harden verification gate",
                vec!["file:report.json exists".to_owned()],
                vec!["Keep backward compatibility".to_owned()],
                vec![
                    "Must not bypass verifier".to_owned(),
                    "Must not write disk in ephemeral mode".to_owned(),
                ],
            )
            .await
            .expect("create work with contract");
        let reloaded = engine.status(full.work_id).await.expect("reload work");
        assert_eq!(reloaded.constraints, vec!["Keep backward compatibility"]);
        let goal = reloaded
            .control
            .goal_contract
            .as_ref()
            .expect("GoalContract must survive persistence round-trip");
        assert_eq!(goal.revision().0, 5);
        assert_eq!(reloaded.control.intent_revision, 5);
        assert_eq!(goal.must_not().len(), 2);
        let must_not_texts: Vec<&str> = goal.must_not().values().map(|c| c.text()).collect();
        assert_eq!(
            must_not_texts,
            vec![
                "Must not bypass verifier",
                "Must not write disk in ephemeral mode",
            ]
        );

        let acceptance = engine
            .acceptance_projection(&WorkUid(reloaded.work_uid.clone()), Some("space-goal"))
            .await
            .expect("acceptance projection");
        assert_eq!(acceptance.objective, "Harden verification gate");
        assert_eq!(acceptance.intent_revision, 5);
        assert_eq!(acceptance.must_not.len(), 2);
        assert_eq!(
            acceptance.must_not[0].text.as_deref(),
            Some("Must not bypass verifier")
        );

        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn fleet_and_workflow_events_push_live_and_work_engine_ops_execute_in_process() {
    common::run(async {
        let state = tempfile::tempdir().expect("state");
        let workdir = tempfile::tempdir().expect("git repo");
        init_git_repo(workdir.path(), "README.md", "# Radiance\n");
        let settings = work_settings(state.path(), workdir.path());
        let harness = common::create_harness(common::HarnessOptions {
            temp_dir: Some(workdir),
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;

        let started_1 = Arc::new(Notify::new());
        let started_2 = Arc::new(Notify::new());
        let started_3 = Arc::new(Notify::new());
        let s1 = Arc::clone(&started_1);
        let s2 = Arc::clone(&started_2);
        let s3 = Arc::clone(&started_3);
        let wait_until_cancelled = |notify: Arc<Notify>| {
            FauxResponseStep::message_factory(move |input| {
                let notify = Arc::clone(&notify);
                async move {
                    notify.notify_waiters();
                    if let Some(signal) = input.options.and_then(|o| o.signal) {
                        signal.cancelled().await;
                    }
                    faux_assistant_message("paused or done", Default::default())
                }
            })
        };
        harness.set_responses(vec![
            wait_until_cancelled(s1),
            wait_until_cancelled(s2),
            wait_until_cancelled(s3),
        ]);

        let engine = harness.session.work_engine();
        let fleet = engine.fleet().expect("fleet");
        let mut orch_rx = engine.subscribe_orchestration_events();

        // Spawn via WorkEngine in-process live op in an isolated worktree so handoff works.
        let mut spawn = SpawnRequest::new("builder", "Implement live event contract");
        spawn.isolation = Some(IsolationMode::Worktree);
        let agent_id = engine.fleet_spawn(spawn).await.expect("fleet_spawn");

        // FleetEvent::Spawned must arrive immediately via push without polling.
        let mut saw_spawned = false;
        while let Ok(event) = orch_rx.try_recv() {
            if matches!(
                event,
                OrchestrationEvent::Fleet(FleetEvent::Spawned { agent_id: id, .. }) if id == agent_id
            ) {
                saw_spawned = true;
            }
        }
        assert!(saw_spawned, "expected immediate FleetEvent::Spawned push");

        tokio::time::timeout(Duration::from_secs(5), started_1.notified())
            .await
            .expect("worker started");

        // Task board live ops via WorkEngine.
        let tasks = engine
            .fleet_mutate_task(FleetTaskMutation::Create {
                spec: TaskSpec {
                    id: "t-1".into(),
                    description: "Verify live push".into(),
                    depends_on: Vec::new(),
                    write_scope: vec!["**".into()],
                },
            })
            .expect("create task");
        assert_eq!(tasks.len(), 1);
        assert_eq!(engine.fleet_list_tasks().expect("list tasks").len(), 1);

        // Send live message via WorkEngine.
        let msg_id = engine
            .fleet_send(
                None,
                agent_id,
                MessageKind::Send,
                "Check boundary conditions",
                Vec::new(),
            )
            .expect("fleet_send");

        // Pause -> Resume -> Handoff -> Cancel via WorkEngine.
        let paused = engine.fleet_pause(agent_id).await.expect("fleet_pause");
        assert_eq!(paused.status, AgentStatus::Paused);

        let resumed = engine.fleet_resume(agent_id).expect("fleet_resume");
        assert_eq!(resumed.status, AgentStatus::Running);
        tokio::time::timeout(Duration::from_secs(5), started_2.notified())
            .await
            .expect("worker resumed");

        let successor = engine
            .fleet_handoff(agent_id, SpawnRequest::new("reviewer", "Inspect changes"))
            .await
            .expect("fleet_handoff");
        assert_ne!(successor, agent_id);
        tokio::time::timeout(Duration::from_secs(5), started_3.notified())
            .await
            .expect("successor started");

        // Verify FleetProjection built directly in-process by WorkEngine.
        let fleet_proj = engine
            .fleet_projection(Some("space-live"))
            .expect("fleet_projection");
        assert!(!fleet_proj.sub_pm_supported);
        assert!(fleet_proj.sub_pm_children.is_empty());
        assert_eq!(fleet_proj.tasks.len(), 1);
        assert!(!fleet_proj.agents.is_empty());

        let cancelled = engine
            .fleet_cancel(successor, CancelPolicy::Cleanup)
            .await
            .expect("fleet_cancel");
        assert_eq!(cancelled.status, AgentStatus::Cancelled);

        // Drain orchestration bus and assert all live FleetEvents arrived without polling.
        let mut saw_task = false;
        let mut saw_msg = false;
        let mut saw_handoff = false;
        let mut saw_status = false;
        while let Ok(event) = orch_rx.try_recv() {
            match event {
                OrchestrationEvent::Fleet(FleetEvent::TaskUpdated { task_id, .. })
                    if task_id == "t-1" =>
                {
                    saw_task = true;
                }
                OrchestrationEvent::Fleet(FleetEvent::MessageQueued { message_id, .. })
                    if message_id == msg_id =>
                {
                    saw_msg = true;
                }
                OrchestrationEvent::Fleet(FleetEvent::HandedOff {
                    from_agent_id,
                    to_agent_id,
                    ..
                }) if from_agent_id == agent_id && to_agent_id == successor => {
                    saw_handoff = true;
                }
                OrchestrationEvent::Fleet(FleetEvent::StatusChanged { .. }) => {
                    saw_status = true;
                }
                _ => {}
            }
        }
        assert!(saw_task, "expected FleetEvent::TaskUpdated");
        assert!(saw_msg, "expected FleetEvent::MessageQueued");
        assert!(saw_handoff, "expected FleetEvent::HandedOff");
        assert!(saw_status, "expected FleetEvent::StatusChanged");

        // Workflow live push events + WorkEngine::workflow_patch_live.
        let definition = WorkflowDefinition::from_yaml(
            r#"
schema_version: 1
id: live-events
entry: gate-1
nodes:
  - {id: gate-1, type: human_gate, prompt: "Approve stage 1?", next: gate-2}
  - {id: gate-2, type: human_gate, prompt: "Approve stage 2?", end: passed}
"#,
        )
        .expect("workflow def");
        let wf_run = engine
            .start_workflow(&fleet, definition, "wf-live-1", json!({}))
            .expect("start_workflow");
        let mut wf_rx = wf_run.subscribe();

        let status = engine
            .advance_workflow(&wf_run)
            .await
            .expect("advance to gate");
        assert!(matches!(status, WorkflowStatus::AwaitingHuman(_)));

        let new_rev = engine
            .workflow_patch_live(
                "wf-live-1",
                &[GraphEdit::InsertAfter {
                    after: "gate-1".into(),
                    node: json!({"id": "gate-mid", "type": "human_gate", "prompt": "Mid check?"}),
                }],
            )
            .await
            .expect("workflow_patch_live");
        assert_eq!(new_rev, 2);

        wf_run
            .decide_gate(GateDecision::Approve {
                output: Some(json!({"ok": true})),
            })
            .expect("decide_gate");

        let mut saw_wf_gate = false;
        let mut saw_wf_patch = false;
        let mut saw_wf_decided = false;
        while let Ok(event) = wf_rx.try_recv() {
            match event {
                WorkflowEvent::GateAwaiting { node_id, .. } if node_id == "gate-1" => {
                    saw_wf_gate = true;
                }
                WorkflowEvent::Patched { graph_revision, .. } if graph_revision == 2 => {
                    saw_wf_patch = true;
                }
                WorkflowEvent::GateDecided { node_id, .. } if node_id == "gate-1" => {
                    saw_wf_decided = true;
                }
                _ => {}
            }
        }
        assert!(saw_wf_gate, "expected WorkflowEvent::GateAwaiting");
        assert!(saw_wf_patch, "expected WorkflowEvent::Patched");
        assert!(saw_wf_decided, "expected WorkflowEvent::GateDecided");

        let mut saw_orch_wf_patch = false;
        while let Ok(event) = orch_rx.try_recv() {
            if matches!(
                event,
                OrchestrationEvent::Workflow(WorkflowEvent::Patched { graph_revision: 2, .. })
            ) {
                saw_orch_wf_patch = true;
            }
        }
        assert!(
            saw_orch_wf_patch,
            "expected WorkflowEvent::Patched on unified OrchestrationEvent bus"
        );

        drop(wf_run);
        drop(fleet);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn execution_identity_nullability_and_canonical_kiana_json_projections() {
    common::run(async {
        // 1. ExecutionIdentity nullability & zero-forging guarantee.
        let empty = ExecutionIdentity::new();
        assert!(empty.is_empty());
        assert_eq!(empty.to_canonical_json().unwrap(), "{}");

        let blank_filtered = ExecutionIdentity::for_session("sess-1")
            .with_work_uid("   ")
            .with_task_id("")
            .with_space_id("space-alpha")
            .with_run_id("run-7")
            .with_agent_id("agent-1")
            .with_workflow_node_id("node-a")
            .with_tool_call_id("call-9")
            .with_parent_tool_call_id("call-0")
            .with_event_id("evt-1")
            .with_checkpoint_id("chk-1")
            .with_evidence_id("ev-1")
            .with_branch_id("leaf-3")
            .with_seq(42)
            .with_epoch(2);
        assert!(!blank_filtered.is_empty());
        assert!(
            blank_filtered.work_uid.is_none(),
            "blank work_uid must stay None"
        );
        assert!(
            blank_filtered.task_id.is_none(),
            "blank task_id must stay None"
        );
        let id_json = blank_filtered.to_canonical_json().unwrap();
        assert!(!id_json.contains("\"work_uid\""));
        assert!(!id_json.contains("\"task_id\""));
        let decoded_id: ExecutionIdentity = serde_json::from_str(&id_json).unwrap();
        assert_eq!(decoded_id, blank_filtered);

        // 2. All 7 canonical projections serialize cleanly via kiana-json and round-trip.
        let activity = ActivityProjection {
            identity: blank_filtered.clone(),
            mode: ClientOperatingMode::Agents,
            prompt_mode: "AgentPrecision".into(),
            pulse: PulseStatus::Executing,
            active_work_uid: None,
            active_goal: None,
            active_phase: None,
            exec_cells: vec![ActivityExecCell {
                cell_id: "call-9".into(),
                tool: "bash".into(),
                category: "exec".into(),
                status: "ok".into(),
                summary: Some("cargo test".into()),
                elapsed_ms: 120,
                identity: blank_filtered.clone(),
            }],
            pending_approvals: 0,
            active_workers: Vec::new(),
            tokens_used: 512,
            cache_hit_ratio: 0.75,
            cost_usd: 0.01,
            elapsed_ms: 120,
            workspace_revision: 3,
            incomplete: false,
        };
        let changes = ChangesProjection {
            identity: blank_filtered.clone(),
            workspace_revision: 3,
            head_revision: Some("git:abc123".into()),
            dirty: true,
            files: vec![ChangedFileEntry {
                path: "src/lib.rs".into(),
                change_kind: FileChangeKind::Modified,
                added_lines: 10,
                removed_lines: 2,
                touch: Some(FileTouchKind::Modified),
                hunks: vec![AttributedHunk {
                    start_line: 1,
                    end_line: 10,
                    kind: "modify".into(),
                    worker: Some("builder".into()),
                    step_label: Some("implement".into()),
                    decision_id: None,
                }],
                content_sha256: Some("a".repeat(64)),
                stale: false,
            }],
            total_added: 10,
            total_removed: 2,
        };
        let relations = RelationsProjection {
            identity: blank_filtered.clone(),
            workspace_revision: 3,
            nodes: vec![RelationNode {
                node: RelationNodeRef {
                    kind: RelationNodeKind::File,
                    id: "src/lib.rs".into(),
                    path: Some("src/lib.rs".into()),
                    line: Some(1),
                },
                label: "src/lib.rs".into(),
                stale: false,
            }],
            edges: vec![RelationEdge {
                id: "edge-1".into(),
                from: RelationNodeRef {
                    kind: RelationNodeKind::Work,
                    id: "w-1".into(),
                    path: None,
                    line: None,
                },
                to: RelationNodeRef {
                    kind: RelationNodeKind::File,
                    id: "src/lib.rs".into(),
                    path: Some("src/lib.rs".into()),
                    line: None,
                },
                kind: RelationKind::Modifies,
                source: RelationSource::RuntimeObserved,
                observed_workspace_revision: Some(3),
                stale: false,
                evidence_ref: None,
            }],
            incomplete: false,
        };
        let fleet = FleetProjection {
            identity: blank_filtered.clone(),
            agents: Vec::new(),
            tasks: Vec::new(),
            workflow_runs: Vec::new(),
            total_tokens: 0,
            total_cost_usd: 0.0,
            active_count: 0,
            sub_pm_supported: false,
            sub_pm_children: Vec::new(),
        };
        let context = ContextProjection {
            identity: blank_filtered.clone(),
            context_revision: 1,
            available: true,
            window_limit: 128_000,
            total_tokens: 1024,
            cache_hit_ratio: 0.5,
            buckets: vec![ContextBucketView {
                kind: "rules".into(),
                tokens: 256,
                items: vec![ContextItemView {
                    id: Some("mode_contract".into()),
                    tokens: 256,
                    pinned: Some(true),
                    ..Default::default()
                }],
            }],
            system_prompt_layers: vec![SystemPromptLayerView {
                layer: 1,
                cache: "CACHED_PREFIX".into(),
                tokens: 256,
                sections: vec!["mode_contract".into()],
                raw_prompt: Some("Agent mode contract".into()),
            }],
            cache_ledger: Some(CacheLedgerView {
                latest_reason: Some("normal_suffix_growth".into()),
                normal_suffix_growth: CacheMissCountView {
                    requests: 1,
                    tokens: 64,
                },
                ..Default::default()
            }),
            pinned_files: vec!["README.md".into()],
            excluded_memory: Vec::new(),
        };
        let timeline = TimelineProjection {
            identity: blank_filtered.clone(),
            workspace_revision: 3,
            entries: vec![TimelineEntryView {
                id: "e-1".into(),
                kind: TimelineEntryKind::Decision,
                timestamp: Some("2026-12-10T11:30:00Z".into()),
                summary: "Approved verification".into(),
                status: Some("recorded".into()),
                identity: blank_filtered.clone(),
                evidence_refs: vec![TimelineEvidenceLink {
                    evidence_id: "ev-1".into(),
                    path: Some("src/lib.rs".into()),
                    artifact_uri: Some("artifact://1".into()),
                    source: RelationSource::Recorded,
                    stale: false,
                }],
                steerable: false,
            }],
            cursor: Some("e-1".into()),
            incomplete: false,
        };

        let envelope = ProjectionEnvelope {
            identity: blank_filtered.clone(),
            workspace_revision: 3,
            durability: EventDurability::Durable,
            incomplete: false,
            data: activity.clone(),
        };
        let env_json = envelope.to_canonical_json().unwrap();
        let env_rt: ProjectionEnvelope<ActivityProjection> =
            serde_json::from_str(&env_json).unwrap();
        assert_eq!(env_rt, envelope);

        for (label, encoded) in [
            ("activity", activity.to_canonical_json().unwrap()),
            ("changes", changes.to_canonical_json().unwrap()),
            ("relations", relations.to_canonical_json().unwrap()),
            ("fleet", fleet.to_canonical_json().unwrap()),
            ("context", context.to_canonical_json().unwrap()),
            ("timeline", timeline.to_canonical_json().unwrap()),
        ] {
            let reparsed = kiana_json::parse(&encoded).unwrap_or_else(|e| {
                panic!("{label} projection must be valid kiana-json: {e}");
            });
            assert_eq!(
                to_canonical_json(&reparsed).unwrap(),
                encoded,
                "{label} canonical json must be deterministic"
            );
        }

        // 3. In-process WorkEngine activity & timeline builders + AcceptanceProjection roundtrip.
        let state = tempfile::tempdir().expect("state");
        let harness = common::create_harness(common::HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let engine = harness.session.work_engine();
        let created = engine
            .create("Projection builder check", vec!["file:a exists".into()])
            .await
            .expect("create work");
        let act = engine
            .activity_projection(Some("space-p"))
            .await
            .expect("activity_projection");
        assert_eq!(act.mode, ClientOperatingMode::Agents);
        assert_eq!(act.prompt_mode, "AgentPrecision");
        assert!(act.active_work_uid.is_none());

        let acc = engine
            .acceptance_projection(&WorkUid(created.work_uid.clone()), Some("space-p"))
            .await
            .expect("acceptance_projection");
        let acc_json = acc.to_canonical_json().unwrap();
        let acc_rt: AcceptanceProjection = serde_json::from_str(&acc_json).unwrap();
        assert_eq!(acc_rt, acc);

        let tl = engine
            .timeline_projection(Some("space-p"), 50)
            .expect("timeline_projection");
        assert_eq!(tl.identity.space_id.as_deref(), Some("space-p"));

        harness.session.with_session_manager_mut(|manager| {
            manager
                .append_custom_entry(
                    "kiana.work.engagement_route",
                    Some(json!({
                        "event": "planned",
                        "recommendation": "project_governance",
                        "workUid": created.work_uid.clone(),
                        "workId": created.work_id.0,
                        "requiresProjectPm": true,
                        "handoff": "pending_project_pm"
                    })),
                )
                .expect("append engagement route");
        });
        let route = engine
            .timeline_projection(Some("space-p"), 50)
            .expect("timeline with engagement route")
            .entries
            .into_iter()
            .find(|entry| entry.summary.contains("project_governance"))
            .expect("engagement route decision");
        assert_eq!(route.kind, TimelineEntryKind::Decision);
        assert_eq!(route.status.as_deref(), Some("planned"));
        assert_eq!(
            route.identity.work_uid.as_deref(),
            Some(created.work_uid.as_str())
        );

        // 4. DurableWorkLedgerV3 verified Accepted transition via RecordVerificationOutcome
        //    (while bare UpdateLifecycle -> Accepted remains strictly rejected!).
        let ledger = DurableWorkLedgerV3::in_process("owner-sess");
        let uid = WorkUid("work-v3-verified".into());
        let owner = ConversationId("owner-sess".into());
        ledger
            .commit_async(
                WorkRevision::ZERO,
                LedgerChange::CreateWork {
                    request: LedgerRequest {
                        work_uid: uid.clone(),
                        caller: owner.clone(),
                        expected: WorkRevision::ZERO,
                    },
                    owner: owner.clone(),
                    detached: false,
                },
            )
            .await
            .unwrap();
        ledger
            .commit_async(
                WorkRevision(1),
                LedgerChange::BeginTopLevelRun {
                    request: LedgerRequest {
                        work_uid: uid.clone(),
                        caller: owner.clone(),
                        expected: WorkRevision(1),
                    },
                    run_id: RunId::new("run-1"),
                },
            )
            .await
            .unwrap();
        ledger
            .commit_async(
                WorkRevision(2),
                LedgerChange::FinishTopLevelRun {
                    request: LedgerRequest {
                        work_uid: uid.clone(),
                        caller: owner.clone(),
                        expected: WorkRevision(2),
                    },
                    terminal: RunTerminalProjection {
                        run_id: RunId::new("run-1"),
                        outcome: RunTerminalOutcome::Success,
                    },
                },
            )
            .await
            .unwrap();

        // Bare UpdateLifecycle to Accepted MUST still fail!
        assert!(
            ledger
                .commit_async(
                    WorkRevision(3),
                    LedgerChange::UpdateLifecycle {
                        request: LedgerRequest {
                            work_uid: uid.clone(),
                            caller: owner.clone(),
                            expected: WorkRevision(3),
                        },
                        lifecycle: WorkLifecycleV3::Accepted,
                    },
                )
                .await
                .is_err()
        );

        // Verified RecordVerificationOutcome transitions Submitted -> Accepted!
        let candidate = CandidateRevision::new("git:deadbeef").unwrap();
        let intent = IntentRevision(1);
        let record = VerificationRecord {
            schema_version: VERIFICATION_SCHEMA_VERSION,
            work: uid.clone(),
            candidate: candidate.clone(),
            intent,
            outcome: VerificationOutcome::Passed {
                evidence: EvidenceRef {
                    id: "ev-pass-1".into(),
                    work: uid.clone(),
                    sha256: Digest::from_bytes(b"verified-evidence"),
                    byte_len: 17,
                    media_type: Some("application/json".into()),
                },
            },
        };
        ledger
            .commit_async(
                WorkRevision(3),
                LedgerChange::RecordVerificationOutcome {
                    request: LedgerRequest {
                        work_uid: uid.clone(),
                        caller: owner,
                        expected: WorkRevision(3),
                    },
                    candidate,
                    intent,
                    record: Box::new(record),
                },
            )
            .await
            .expect("verified acceptance transition must commit");
        let snapshot = ledger.snapshot().await.unwrap().unwrap();
        assert_eq!(snapshot.works[&uid].lifecycle, WorkLifecycleV3::Accepted);

        harness.cleanup();
    })
    .await;
}

#[test]
fn receipt_hashes_untracked_tail_even_from_nested_workdir() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    assert!(workspace_fingerprint(root).is_none());
    init_git_repo(root, "base.txt", "base");
    let nested = root.join("nested");
    std::fs::create_dir(&nested).unwrap();
    let mut data = vec![1; 2 * 1024 * 1024 + 1];
    std::fs::write(root.join("large"), &data).unwrap();
    let old = workspace_fingerprint(&nested).unwrap();
    *data.last_mut().unwrap() = 2;
    std::fs::write(root.join("large"), &data).unwrap();
    let new = workspace_fingerprint(root).unwrap();
    assert_ne!(old, new);
    assert_eq!(workspace_fingerprint(&nested).unwrap(), new);
}

#[cfg(unix)]
#[test]
fn receipts_hash_the_link_target_but_skip_ignored_contents() {
    use std::os::unix::fs::symlink;
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    init_git_repo(root, ".gitignore", "cache/\n");
    std::fs::create_dir(root.join("cache")).unwrap();
    let data = root.join("cache/a");
    let link = root.join("entry");
    std::fs::write(&data, "old").unwrap();
    symlink("cache/a", &link).unwrap();
    let before = workspace_fingerprint(root).unwrap();
    std::fs::write(&data, "new").unwrap();
    assert_eq!(before, workspace_fingerprint(root).unwrap());
    std::fs::remove_file(&link).unwrap();
    symlink("cache/b", &link).unwrap();
    assert_ne!(before, workspace_fingerprint(root).unwrap());
}

#[tokio::test]
async fn dropping_a_session_closes_its_orchestration_stream() {
    common::run(async {
        let harness = common::create_harness(Default::default()).await;
        let mut subscription = harness
            .session
            .work_engine()
            .subscribe_orchestration_events();
        harness.cleanup();
        drop(harness);
        let result = tokio::time::timeout(Duration::from_secs(2), subscription.recv()).await;
        assert!(matches!(
            result,
            Ok(Err(tokio::sync::broadcast::error::RecvError::Closed))
        ));
    })
    .await;
}
