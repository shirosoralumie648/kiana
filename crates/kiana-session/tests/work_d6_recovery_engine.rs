//! Recovery is exercised through the session's planner adapter, JSONL, and Work ledger.

use crate::common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use kiana_agent_core::types::{
    AgentMessage, AgentTool, AgentToolError, AgentToolExecute, AgentToolResult,
    AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::providers::faux::{FauxAssistantMessageOptions, faux_assistant_message};
use kiana_ai::types::{Message, StopReason, ToolCall};
use kiana_session::agent_session::recovery_protocol::{
    RECOVERY_DEAD_LETTER, RECOVERY_DECISION, RECOVERY_LATE_RESULT, RECOVERY_STATE,
    RECOVERY_UNREPLAYABLE, RecoveryState,
};
use kiana_session::approval_broker::{
    APPROVAL_DECISION_CUSTOM_TYPE, APPROVAL_EXECUTION_CUSTOM_TYPE, APPROVAL_POLICY_VERSION,
    APPROVAL_REQUEST_CUSTOM_TYPE, ApprovalDecisionKind, ApprovalDecisionRecord, ApprovalRecord,
    args_digest, decision_data, fold_approvals, now_ms, request_data, resource_scope,
};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::subagent::work_store::{WorkHeader, WorkLifecycle};
use kiana_session::subagent::{
    RunId, SubagentRuntimeOptions, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval,
    WorkMode, WorkRecord, WorkRecovery, WorkRequest, WorkResult, WorkStore, WorkTerminal,
};
use kiana_session::{ReconciliationResolution, RecoveryEngine, RecoveryError, work_context};
use kiana_session_core::recovery::*;
use kiana_session_core::session_manager::{SessionEntry, SessionManager};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn startup() -> RecoveryTrigger {
    RecoveryTrigger::Startup { process_lost: true }
}

fn continuity(root: &Path) -> ContinuityOptions {
    ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..ContinuityOptions::new(root.join("recovery"))
    }
}

fn custom(harness: &Harness, kind: &str) -> Vec<Value> {
    harness
        .session_entries()
        .into_iter()
        .filter_map(|entry| match entry {
            SessionEntry::Custom(entry) if entry.custom_type == kind => entry.data,
            _ => None,
        })
        .collect()
}

fn persistent_manager(root: &Path) -> SessionManager {
    let location = root.to_str().unwrap();
    let mut manager = SessionManager::create(location, Some(location), None).unwrap();
    manager
        .append_message(user_msg("parent conversation"))
        .unwrap();
    manager
}

async fn open(root: &Path, manager: SessionManager) -> Harness {
    create_harness(HarnessOptions {
        continuity: Some(continuity(root)),
        session_manager: Some(manager),
        ..Default::default()
    })
    .await
}

fn request(header: &WorkHeader, label: &str) -> WorkRequest {
    WorkRequest {
        protocol: WORK_PROTOCOL_VERSION,
        work_id: header.work_id,
        run_id: RunId::new(label),
        plan_id: None,
        profile: "general-purpose".to_owned(),
        prompt: "recover one test Run".to_owned(),
        mode: WorkMode::Task,
        approval: WorkApproval::Interactive,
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
        resumable: true,
        profile_hash: None,
    }
}

async fn start_work(harness: &Harness, label: &str) -> (WorkHeader, WorkRequest) {
    let header = harness
        .session
        .create_work(label, Vec::new())
        .await
        .unwrap();
    let request = request(&header, label);
    harness
        .session
        .durable_work_store()
        .unwrap()
        .begin_run(WorkRecord::new(
            request.clone(),
            harness.session.session_id(),
            None,
            None,
            17,
        ))
        .await
        .unwrap();
    (header, request)
}

async fn current(harness: &Harness, header: &WorkHeader) -> WorkHeader {
    harness
        .session
        .durable_work_store()
        .unwrap()
        .load_work(&harness.session.session_id(), header.work_id)
        .await
        .unwrap()
        .unwrap()
}

fn tool_call(name: &str) -> ToolCall {
    ToolCall {
        id: "recover-tool".to_owned(),
        name: name.to_owned(),
        ..ToolCall::default()
    }
}

fn assistant(call: &ToolCall) -> AgentMessage {
    AgentMessage::Standard(Message::Assistant(faux_assistant_message(
        kiana_ai::types::AssistantContentBlock::ToolCall(call.clone()),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    )))
}

fn approval(header: &WorkHeader, request: &WorkRequest, call: &ToolCall) -> ApprovalRecord {
    ApprovalRecord {
        approval_id: "approval-for-recovery".into(),
        work_uid: Some(header.work_uid.clone()),
        work_id: header.work_id.0,
        run_id: request.run_id.0.clone(),
        tool_call_id: call.id.clone(),
        tool: call.name.clone(),
        prompt: "fixture".into(),
        reason: "fixture".into(),
        args_digest: args_digest(&json!(call.arguments)),
        resource_scope: json!({"cwd": "fixture"}),
        policy_version: APPROVAL_POLICY_VERSION,
        profile_hash: request.profile_hash.clone(),
        permission_mode: "default".into(),
        created_at_ms: now_ms(),
        expires_at_ms: now_ms() + 120_000,
    }
}

fn approve(harness: &Harness, record: &ApprovalRecord) {
    harness.append_custom_entry(APPROVAL_REQUEST_CUSTOM_TYPE, Some(request_data(record)));
    harness.append_custom_entry(
        APPROVAL_DECISION_CUSTOM_TYPE,
        Some(decision_data(&ApprovalDecisionRecord {
            approval_id: record.approval_id.clone(),
            decision: ApprovalDecisionKind::Approved,
            decided_by: "user".into(),
            decided_at_ms: record.created_at_ms,
            reason: None,
        })),
    );
}

