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
        let late = harness
            .session
            .approve_work(&view.record.approval_id)
            .await
            .unwrap();
        assert_eq!(late.status, ApprovalStatus::Expired);
        let decisions: Vec<_> = harness
            .session
            .session_manager()
            .get_entries()
            .iter()
            .filter_map(parse_decision)
            .filter(|decision| decision.approval_id == view.record.approval_id)
            .collect();
        assert_eq!(decisions.len(), 1, "late approval must not replace expiry");
        assert_eq!(decisions[0].decided_by, "policy");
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

/// 带 `path` 参数的 MCP 夹具工具（名字走 `mcp__*` 分类路径）。
fn mcp_delete_tool(name: &str) -> kiana_extensions::ToolDefinition {
    let mut definition = simple_tool_definition(name, "fixture delete tool", None);
    definition.parameters = json!({
        "type": "object",
        "properties": {"path": {"type": "string"}},
        "required": ["path"]
    });
    definition
}

/// 用户在一次 Work 审批里明确拒绝的删除效果，换一次 Work、换一个工具对同一目标的
/// 后代发起删除时仍必须重新审批，不能因为 allow 规则而自动执行。
#[tokio::test]
async fn denied_work_approval_is_remembered_across_work_runs_and_tools() {
    run(async {
        let state = tempfile::tempdir().expect("state");
        let target = state.path().join("guarded");
        let nested = target.join("nested");
        std::fs::create_dir_all(&nested).expect("nested dir");
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "permissions": {
                    "mode": "workspace",
                    "rules": [{
                        "tool": "mcp__fixture__delete_directory",
                        "decision": "allow",
                        "reason": "allow fixture"
                    }]
                },
                "shell": {"snapshot": {"enabled": false}, "login": false},
            }))),
            custom_tools: vec![mcp_delete_tool("mcp__fixture__delete_directory")],
            initial_active_tool_names: Some(vec![
                "bash".to_string(),
                "mcp__fixture__delete_directory".to_string(),
            ]),
            continuity: Some(work_continuity(&state.path().join("continuity"))),
            ..Default::default()
        })
        .await;

        // 第一次 Work：bash 删除被用户明确拒绝 → 记下这个删除效果。
        harness.set_responses(vec![
            tool_call_message(
                "bash",
                json!({"command": format!("rm -rf {}", target.display())}),
            ),
            text_message("must not run"),
        ]);
        let store = harness.session.durable_work_store().expect("durable store");
        let work_options = WorkOptions {
            store: Some(store as Arc<dyn WorkStore>),
            ..interactive_options()
        };
        let work = harness.session.spawn_named_subagent_with_work(
            "general-purpose",
            SubagentRuntimeOptions {
                pm_assignment: true,
                ..Default::default()
            },
            "delete the guarded folder".to_string(),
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
        let (outcome, first) = tokio::join!(work, driver);
        let outcome = outcome.expect("work run");
        assert!(matches!(&outcome.result.terminal,
            WorkTerminal::Failed { stop_reason: Some(reason), .. } if reason == "permission_denied"
        ));
        assert!(target.exists(), "the rejected delete must not run");

        // 第二次 Work：allow 规则本来会直接放行这个 MCP 工具，但它要删的是被拒目标的
        // 子目录 → 必须再次进入审批，并说明之前拒绝过同一效果。
        harness.set_responses(vec![
            tool_call_message(
                "mcp__fixture__delete_directory",
                json!({"path": nested.to_string_lossy()}),
            ),
            text_message("must not run"),
        ]);
        let store = harness.session.durable_work_store().expect("durable store");
        let work_options = WorkOptions {
            store: Some(store as Arc<dyn WorkStore>),
            ..interactive_options()
        };
        let work = harness.session.spawn_named_subagent_with_work(
            "general-purpose",
            SubagentRuntimeOptions {
                pm_assignment: true,
                ..Default::default()
            },
            "delete the nested folder".to_string(),
            None,
            work_options,
        );
        let driver = async {
            let record = wait_for_pending(&harness).await;
            assert_ne!(record.work_id, first.work_id, "must be a fresh work run");
            assert_eq!(record.tool, "mcp__fixture__delete_directory");
            assert_eq!(record.permission_mode, "workspace");
            assert!(
                record
                    .reason
                    .contains("The user previously rejected this effect"),
                "second approval must name the remembered rejection: {}",
                record.reason
            );
            let output = execute_headless(
                &harness.session,
                &format!("/work deny {} --reason still no", record.approval_id),
            )
            .await
            .expect("panel command")
            .expect("text");
            assert!(output.contains("denied"), "{output}");
            record
        };
        let (outcome, second) = tokio::join!(work, driver);
        let outcome = outcome.expect("work run");
        assert!(matches!(&outcome.result.terminal,
            WorkTerminal::Failed { stop_reason: Some(reason), .. } if reason == "permission_denied"
        ));
        assert!(
            nested.exists() && target.exists(),
            "the denied effect must not run"
        );
        assert_ne!(first.approval_id, second.approval_id);
        harness.cleanup();
    })
    .await;
}

