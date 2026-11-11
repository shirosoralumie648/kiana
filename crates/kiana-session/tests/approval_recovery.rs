//! APR-02：审批执行阶段记录与重启对账。
//!
//! 模拟“已批准、dispatch 已写、进程在执行中崩溃”的持久状态：恢复必须写
//! `outcome_unknown`、把 Work 置为 `NeedsManualReconciliation`，且不自动重放。

mod common;

use std::path::Path;

use common::*;
use kiana_session::approval_broker::{
    APPROVAL_POLICY_VERSION, ApprovalDecisionKind, ApprovalDecisionRecord, ApprovalRecord,
    decision_data, request_data,
};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::subagent::work_store::WorkLifecycle;
use kiana_session::subagent::{
    RunId, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval, WorkId, WorkMode, WorkRecord,
    WorkRecovery, WorkRequest, WorkStore,
};

fn work_continuity(state_dir: &Path) -> ContinuityOptions {
    ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..ContinuityOptions::new(state_dir)
    }
}

fn request(work_id: WorkId) -> WorkRequest {
    WorkRequest {
        protocol: WORK_PROTOCOL_VERSION,
        work_id,
        run_id: RunId::new("run-approval-recovery"),
        plan_id: None,
        profile: "general-purpose".to_string(),
        prompt: "run a gated command".to_string(),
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
        resumable: false,
        profile_hash: None,
    }
}

#[tokio::test]
async fn dispatch_without_result_becomes_manual_reconciliation_after_restart() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let header = harness
            .session
            .create_work("gated work", vec!["file:artifact.txt exists".to_string()])
            .await
            .expect("create work");
        let store = harness.session.durable_work_store().expect("store");
        let request = request(header.work_id);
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
            .set_work_state(
                &harness.session.session_id(),
                header.work_id,
                &[WorkLifecycle::Running],
                WorkLifecycle::AwaitingApproval,
            )
            .await
            .expect("awaiting approval");

        let approval_id = "approval-recovery-1".to_string();
        let record = ApprovalRecord {
            approval_id: approval_id.clone(),
            work_uid: Some(header.work_uid.clone()),
            work_id: header.work_id.0,
            run_id: request.run_id.0.clone(),
            tool_call_id: "call-gated".to_string(),
            tool: "bash".to_string(),
            prompt: "run a gated command".to_string(),
            reason: "command requires approval".to_string(),
            args_digest: "a".repeat(64),
            resource_scope: serde_json::json!({"cwd": "/tmp"}),
            policy_version: APPROVAL_POLICY_VERSION,
            profile_hash: None,
            permission_mode: "workspace".to_string(),
            created_at_ms: 1,
            expires_at_ms: 2,
        };
        harness.append_custom_entry("kiana.approval.request", Some(request_data(&record)));
        harness.append_custom_entry(
            "kiana.approval.decision",
            Some(decision_data(&ApprovalDecisionRecord {
                approval_id: approval_id.clone(),
                decision: ApprovalDecisionKind::Approved,
                decided_by: "user".to_string(),
                decided_at_ms: 2,
                reason: None,
            })),
        );
        // 只有 dispatch，没有 result：模拟执行中进程崩溃。
        harness.append_custom_entry(
            "kiana.approval.execution",
            Some(serde_json::json!({
                "approvalId": approval_id,
                "phase": "dispatch",
                "atMs": 3,
                "data": {"tool": "bash", "toolCallId": "call-gated"},
            })),
        );

        let report = harness
            .session
            .recover_work()
            .await
            .expect("recover work")
            .expect("report");
        assert!(
            report.needs_reconciliation.contains(&header.work_id),
            "{report:?}"
        );
        let header = harness
            .session
            .work_headers()
            .await
            .expect("headers")
            .into_iter()
            .find(|header| header.work_id == report.needs_reconciliation[0])
            .expect("header");
        assert_eq!(
            header.state,
            WorkLifecycle::NeedsManualReconciliation,
            "{header:?}"
        );
        let text = serde_json::to_string(&harness.session.session_manager().get_entries())
            .expect("entries json");
        assert!(text.contains("outcome_unknown"), "{text}");
        // 恢复不得自动批准/自动重放：没有第二个 Run 被创建。
        assert_eq!(
            harness
                .session
                .work_runs(header.work_id)
                .await
                .unwrap()
                .len(),
            1
        );
        harness.cleanup();
    })
    .await;
}