fn dispatch(harness: &Harness, record: &ApprovalRecord) {
    harness.append_custom_entry(APPROVAL_EXECUTION_CUSTOM_TYPE, Some(json!({
        "approvalId": record.approval_id, "phase": "dispatch", "data": {"effectClass": "unsafe_to_retry"}
    })));
}

#[tokio::test]
async fn f1_g1_pending_approval_owns_dangling_transcript_call() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let manager = persistent_manager(root.path());
        let path = manager.get_session_file().unwrap().to_owned();
        let harness = open(root.path(), manager).await;
        let (header, work) = start_work(&harness, "f1").await;
        let call = tool_call("bash");
        harness.append_custom_entry(APPROVAL_REQUEST_CUSTOM_TYPE, Some(request_data(&approval(&header, &work, &call))));
        harness.append_session_message(assistant(&call));
        harness.cleanup();
        let harness = open(root.path(), SessionManager::open(&path, None, None).unwrap()).await;
        let count = harness.session_entries().len();
        let plan = harness.session.preview_work_recovery(startup()).await.unwrap();
        assert_eq!(plan.phases_executed, [
            RecoveryPhase::ApprovalFacts, RecoveryPhase::RunReconcile,
            RecoveryPhase::DanglingRepair, RecoveryPhase::ContextRebuild,
        ]);
        assert_eq!(harness.session_entries().len(), count);
        assert!(plan.actions.iter().any(|action| matches!(action, RecoveryAction::HoldPendingApproval { .. })));
        harness.session.run_work_recovery(startup(), &CancellationToken::new()).await.unwrap();
        assert_eq!(fold_approvals(&harness.session_entries(), now_ms())[0].status.as_str(), "pending");
        assert!(!harness.session_entries().iter().any(|entry| matches!(entry, SessionEntry::Message(message) if message.message.role() == "toolResult")));
        assert!(!harness.session.messages().iter().any(|message| message.role() == "toolResult"));
        assert!(custom(&harness, APPROVAL_EXECUTION_CUSTOM_TYPE).is_empty());
        harness.cleanup();
    }).await;
}

#[derive(Clone, Copy)]
enum Failure {
    None,
    Result,
    Cancel,
    SchemaBinding,
}

struct Probe {
    count: Arc<AtomicUsize>,
    parent: PathBuf,
    failure: Failure,
}

impl AgentToolExecute for Probe {
    fn execute<'a>(
        &'a self,
        _id: &'a str,
        _params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            self.count.fetch_add(1, Ordering::SeqCst);
            match self.failure {
                Failure::None | Failure::SchemaBinding => {}
                Failure::Result => block_journal(&self.parent),
                Failure::Cancel => signal
                    .expect("recovery cancellation is propagated")
                    .cancel(),
            }
            Ok(AgentToolResult {
                content: Vec::new(),
                details: Value::Null,
                structured_content: None,
                usage: None,
                is_error: None,
                terminate: None,
            })
        })
    }
}

fn block_journal(path: &Path) {
    std::fs::rename(path, path.with_extension("backup")).unwrap();
    std::fs::create_dir(path).unwrap();
}

fn unblock_journal(path: &Path) {
    std::fs::remove_dir(path).unwrap();
    std::fs::rename(path.with_extension("backup"), path).unwrap();
}

struct ExecutableCase {
    harness: Harness,
    header: WorkHeader,
    approval: ApprovalRecord,
    count: Arc<AtomicUsize>,
    parent: PathBuf,
    child: String,
}

async fn executable(root: &Path, failure: Failure) -> ExecutableCase {
    let manager = persistent_manager(root);
    let parent = PathBuf::from(manager.get_session_file().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let harness = create_harness(HarnessOptions {
        continuity: Some(continuity(root)),
        session_manager: Some(manager),
        tools: Some(vec![AgentTool {
            name: "bash".into(),
            label: "fixture".into(),
            description: "test recovery".into(),
            parameters: json!({"type": "object"}),
            constrained_sampling: None,
            output_schema: None,
            prepare_arguments: None,
            execution_mode: None,
            replay: None,
            execute: Arc::new(Probe {
                count: count.clone(),
                parent: parent.clone(),
                failure,
            }),
        }]),
        ..Default::default()
    })
    .await;
    let definition = kiana_session::agent_definition::builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == "general-purpose")
        .unwrap();
    let context = harness.session.subagent_parent_context();
    let mode = kiana_session::subagent::stricter_mode(
        context.permission_mode,
        definition
            .permission_mode
            .unwrap_or(context.permission_mode),
    );
    let header = harness
        .session
        .create_work("approved recovery", Vec::new())
        .await
        .unwrap();
    let mut work = request(&header, "approved-run");
    work.profile_hash = Some(kiana_session::subagent::work::compute_profile_hash(
        &definition,
    ));
    let effective = kiana_session::subagent::ToolPermissionSet::resolve(
        &context.allowed_tools,
        context.tools.canonical_ids(),
        definition.tools.as_ref(),
    );
    let mut tools = context
        .tools
        .filter(&effective, &definition.disallowed_tools)
        .all();
    tools.sort_by(|left, right| left.name.cmp(&right.name));
    let schemas: Vec<_> = tools
        .iter()
        .map(|tool| (&tool.name, &tool.parameters, &tool.output_schema))
        .collect();
    let resume_binding = ResumeBinding {
        profile_hash: work.profile_hash.clone().unwrap(),
        tool_schema_hash: if matches!(failure, Failure::SchemaBinding) {
            "previous-tool-schema".to_owned()
        } else {
            args_digest(&json!(schemas))
        },
        binary_version: Some(env!("CARGO_PKG_VERSION").into()),
        contract_sha256: None,
    };
    let child = harness
        .session
        .prepare_subagent(
            definition,
            SubagentRuntimeOptions {
                session_dir: Some(root.join("child")),
                ..Default::default()
            },
        )
        .unwrap();
    let child_file = child.session_file().unwrap();
    let call = tool_call("bash");
    child
        .append_message(user_msg("recover exactly one test tool"))
        .unwrap();
    child.append_message(assistant(&call)).unwrap();
    drop(child);
    let store = harness.session.durable_work_store().unwrap();
    let mut record = WorkRecord::new(work.clone(), harness.session.session_id(), None, None, 1);
    record.recovery_binding = Some(resume_binding);
    store.begin_run(record).await.unwrap();
    store
        .attach_session(
            &harness.session.session_id(),
            work.work_id,
            &work.run_id,
            &child_file,
        )
        .await
        .unwrap();
    let mut approval = approval(&header, &work, &call);
    approval.resource_scope =
        resource_scope(&kiana_policy::PermissionRequest::from_tool_call_with(
            "bash",
            &json!(call.arguments),
            context.cwd,
            false,
        ));
    approval.permission_mode = mode.as_str().to_owned();
    ExecutableCase {
        harness,
        header,
        approval,
        count,
        parent,
        child: child_file,
    }
}