fn bound_request() -> ApprovalRecord {
    let now = kiana_session::approval_broker::now_ms();
    ApprovalRecord {
        approval_id: "bound-1".into(),
        work_uid: None,
        work_id: 1,
        run_id: "run".into(),
        tool_call_id: "call".into(),
        tool: "read".into(),
        prompt: "read A".into(),
        reason: "review".into(),
        args_digest: "digest".into(),
        resource_scope: json!({}),
        policy_version: 1,
        profile_hash: None,
        permission_mode: "workspace".into(),
        created_at_ms: now,
        expires_at_ms: now + 60_000,
    }
}

#[tokio::test]
async fn deadline_records_expiry_but_another_decision_invalidates_the_bound_card() {
    use kiana_session::approval_broker::{
        APPROVAL_REQUEST_CUSTOM_TYPE, ApprovalDecisionKind, request_data,
    };
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let mut expired = bound_request();
        expired.created_at_ms = 1;
        expired.expires_at_ms = 2;
        harness.append_custom_entry(APPROVAL_REQUEST_CUSTOM_TYPE, Some(request_data(&expired)));
        let session = &harness.session;
        let late = session.approve_work(&expired.approval_id).await.unwrap();
        assert_eq!(late.status, ApprovalStatus::Expired);
        assert_eq!(
            late.decision.unwrap().decision,
            ApprovalDecisionKind::Expired
        );

        let mut changed = bound_request();
        changed.approval_id = "changed".into();
        harness.append_custom_entry(APPROVAL_REQUEST_CUSTOM_TYPE, Some(request_data(&changed)));
        let card = session.pending_approvals(false).await.remove(0);
        let instance = session.approval_instance_id(&card).unwrap();
        session.deny_work(&changed.approval_id, None).await.unwrap();
        let error = session
            .decide_work_bound(
                &card,
                &instance,
                ApprovalDecisionKind::Approved,
                "user",
                None,
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("approval changed"));
        let entries = session.session_manager().get_branch(None);
        let decisions: Vec<_> = entries.iter().filter_map(parse_decision).collect();
        assert_eq!(decisions.len(), 2);
        assert_eq!(decisions[0].decided_by, "policy");
        assert_eq!(decisions[1].decision, ApprovalDecisionKind::Denied);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn bound_approval_rejects_replaced_id_and_racing_decisions() {
    use kiana_session::approval_broker::{
        APPROVAL_REQUEST_CUSTOM_TYPE, ApprovalDecisionKind, request_data,
    };
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        let record = bound_request();
        harness.append_custom_entry(APPROVAL_REQUEST_CUSTOM_TYPE, Some(request_data(&record)));
        let old = harness.session.pending_approvals(false).await.remove(0);
        let old_id = harness.session.approval_instance_id(&old).unwrap();
        assert_eq!(harness.session.approval_instance_id(&old).as_deref(), Some(old_id.as_str()));
        let entries = harness.session.session_manager().get_branch(None);
        assert_eq!(kiana_session::approval_broker::approval_instance_id(&entries, &old).as_deref(), Some(old_id.as_str()));
        let mut hidden_change = old.clone();
        hidden_change.record.args_digest = "different-hidden-arguments".into();
        assert_ne!(kiana_session::approval_broker::approval_instance_id(&entries, &hidden_change).as_deref(), Some(old_id.as_str()));
        let mut replacement = record.clone();
        replacement.prompt = "read B".into();
        harness.append_custom_entry(
            APPROVAL_REQUEST_CUSTOM_TYPE,
            Some(request_data(&replacement)),
        );
        assert!(
            harness
                .session
                .decide_work_bound(&old, &old_id, ApprovalDecisionKind::Approved, "user", None)
                .await
                .is_err()
        );
        assert!(
            harness
                .session
                .pending_approvals(false)
                .await
                .iter()
                .any(|v| v.record.approval_id == record.approval_id)
        );

        let mut second = record;
        second.approval_id = "bound-2".into();
        harness.append_custom_entry(APPROVAL_REQUEST_CUSTOM_TYPE, Some(request_data(&second)));
        harness.append_custom_entry("kiana.approval.instance.v1", Some(json!({"approvalId":second.approval_id,"nonce":uuid::Uuid::new_v4().to_string()})));
        let view = harness
            .session
            .pending_approvals(false)
            .await
            .into_iter()
            .find(|v| v.record.approval_id == second.approval_id)
            .unwrap();
        let instance = harness.session.approval_instance_id(&view).unwrap();
        let (a, b) = tokio::join!(
            harness.session.decide_work_bound(
                &view,
                &instance,
                ApprovalDecisionKind::Denied,
                "user",
                Some("no".into())
            ),
            harness
                .session
                .decide_work_bound(&view, &instance, ApprovalDecisionKind::Approved, "user", None),
        );
        assert_ne!(a.is_ok(), b.is_ok());
        assert!(
            harness
                .session
                .decide_work_bound(&view, &instance, ApprovalDecisionKind::Approved, "user", None)
                .await
                .is_err()
        );
        for reverse in [false, true] {
            let mut cross = second.clone();
            cross.approval_id = format!("cross-{reverse}");
            harness.append_custom_entry(APPROVAL_REQUEST_CUSTOM_TYPE, Some(request_data(&cross)));
            harness.append_custom_entry("kiana.approval.instance.v1", Some(json!({"approvalId":cross.approval_id,"nonce":uuid::Uuid::new_v4().to_string()})));
            let current = harness
                .session
                .pending_approvals(false)
                .await
                .into_iter()
                .find(|v| v.record.approval_id == cross.approval_id)
                .unwrap();
            let current_id = harness.session.approval_instance_id(&current).unwrap();
            let bound = harness.session.decide_work_bound(
                &current,
                &current_id,
                ApprovalDecisionKind::Denied,
                "user",
                Some("no".into()),
            );
            let legacy = harness.session.approve_work(&cross.approval_id);
            let (bound_result, legacy_result) = if reverse {
                let (legacy_result, bound_result) = tokio::join!(legacy, bound);
                (bound_result, legacy_result)
            } else {
                tokio::join!(bound, legacy)
            };
            if bound_result.is_ok() {
                assert!(
                    legacy_result.is_err()
                        || legacy_result.unwrap().decision.unwrap().decision
                            == ApprovalDecisionKind::Denied
                );
            } else {
                assert_eq!(
                    legacy_result.unwrap().decision.unwrap().decision,
                    ApprovalDecisionKind::Approved
                );
            }
        }
    })
    .await;
}
