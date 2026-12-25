//! P3：Approval Broker —— 持久 pending → 决定 → 同一 Run 恢复/失败。
//!
//! 全部用例走真实子代理 Work 路径（durable WorkStore + PermissionEngine Ask），
//! 不依赖 `--permission-mode bypass`，并断言拒绝/过期时工具不执行。

use crate::common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{JsonObject, StopReason};
use kiana_session::approval_broker::{
    ApprovalRecord, ApprovalStatus, fold_approvals, parse_decision,
};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::panel_commands::execute_headless;
use kiana_session::subagent::{
    SubagentRuntimeOptions, WorkApproval, WorkOptions, WorkStore, WorkTerminal,
};
use serde_json::json;

fn work_continuity(state_dir: &std::path::Path) -> ContinuityOptions {
    ContinuityOptions {
        execution: false,
        checkpoints: false,
        background: false,
        ..ContinuityOptions::new(state_dir)
    }
}

fn tool_call_message(name: &str, arguments: serde_json::Value) -> FauxResponseStep {
    let arguments: JsonObject = serde_json::from_value(arguments).expect("object");
    FauxResponseStep::Message(faux_assistant_message(
        faux_tool_call(name, arguments),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

fn text_message(text: &str) -> FauxResponseStep {
    FauxResponseStep::Message(faux_assistant_message(text, Default::default()))
}

fn interactive_options() -> WorkOptions {
    WorkOptions {
        approval: WorkApproval::Interactive,
        ..Default::default()
    }
}

async fn wait_for_pending(harness: &Harness) -> ApprovalRecord {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let pending = harness.session.pending_approvals(false).await;
            if let Some(view) = pending.first() {
                return view.record.clone();
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("no pending approval appeared")
}

#[tokio::test]
async fn approved_worker_continues_the_same_run_and_executes_once() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["read".to_string()]),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let store = harness.session.durable_work_store().expect("durable store");
        let work_options = WorkOptions {
            store: Some(store as Arc<dyn WorkStore>),
            ..interactive_options()
        };
        harness.set_responses(vec![
            tool_call_message("read", json!({"path": "/etc/hostname"})),
            text_message("approved result"),
        ]);

        let work = harness.session.spawn_named_subagent_with_work(
            "general-purpose",
            SubagentRuntimeOptions::default(),
            "read the host name".to_string(),
            None,
            work_options,
        );
        let driver = async {
            let record = wait_for_pending(&harness).await;
            let listed = execute_headless(&harness.session, "/work approvals")
                .await
                .expect("panel command")
                .expect("text");
            assert!(
                listed.contains(&record.approval_id) && listed.contains("pending"),
                "approvals output: {listed}"
            );
            let activity =
                execute_headless(&harness.session, &format!("/work runs {}", record.work_id))
                    .await
                    .unwrap()
                    .unwrap();
            assert!(
                activity.contains("pending=1") && activity.contains("approved=0"),
                "{activity}"
            );
            assert!(!activity.contains("/etc/hostname"), "{activity}");
            let output = execute_headless(
                &harness.session,
                &format!("/work approve {}", record.approval_id),
            )
            .await
            .expect("panel command")
            .expect("text");
            assert!(output.contains("approved_pending_execution"), "{output}");
            record
        };
        let (outcome, record) = tokio::join!(work, driver);
        let outcome = outcome.expect("work run");

        assert_eq!(outcome.result.terminal.status(), "success");
        assert_eq!(
            outcome.result.run_id.as_ref().map(|run| run.0.clone()),
            Some(record.run_id.clone()),
            "approval must resume the same Run"
        );
        assert_eq!(record.args_digest.len(), 64);
        assert!(!record.tool_call_id.is_empty());
        assert!(record.expires_at_ms > record.created_at_ms);
        assert_eq!(record.permission_mode, "workspace");

        let runs = harness
            .session
            .work_runs(kiana_session::subagent::WorkId(record.work_id))
            .await
            .expect("runs");
        assert_eq!(runs.len(), 1, "approval must not create a continuation Run");
        let activity =
            execute_headless(&harness.session, &format!("/work runs {}", record.work_id))
                .await
                .unwrap()
                .unwrap();
        assert!(
            activity.contains("approved=1") && activity.contains("pending=0"),
            "{activity}"
        );
        assert!(
            activity.contains(&record.run_id)
                && activity.contains("tools=1")
                && activity.contains("read · succeeded"),
            "{activity}"
        );
        assert!(
            !activity.contains("approved result") && !activity.contains("/etc/hostname"),
            "{activity}"
        );

        // 同一审批的后续拒绝不改变 first-wins 决定。
        let again = harness
            .session
            .deny_work(&record.approval_id, Some("late".to_string()))
            .await
            .expect("deny after approve");
        assert_eq!(again.status, ApprovalStatus::ApprovedPendingExecution);
        let decisions: Vec<_> = harness
            .session
            .session_manager()
            .get_entries()
            .iter()
            .filter_map(parse_decision)
            .filter(|decision| decision.approval_id == record.approval_id)
            .collect();
        assert_eq!(decisions.len(), 1, "first decision must win");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn denied_worker_fails_the_same_run_without_executing_the_tool() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let target = state.path().join("denied-side-effect.txt");
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["bash".to_string()]),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        let store = harness.session.durable_work_store().expect("durable store");
        let work_options = WorkOptions {
            store: Some(store as Arc<dyn WorkStore>),
            ..interactive_options()
        };
        harness.set_responses(vec![
            tool_call_message(
                "bash",
                json!({"command": format!("echo denied > {}", target.display())}),
            ),
            text_message("must not run"),
        ]);

        let work = harness.session.spawn_named_subagent_with_work(
            "general-purpose",
            SubagentRuntimeOptions {
                pm_assignment: true,
                ..Default::default()
            },
            "write outside the workspace".to_string(),
            None,
            work_options,
        );
        let driver = async {
            let record = wait_for_pending(&harness).await;
            let output = execute_headless(
                &harness.session,
                &format!("/work deny {} --reason user said no", record.approval_id),
            )
            .await
            .expect("panel command")
            .expect("text");
            assert!(output.contains("denied"), "{output}");
            record
        };
        let (outcome, record) = tokio::join!(work, driver);
        let outcome = outcome.expect("work run");

        assert!(
            !target.exists(),
            "denied tool must not execute its side effect"
        );
        assert!(
            outcome.store_error.is_none(),
            "a denial must finish the run exactly once: {:?}",
            outcome.store_error
        );
        assert!(matches!(&outcome.result.terminal,
            WorkTerminal::Failed { stop_reason: Some(reason), .. } if reason == "permission_denied"
        ));
        let activity =
            execute_headless(&harness.session, &format!("/work runs {}", record.work_id))
                .await
                .unwrap()
                .unwrap();
        assert!(
            activity.contains("denied=1") && activity.contains("stop=permission_denied"),
            "{activity}"
        );
        assert!(
            !activity.contains("user said no") && !activity.contains("denied-side-effect"),
            "{activity}"
        );
        assert_eq!(
            outcome.result.run_id.as_ref().map(|run| run.0.clone()),
            Some(record.run_id.clone())
        );
        // 拒绝后 Run 已落定终态；终止信号会取消后续工具执行（faux 队列里的第二条
        // 响应最多被一次已取消的请求取走，不构成工具执行）。
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn expired_approval_fails_the_same_run_and_is_persisted() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["read".to_string()]),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        harness.session.set_approval_ttl_ms(40);
        let store = harness.session.durable_work_store().expect("durable store");
        let work_options = WorkOptions {
            store: Some(store as Arc<dyn WorkStore>),
            ..interactive_options()
        };
        harness.set_responses(vec![
            tool_call_message("read", json!({"path": "/etc/hostname"})),
            text_message("must not run"),
        ]);

        let outcome = harness
            .session
            .spawn_named_subagent_with_work(
                "general-purpose",
                SubagentRuntimeOptions::default(),
                "read the host name".to_string(),
                None,
                work_options,
            )
            .await
            .expect("work run");

        assert!(matches!(
            outcome.result.terminal,
            WorkTerminal::Failed { .. }
        ));
        let views = harness.session.pending_approvals(true).await;
        let view = views.first().expect("approval record");
        assert_eq!(view.status, ApprovalStatus::Expired);
        let decision = view.decision.as_ref().expect("expired decision");
        assert_eq!(decision.decision.as_str(), "expired");
        assert_eq!(decision.decided_by, "policy");
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn pending_approval_is_visible_from_persisted_entries() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let harness = create_harness(HarnessOptions {
            initial_active_tool_names: Some(vec!["read".to_string()]),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;
        harness.session.set_approval_ttl_ms(60_000);
        let store = harness.session.durable_work_store().expect("durable store");
        let work_options = WorkOptions {
            store: Some(store as Arc<dyn WorkStore>),
            ..interactive_options()
        };
        harness.set_responses(vec![tool_call_message(
            "read",
            json!({"path": "/etc/hostname"}),
        )]);

        // 只推进到 pending，然后丢弃等待 future（模拟宿主退出）。
        let work = harness.session.spawn_named_subagent_with_work(
            "general-purpose",
            SubagentRuntimeOptions::default(),
            "read the host name".to_string(),
            None,
            work_options,
        );
        let record = tokio::select! {
            result = work => panic!("work finished before reaching pending approval: {result:?}"),
            record = wait_for_pending(&harness) => record,
        };

        let entries = harness.session.session_manager().get_entries();
        let folded = fold_approvals(&entries, record.created_at_ms);
        let view = folded
            .iter()
            .find(|view| view.record.approval_id == record.approval_id)
            .expect("approval survives in the session log");
        assert_eq!(view.status, ApprovalStatus::Pending);
        assert!(view.decision.is_none());

        // 审批未决时 resume 必须被拒绝，不能新建 continuation Run。
        let resume_error = harness
            .session
            .resume_work(
                kiana_session::subagent::WorkId(record.work_id),
                "continue".to_string(),
                None,
            )
            .await
            .expect_err("resume must be rejected while awaiting approval");
        assert!(
            resume_error.to_string().contains("awaiting approval"),
            "{resume_error}"
        );

        // 重启恢复：未决审批保留非终态，不被 RecoveryPlan/Fail 落定为中断。
        let report = harness
            .session
            .recover_work()
            .await
            .expect("recover")
            .expect("report");
        assert!(
            report
                .awaiting_approval
                .contains(&kiana_session::subagent::WorkId(record.work_id)),
            "pending approval must survive recovery: {report:?}"
        );
        assert!(report.terminalized.is_empty(), "{report:?}");
        harness.cleanup();
    })
    .await;
}