fn dispatch_count(harness: &Harness) -> usize {
    custom(harness, APPROVAL_EXECUTION_CUSTOM_TYPE)
        .iter()
        .filter(|data| data["phase"] == "dispatch")
        .count()
}

#[tokio::test]
async fn f2_approved_binding_executes_once_in_the_original_run() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let case = executable(root.path(), Failure::None).await;
        approve(&case.harness, &case.approval);
        let engine = RecoveryEngine::new(&case.harness.session);
        let plan = case
            .harness
            .session
            .preview_work_recovery(startup())
            .await
            .unwrap();
        assert!(
            plan.actions
                .iter()
                .any(|action| matches!(action, RecoveryAction::ResumeApprovedExecution { .. })),
            "{:?}",
            plan.actions
        );
        let cancel = CancellationToken::new();
        engine.apply(plan.clone(), &[], &cancel).await.unwrap();
        engine.apply(plan, &[], &cancel).await.unwrap();
        assert_eq!(case.count.load(Ordering::SeqCst), 1);
        assert_eq!(dispatch_count(&case.harness), 1);
        let header = current(&case.harness, &case.header).await;
        assert_eq!(header.runs.len(), 1);
        assert_eq!(header.tip_run().unwrap().run_id.0, case.approval.run_id);
        case.harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn f2_expired_approval_is_closed_without_dispatch() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let mut case = executable(root.path(), Failure::None).await;
        case.approval.expires_at_ms = 1;
        approve(&case.harness, &case.approval);
        case.harness
            .session
            .run_work_recovery(startup(), &CancellationToken::new())
            .await
            .unwrap();
        let header = current(&case.harness, &case.header).await;
        assert!(
            matches!(&header.tip_run().unwrap().terminal_result().unwrap().terminal,
            WorkTerminal::Failed { stop_reason: Some(reason), .. } if reason == "approval_expired")
        );
        assert_eq!(case.count.load(Ordering::SeqCst), 0);
        assert_eq!(dispatch_count(&case.harness), 0);
        case.harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn f2_terminal_run_requires_a_new_approval_proposal() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let case = executable(root.path(), Failure::None).await;
        let header = current(&case.harness, &case.header).await;
        let run = header.active_run().unwrap();
        let result =
            WorkResult::interrupted(&run.request, "fixture", Some(case.child.clone()), 1, 2);
        case.harness
            .session
            .durable_work_store()
            .unwrap()
            .finish(&case.harness.session.session_id(), &result)
            .await
            .unwrap();
        approve(&case.harness, &case.approval);
        let report = case
            .harness
            .session
            .run_work_recovery(startup(), &CancellationToken::new())
            .await
            .unwrap();
        assert!(
            report
                .proposals
                .iter()
                .any(|proposal| proposal.reason == ProposalReason::RunTerminal)
        );
        assert_eq!(case.count.load(Ordering::SeqCst), 0);
        assert_eq!(dispatch_count(&case.harness), 0);
        case.harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn f15_changed_tool_schema_requires_a_resume_proposal() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let case = executable(root.path(), Failure::SchemaBinding).await;
        approve(&case.harness, &case.approval);
        let report = case.harness.session.run_work_recovery(startup(), &CancellationToken::new()).await.unwrap();
        assert!(report.proposals.iter().any(|proposal| {
            matches!(&proposal.reason, ProposalReason::ResumeBindingDrift { fields } if fields == &[ResumeDrift::ToolSchemaHash])
        }));
        assert_eq!(case.count.load(Ordering::SeqCst), 0);
        assert_eq!(dispatch_count(&case.harness), 0);
        case.harness.cleanup();
    }).await;
}

#[tokio::test]
async fn f15_binding_drift_and_g5_proposal_first_decision_wins() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let mut case = executable(root.path(), Failure::None).await;
        case.approval.permission_mode = "drifted".into();
        approve(&case.harness, &case.approval);
        case.harness
            .session
            .run_work_recovery(startup(), &CancellationToken::new())
            .await
            .unwrap();
        let engine = RecoveryEngine::new(&case.harness.session);
        let proposal = engine.proposals().pop().unwrap();
        assert_eq!(proposal.state, ProposalState::Pending);
        assert_eq!(proposal.reason, ProposalReason::ApprovalBindingMismatch);
        let decide = |decision, decided_by| RecoveryDecision {
            proposal_id: proposal.proposal_id.clone(),
            expected_plan_hash: proposal.binding.plan_hash.clone(),
            decision,
            decided_by,
        };
        assert!(matches!(
            engine
                .decide(decide(ProposalDecision::Apply, Decider::System))
                .await,
            Err(RecoveryError::Unauthorized)
        ));
        assert_eq!(
            engine
                .decide(decide(ProposalDecision::Reject, Decider::User))
                .await
                .unwrap(),
            ProposalState::Rejected
        );
        assert_eq!(
            engine
                .decide(decide(ProposalDecision::Apply, Decider::User))
                .await
                .unwrap(),
            ProposalState::Rejected
        );
        assert_eq!(custom(&case.harness, RECOVERY_DECISION).len(), 1);
        assert_eq!(case.count.load(Ordering::SeqCst), 0);
        case.harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn f3_and_f12_dispatched_result_is_unknown_and_never_retried() {
    run(async {
        for trigger in [startup(), RecoveryTrigger::Reconnect { network_lost: true }] {
            let root = tempfile::tempdir().unwrap();
            let case = executable(root.path(), Failure::None).await;
            approve(&case.harness, &case.approval);
            dispatch(&case.harness, &case.approval);
            for _ in 0..2 {
                case.harness.session.run_work_recovery(trigger.clone(), &CancellationToken::new()).await.unwrap();
            }
            let header = current(&case.harness, &case.header).await;
            assert_eq!(header.state, WorkLifecycle::NeedsManualReconciliation);
            assert!(header.tip_run().unwrap().terminal_result().is_none());
            assert_eq!(dispatch_count(&case.harness), 1);
            assert_eq!(case.count.load(Ordering::SeqCst), 0);
            let unknown: Vec<_> = custom(&case.harness, APPROVAL_EXECUTION_CUSTOM_TYPE)
                .into_iter().filter(|entry| entry["phase"] == "outcome_unknown").collect();
            assert_eq!(unknown.len(), 1);
            assert_eq!(unknown[0]["data"]["outcomeUnknown"], true);
            assert!(unknown[0]["data"]["effectClass"].is_string());
            let branch = SessionManager::open(&case.child, None, None).unwrap().get_branch(None);
            assert!(branch.iter().any(|entry| matches!(entry, SessionEntry::Message(message)
                if matches!(&message.message, AgentMessage::Standard(Message::ToolResult(result))
                    if !result.is_error && result.details.as_ref().unwrap()["outcomeUnknown"] == true))));
            case.harness.cleanup();
        }
    }).await;
}

#[tokio::test]
async fn f4_durable_result_without_transcript_is_unreplayable_without_output() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let case = executable(root.path(), Failure::None).await;
        approve(&case.harness, &case.approval);
        dispatch(&case.harness, &case.approval);
        case.harness.append_custom_entry(APPROVAL_EXECUTION_CUSTOM_TYPE, Some(json!({
            "approvalId": case.approval.approval_id, "phase": "result", "data": {"status": "succeeded"}
        })));
        case.harness.session.run_work_recovery(startup(), &CancellationToken::new()).await.unwrap();
        assert_eq!(custom(&case.harness, RECOVERY_UNREPLAYABLE).len(), 1);
        assert_eq!(case.count.load(Ordering::SeqCst), 0);
        case.harness.cleanup();
    }).await;
}

#[tokio::test]
async fn f5_child_completion_is_committed_once() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let case = executable(root.path(), Failure::None).await;
        let header = current(&case.harness, &case.header).await;
        let work = header.active_run().unwrap();
        let mut child = SessionManager::open(&case.child, None, None).unwrap();
        let result = kiana_session_core::recovery::synthetic_failed_tool_result(
            &ToolCallRef {
                call_id: case.approval.tool_call_id.clone(),
                tool_name: "bash".into(),
            },
            128,
        );
        child.append_message(result).unwrap();
        let mut completion =
            WorkResult::interrupted(&work.request, "fixture", Some(case.child.clone()), 1, 2);
        completion.terminal = WorkTerminal::Success {
            output: Some(json!({"verified": 1})),
        };
        child
            .append_custom_entry("kiana.recovery.run_completion", Some(json!(completion)))
            .unwrap();
        drop(child);
        for _ in 0..2 {
            case.harness
                .session
                .run_work_recovery(startup(), &CancellationToken::new())
                .await
                .unwrap();
        }
        assert_eq!(
            current(&case.harness, &case.header)
                .await
                .tip_run()
                .unwrap()
                .terminal_result(),
            Some(&completion)
        );
        assert_eq!(case.count.load(Ordering::SeqCst), 0);
        case.harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn f7_dispatch_write_failure_is_fail_closed() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let case = executable(root.path(), Failure::None).await;
        approve(&case.harness, &case.approval);
        let plan = case
            .harness
            .session
            .preview_work_recovery(startup())
            .await
            .unwrap();
        assert!(
            plan.actions
                .iter()
                .any(|action| matches!(action, RecoveryAction::ResumeApprovedExecution { .. }))
        );
        block_journal(&case.parent);
        let result = RecoveryEngine::new(&case.harness.session)
            .apply(plan, &[], &CancellationToken::new())
            .await;
        unblock_journal(&case.parent);
        assert!(
            matches!(result, Err(RecoveryError::Storage(_))),
            "{result:?}"
        );
        assert_eq!(case.count.load(Ordering::SeqCst), 0);
        assert_eq!(dispatch_count(&case.harness), 0);
        case.harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn f8_result_write_failure_freezes_the_dispatched_work() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let case = executable(root.path(), Failure::Result).await;
        approve(&case.harness, &case.approval);
        let plan = case
            .harness
            .session
            .preview_work_recovery(startup())
            .await
            .unwrap();
        let result = RecoveryEngine::new(&case.harness.session)
            .apply(plan.clone(), &[], &CancellationToken::new())
            .await;
        unblock_journal(&case.parent);
        assert!(
            matches!(result, Err(RecoveryError::Storage(_))),
            "{result:?}"
        );
        assert_eq!(case.count.load(Ordering::SeqCst), 1);
        assert_eq!(dispatch_count(&case.harness), 1);
        assert_eq!(
            current(&case.harness, &case.header).await.state,
            WorkLifecycle::NeedsManualReconciliation
        );
        case.harness
            .session
            .run_work_recovery(startup(), &CancellationToken::new())
            .await
            .unwrap();
        assert!(
            custom(&case.harness, APPROVAL_EXECUTION_CUSTOM_TYPE)
                .iter()
                .any(|fact| {
                    fact["phase"] == "outcome_unknown" && fact["data"]["outcomeUnknown"] == true
                })
        );
        assert_eq!(case.count.load(Ordering::SeqCst), 1);
        case.harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn cancellation_is_propagated_and_stops_recovery() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let case = executable(root.path(), Failure::Cancel).await;
        approve(&case.harness, &case.approval);
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(matches!(
            case.harness
                .session
                .run_work_recovery(startup(), &cancelled)
                .await,
            Err(RecoveryError::Cancelled)
        ));
        assert_eq!(dispatch_count(&case.harness), 0);
        let during = CancellationToken::new();
        assert!(matches!(
            case.harness
                .session
                .run_work_recovery(startup(), &during)
                .await,
            Err(RecoveryError::Cancelled)
        ));
        assert!(during.is_cancelled());
        assert_eq!(
            current(&case.harness, &case.header).await.state,
            WorkLifecycle::NeedsManualReconciliation
        );
        assert_eq!(dispatch_count(&case.harness), 1);
        case.harness.cleanup();
    })
    .await;
}

#[test]
fn f6_g11_checkpoint_rejects_tampering_and_v2_is_only_a_hint() {
    let mut manager = SessionManager::in_memory("/tmp", None, None).unwrap();
    let first = manager.append_message(user_msg("one")).unwrap();
    let second = manager.append_message(assistant_msg("two")).unwrap();
    let checkpoint = work_context::WorkContextCheckpoint {
        work_uid: Some("stable-work".into()),
        work_id: "1".into(),
        summary: "summary".into(),
        covered_entry_ids: vec![first.clone(), second.clone()],
        created_at_ms: 1,
        policy_version: 2,
    };
    let work_id = kiana_session::subagent::WorkId(1);
    manager
        .append_custom_entry(
            work_context::WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE,
            Some(work_context::checkpoint_data(&checkpoint)),
        )
        .unwrap();
    let branch = manager.get_branch(None);
    assert!(
        work_context::unbound_work_checkpoint_hint(&branch, work_id, Some("stable-work"))
            .unwrap()
            .unbound
    );
    assert!(work_context::latest_work_checkpoint(&branch, work_id, Some("stable-work")).is_none());
    let bound = work_context::bind_work_checkpoint(&checkpoint, Some("run"), &branch).unwrap();
    assert_eq!(bound.base_entry_id, first);
    let mut payload = work_context::checkpoint_v3_data(&bound);
    manager
        .append_custom_entry(
            work_context::WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE,
            Some(payload.clone()),
        )
        .unwrap();
    let branch = manager.get_branch(None);
    assert_eq!(
        work_context::work_checkpoint_v3(branch.last().unwrap()),
        Some(bound)
    );
    assert!(work_context::latest_work_checkpoint(&branch, work_id, Some("stable-work")).is_some());
    payload["coveredDigest"] = json!("0".repeat(64));
    manager
        .append_custom_entry(
            work_context::WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE,
            Some(payload),
        )
        .unwrap();
    assert!(
        work_context::latest_work_checkpoint(
            &manager.get_branch(None),
            work_id,
            Some("stable-work")
        )
        .is_none()
    );
}

#[tokio::test]
async fn g9_reconciliation_is_cas_checked_and_preserves_retry_lineage() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let harness = open(root.path(), persistent_manager(root.path())).await;
        let session = &harness.session;
        let store = session.durable_work_store().unwrap();
        for (label, resolution, expected) in [
            ("executed", ReconciliationResolution::MarkExecuted {
                evidence: vec![EvidenceLocator::new(EvidenceSource::Execution, "manual receipt")],
            }, WorkLifecycle::Submitted),
            ("retry", ReconciliationResolution::MarkNotExecutedAndRetry { reason: "checked".into() }, WorkLifecycle::Open),
            ("abandon", ReconciliationResolution::Abandon { reason: "obsolete".into() }, WorkLifecycle::Closed),
        ] {
            let (header, mut request) = start_work(&harness, label).await;
            let frozen = store.set_work_state(&session.session_id(), header.work_id, &[WorkLifecycle::Running],
                WorkLifecycle::NeedsManualReconciliation).await.unwrap();
            for (revision, epoch) in [(frozen.revision - 1, frozen.owner_epoch), (frozen.revision, frozen.owner_epoch + 1)] {
                assert!(session.resolve_reconciliation(&header.work_uid, resolution.clone(), revision, epoch).await.is_err());
                assert_eq!(current(&harness, &header).await, frozen);
            }
            let resolved = session.resolve_reconciliation(&header.work_uid, resolution.clone(), frozen.revision, frozen.owner_epoch).await.unwrap();
            assert_eq!(resolved.state, expected);
            assert_eq!(resolved.reconciliation[0].resolution, resolution);
            let original = resolved.tip_run().unwrap();
            assert!(matches!(&original.terminal_result().unwrap().terminal, WorkTerminal::Failed { stop_reason: Some(reason), .. } if reason == "interrupted"));
            assert!(original.terminal_result().unwrap().acceptance.is_none());
            if expected == WorkLifecycle::Open {
                request.run_id = RunId::new("retried");
                store.begin_run(WorkRecord::new(request, session.session_id(), None, None, 1)).await.unwrap();
                assert_eq!(current(&harness, &header).await.active_run().unwrap().retried_from, Some(original.run_id.clone()));
            }
        }
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn g8_late_stale_epoch_receipt_is_archived_once_and_preserves_header() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let harness = open(root.path(), persistent_manager(root.path())).await;
        let (header, _) = start_work(&harness, "late-result").await;
        let before = current(&harness, &header).await;
        let run = before.tip_run().unwrap();
        let receipt = TerminalReceipt {
            work_uid: before.work_uid.clone(),
            work_id: before.work_id.0.to_string(),
            run_id: run.run_id.0.clone(),
            run_seq: run.run_seq,
            terminal: RunTerminalFact {
                terminal_seq: 1,
                kind: TerminalKind::Succeeded,
            },
            owner_epoch: before.owner_epoch - 1,
            challenges_acceptance: true,
            evidence: EvidenceLocator::new(EvidenceSource::Background, "stale receipt"),
        };
        let engine = RecoveryEngine::new(&harness.session);
        for _ in 0..2 {
            let archive = engine
                .on_late_result(receipt.clone())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(archive.reason, LateResultReason::StaleEpoch);
        }
        assert_eq!(custom(&harness, RECOVERY_LATE_RESULT).len(), 1);
        assert_eq!(current(&harness, &header).await, before);
        let status = kiana_session::panel_commands::execute_work_headless(
            &harness.session,
            &format!("status {}", header.work_id.0),
        )
        .await
        .unwrap();
        assert!(status.contains("late results archived: 1"));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn f16_dead_letter_survives_reopen_and_only_user_clears_it() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let manager = persistent_manager(root.path());
        let path = manager.get_session_file().unwrap().to_owned();
        let harness = open(root.path(), manager).await;
        let (header, request) = start_work(&harness, "crash-loop").await;
        let mut state = RecoveryState::default();
        let signature = CrashSignature {
            phase: RecoveryPhase::DanglingRepair,
            work_uid: header.work_uid.clone(),
            run_id: request.run_id.0.clone(),
            last_persisted_event_id: None,
            error_class: ErrorClass::Unknown,
        };
        assert!(state.guard.begin_attempt());
        state.guard.finish_failure(
            &signature,
            1,
            EvidenceLocator::new(EvidenceSource::Ledger, "first crash"),
        );
        assert!(state.guard.begin_attempt());
        harness.append_custom_entry(
            RECOVERY_STATE,
            Some(json!({
                "work_uid": header.work_uid, "run_id": request.run_id.0, "state": state,
            })),
        );
        harness.cleanup();
        let harness = open(
            root.path(),
            SessionManager::open(&path, None, None).unwrap(),
        )
        .await;
        let report = harness
            .session
            .run_work_recovery(startup(), &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(report.dead_letters[0].attempts, 2);
        assert_eq!(custom(&harness, RECOVERY_DEAD_LETTER).len(), 1);
        assert_eq!(
            current(&harness, &header).await.state,
            WorkLifecycle::NeedsManualReconciliation
        );
        assert!(
            harness
                .session
                .clear_recovery_dead_letter(&header.work_uid, Decider::AuthorizedHostPolicy)
                .await
                .is_err()
        );
        assert!(
            harness
                .session
                .clear_recovery_dead_letter(&header.work_uid, Decider::User)
                .await
                .unwrap()
        );
        harness.cleanup();
        let harness = open(
            root.path(),
            SessionManager::open(&path, None, None).unwrap(),
        )
        .await;
        let state = RecoveryEngine::new(&harness.session)
            .recovery_state(&header.work_uid, &request.run_id.0);
        assert_eq!(state.guard.recovery_attempts(), 0);
        assert!(state.guard.dead_letter().is_none());
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn f9_g13_retry_gate_persists_an_authorized_retry_and_clamps_clock_jumps() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let harness = open(root.path(), persistent_manager(root.path())).await;
        let (header, work) = start_work(&harness, "retry").await;
        let engine = RecoveryEngine::new(&harness.session);
        let (uid, run_id) = (&header.work_uid, &work.run_id.0);
        let prior = ActionFingerprint {
            tool: "read".into(),
            args_digest: "old".into(),
            target_resource: "fixture".into(),
        };
        let fresh = ActionFingerprint {
            args_digest: "new".into(),
            ..prior.clone()
        };
        let signal = ExternalSignal {
            kind: SignalKind::Test,
            event_ids: vec!["test-receipt".into()],
            digest: "external".into(),
        };
        let attribution = FailureAttribution {
            error_class: ErrorClass::Tool(ToolErrorKind::Transient),
            step_id: None,
            run_id: run_id.clone(),
            role: AttributionRole::Tool,
            tool: Some("read".into()),
            first_bad_event_id: "bad".into(),
            evidence_locator: EvidenceLocator::new(EvidenceSource::Execution, "bad"),
            confidence: AttributionConfidence::Observed,
            source: AttributionSource::Deterministic,
        };
        let cancel = CancellationToken::new();
        let gate = RetryGate {
            last_failed_action: Some(prior.clone()),
            ..Default::default()
        };
        engine
            .set_retry_gate(uid, run_id, gate.clone())
            .await
            .unwrap();
        assert!(matches!(
            engine
                .request_retry(
                    uid,
                    run_id,
                    RetryScope::Step,
                    &attribution,
                    None,
                    &fresh,
                    &cancel
                )
                .await,
            Err(RecoveryError::RetryBlocked(
                RetryBlocked::NoNewExternalSignal
            ))
        ));
        assert!(matches!(
            engine
                .request_retry(
                    uid,
                    run_id,
                    RetryScope::Step,
                    &attribution,
                    Some(&signal),
                    &prior,
                    &cancel
                )
                .await,
            Err(RecoveryError::RetryBlocked(RetryBlocked::RepeatedAction))
        ));
        let mut non_retryable = attribution.clone();
        non_retryable.error_class = ErrorClass::Unknown;
        assert!(matches!(
            engine
                .request_retry(
                    uid,
                    run_id,
                    RetryScope::Step,
                    &non_retryable,
                    Some(&signal),
                    &fresh,
                    &cancel
                )
                .await,
            Err(RecoveryError::RetryBlocked(RetryBlocked::NonRetryableError))
        ));
        let mut exhausted = gate;
        exhausted.budget.step = 3;
        engine
            .set_retry_gate(uid, run_id, exhausted.clone())
            .await
            .unwrap();
        assert!(matches!(
            engine
                .request_retry(
                    uid,
                    run_id,
                    RetryScope::Step,
                    &attribution,
                    Some(&signal),
                    &fresh,
                    &cancel
                )
                .await,
            Err(RecoveryError::RetryBlocked(RetryBlocked::ExhaustedBudget))
        ));
        exhausted.budget.step = 0;
        engine.set_retry_gate(uid, run_id, exhausted).await.unwrap();
        engine
            .request_retry(
                uid,
                run_id,
                RetryScope::Step,
                &attribution,
                Some(&signal),
                &fresh,
                &cancel,
            )
            .await
            .unwrap();
        assert_eq!(engine.recovery_state(uid, run_id).retry_gate.budget.step, 1);
        let backoff = BackoffKind::Provider.schedule(2, 500_000, 0);
        assert_eq!(backoff.remaining_ms(499_999), backoff.cap_ms);
        assert_eq!(backoff.remaining_ms(u64::MAX), backoff.cap_ms);
        assert_eq!(backoff.remaining_ms(backoff.next_earliest_ms), 0);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn f10_stale_writer_epoch_has_zero_recovery_writes() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let harness = open(root.path(), persistent_manager(root.path())).await;
        let (header, _) = start_work(&harness, "stale-writer").await;
        let before = current(&harness, &header).await;
        let entries = harness.session_entries();
        let facts = RecoveryFacts {
            now_ms: 100,
            trigger: startup(),
            approvals: Vec::new(),
            executions: Vec::new(),
            runs: Vec::new(),
            transcript: TranscriptFacts::default(),
            background: Vec::new(),
            lease: LeaseView {
                owned: true,
                owner_epoch: 1,
                current_owner_epoch: 2,
            },
        };
        let report = RecoveryEngine::new(&harness.session)
            .run(facts, &CancellationToken::new())
            .await
            .unwrap();
        assert!(
            report
                .diagnostics
                .contains(&RecoveryAudit::StaleOwnerEpoch {
                    observed: 1,
                    current: 2
                })
        );
        assert_eq!(harness.session_entries(), entries);
        assert_eq!(current(&harness, &header).await, before);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn f11_reconnect_finalizes_after_the_provider_retry_budget() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let harness = open(root.path(), persistent_manager(root.path())).await;
        let (header, work) = start_work(&harness, "provider-network").await;
        let engine = RecoveryEngine::new(&harness.session);
        let cancel = CancellationToken::new();
        let trigger = RecoveryTrigger::Reconnect { network_lost: true };
        for expected in 1..=3 {
            assert_eq!(engine.record_provider_network_attempt(&header.work_uid, &work.run_id.0, &cancel).await.unwrap(), expected);
            harness.session.run_work_recovery(trigger.clone(), &cancel).await.unwrap();
            let header = current(&harness, &header).await;
            if expected < 3 {
                assert!(header.active_run().is_some());
            } else {
                assert!(matches!(&header.tip_run().unwrap().terminal_result().unwrap().terminal,
                    WorkTerminal::Failed { stop_reason: Some(reason), .. } if reason == "interrupted_network"));
            }
        }
        harness.cleanup();
    }).await;
}

#[tokio::test]
async fn f13_f14_background_recovery_distinguishes_queued_and_dispatched_attempts() {
    use kiana_session::background::{
        BackgroundTaskJournal, BackgroundTaskRecord, BackgroundTaskStatus, DurableTaskJournal,
    };

    run(async {
        let root = tempfile::tempdir().unwrap();
        let mut options = continuity(root.path());
        options.background = true;
        let background_root = options.state_dir.join("background");
        let harness = create_harness(HarnessOptions {
            continuity: Some(options),
            session_manager: Some(persistent_manager(root.path())),
            ..Default::default()
        })
        .await;
        let journal = DurableTaskJournal::new(&background_root);
        for (task_id, status, attempts) in [
            ("queued", BackgroundTaskStatus::Queued, 0),
            ("dispatched", BackgroundTaskStatus::Running, 1),
        ] {
            journal
                .save(BackgroundTaskRecord {
                    version: 1,
                    task_id: task_id.to_owned(),
                    parent_session_id: harness.session.session_id(),
                    parent_turn_id: "fixture-turn".into(),
                    tool: "fixture".into(),
                    description: None,
                    status,
                    terminal_seq: 0,
                    terminal: None,
                    output_path: background_root
                        .join(format!("{task_id}.output"))
                        .display()
                        .to_string(),
                    output_bytes: 0,
                    output_truncated: false,
                    notified: false,
                    attempts,
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    pid: None,
                    process_start_token: None,
                    work_backed: false,
                    work_id: None,
                    run_id: None,
                    scope_work_id: None,
                    scope_work_uid: None,
                })
                .await
                .unwrap();
        }
        let cancel = CancellationToken::new();
        let first = harness
            .session
            .run_work_recovery(startup(), &cancel)
            .await
            .unwrap();
        assert!(
            first
                .diagnostics
                .contains(&RecoveryAudit::BackgroundOutcomeUnknown)
        );
        let manager = harness.session.background_task_manager().unwrap();
        let queued = manager.task("queued").await.unwrap().unwrap();
        assert_eq!(queued.terminal_seq, 1);
        assert_eq!(
            queued.terminal.unwrap().reason.as_deref(),
            Some("never_started")
        );
        let pending = harness.session.pending_background_notifications();
        harness
            .session
            .run_work_recovery(startup(), &cancel)
            .await
            .unwrap();
        assert_eq!(
            manager.task("queued").await.unwrap().unwrap().terminal_seq,
            1
        );
        assert_eq!(harness.session.pending_background_notifications(), pending);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn g5_proposals_apply_or_become_superseded_when_the_binding_changes() {
    run(async {
        for superseded in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut case = executable(root.path(), Failure::None).await;
            case.approval.permission_mode = "drifted".into();
            approve(&case.harness, &case.approval);
            case.harness
                .session
                .run_work_recovery(startup(), &CancellationToken::new())
                .await
                .unwrap();
            let engine = RecoveryEngine::new(&case.harness.session);
            let proposal = engine.proposals().pop().unwrap();
            if superseded {
                case.harness
                    .session
                    .durable_work_store()
                    .unwrap()
                    .set_work_state(
                        &case.harness.session.session_id(),
                        case.header.work_id,
                        &[WorkLifecycle::Running],
                        WorkLifecycle::AwaitingApproval,
                    )
                    .await
                    .unwrap();
            }
            let decision = RecoveryDecision {
                proposal_id: proposal.proposal_id,
                expected_plan_hash: proposal.binding.plan_hash,
                decision: ProposalDecision::Apply,
                decided_by: Decider::User,
            };
            let expected = if superseded {
                ProposalState::Superseded
            } else {
                ProposalState::Applied
            };
            assert_eq!(engine.decide(decision.clone()).await.unwrap(), expected);
            assert_eq!(engine.decide(decision).await.unwrap(), expected);
            assert_eq!(case.count.load(Ordering::SeqCst), 0);
            case.harness.cleanup();
        }
    })
    .await;
}

#[tokio::test]
async fn clean_zero_run_open_work_does_not_emit_input_incomplete() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let harness = open(root.path(), persistent_manager(root.path())).await;
        harness
            .session
            .create_work("brand new open work", Vec::new())
            .await
            .unwrap();
        let report = harness
            .session
            .run_work_recovery(startup(), &CancellationToken::new())
            .await
            .unwrap();
        assert!(
            !report
                .diagnostics
                .contains(&RecoveryAudit::RecoveryInputIncomplete),
            "clean zero-run Open work should not report RecoveryInputIncomplete: {report:?}"
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn resume_work_succeeds_after_mark_not_executed_and_retry_with_outcome_unknown_approval() {
    run(async {
        let root = tempfile::tempdir().unwrap();
        let case = executable(root.path(), Failure::None).await;
        approve(&case.harness, &case.approval);
        let session = &case.harness.session;
        case.harness.append_custom_entry(
            APPROVAL_EXECUTION_CUSTOM_TYPE,
            Some(json!({
                "approvalId": case.approval.approval_id,
                "phase": "outcome_unknown",
                "atMs": now_ms(),
                "data": {
                    "toolCallId": case.approval.tool_call_id,
                    "outcomeUnknown": true,
                },
            })),
        );
        let store = session.durable_work_store().unwrap();
        let frozen = store
            .set_work_state(
                &session.session_id(),
                case.header.work_id,
                &[WorkLifecycle::Running],
                WorkLifecycle::NeedsManualReconciliation,
            )
            .await
            .unwrap();
        let resolved = session
            .resolve_reconciliation(
                &frozen.work_uid,
                ReconciliationResolution::MarkNotExecutedAndRetry {
                    reason: "verified not executed".into(),
                },
                frozen.revision,
                frozen.owner_epoch,
            )
            .await
            .unwrap();
        assert_eq!(resolved.state, WorkLifecycle::Open);
        case.harness
            .set_responses(vec![kiana_ai::compat::FauxResponseStep::Message(
                faux_assistant_message("resumed ok", Default::default()),
            )]);
        let outcome = session
            .resume_work(case.header.work_id, "retry after reconciliation", None)
            .await
            .expect("resume_work should succeed after MarkNotExecutedAndRetry");
        assert!(matches!(
            outcome.result.terminal,
            WorkTerminal::Success { .. }
        ));
        case.harness.cleanup();
    })
    .await;
}
