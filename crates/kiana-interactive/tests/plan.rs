use kiana_interactive::workbench::review;

use kiana_session_core::work_protocol::{
    commands::{WorkCommand, WorkCommandRequest},
    errors::{ErrorCode, ProtocolError},
    foreground::WorkLifecycle,
    hello::Limits,
    partitions::{
        GoalContract, PlanDiff, PlanDiffParams, PlanFrontier, PlanNodeState, PlanNodeView,
        ProgressView, WorkHeader,
    },
};
use review::plan::{MAX_REVISIONS, PLAN_ACTIONS, PlanView};
use review::{ReviewAction, work_command_request};
use serde_json::json;

fn header() -> WorkHeader {
    WorkHeader {
        work_uid: "work-1".into(),
        revision: 19,
        owner_epoch: 4,
        contract_hash: "contract-hash".into(),
        lifecycle: WorkLifecycle::Submitted.into(),
        reference: "work/ref".into(),
        goal_contract: GoalContract {
            objective: "Preserve output".into(),
            intent_revision: 1,
            must_not: vec![],
        },
    }
}

fn frontier() -> PlanFrontier {
    PlanFrontier {
        work_uid: "work-1".into(),
        graph_rev: 10,
        graph_hash: "graph-hash".into(),
        nodes: vec![
            PlanNodeView {
                node_id: "node-1".into(),
                title: "Analyze\x1b[31m".into(),
                state: PlanNodeState::Complete.into(),
                prerequisites: vec![],
                child_work_uid: None,
            },
            PlanNodeView {
                node_id: "node-2".into(),
                title: "Implement".into(),
                state: PlanNodeState::Ready.into(),
                prerequisites: vec!["node-1".into()],
                child_work_uid: Some("child".into()),
            },
        ],
        progress: ProgressView {
            completed: 1,
            total: 2,
            blocked: 0,
        },
    }
}

#[test]
fn frontier_fields_bind_every_node() {
    let frontier = frontier();
    let view = PlanView {
        frontier: &frontier,
        limits: &Limits::default(),
    };
    let output = view.render_frontier();
    let rows: Vec<_> = output
        .lines()
        .filter(|line| line.starts_with("node-"))
        .collect();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| row.contains("graph_rev: 10 · graph_hash: graph-hash"))
    );
    assert!(!output.contains('\x1b'));
    insta::assert_snapshot!("frontier", output);
}

#[test]
fn diff_request_and_utf8_truncation_with_summary() {
    let frontier = frontier();
    let limits = Limits {
        diff_bytes: 19,
        ..Default::default()
    };
    let view = PlanView {
        frontier: &frontier,
        limits: &limits,
    };
    let params = PlanDiffParams {
        work_uid: "work-1".into(),
        from_revision: 9,
        to_revision: 10,
        page: Default::default(),
    };
    let wire = view.diff_request("rpc", &params).unwrap();
    assert_eq!(wire.method, "plan.diff");
    assert_eq!(wire.decode_params::<PlanDiffParams>().unwrap(), params);
    let mut node = frontier.nodes[0].clone();
    node.title = "多字节计划文本".repeat(100);
    let diff = PlanDiff {
        from_revision: 9,
        to_revision: 10,
        added: vec![node],
        removed: vec!["node-0".into()],
        changed: vec![frontier.nodes[1].clone()],
        truncated: false,
        summary_ref: Some("summary/1\x1b[31m".into()),
    };
    let output = view.render_diff(&diff);
    assert!(output.contains("1 added, 1 removed, 1 changed"));
    assert!(output.contains("diff_bytes: 19"));
    assert!(output.contains("summary_ref: summary/1"));
    assert!(output.lines().last().unwrap().len() <= 19);
    assert!(!output.contains('\x1b'));
}

#[test]
fn all_plan_writes_bind_graph_cas_and_reject_missing_hash_locally() {
    let header = header();
    let mut frontier = frontier();
    let limits = Limits::default();
    {
        let view = PlanView {
            frontier: &frontier,
            limits: &limits,
        };
        for action in PLAN_ACTIONS {
            let command = match view
                .begin_action(action, &header, json!({}), "write")
                .unwrap()
            {
                ReviewAction::Ready(command) => command,
                ReviewAction::Confirm(mut confirmation) => {
                    assert_eq!(view.confirm(&mut confirmation, &header).unwrap(), None);
                    view.confirm(&mut confirmation, &header).unwrap().unwrap()
                }
            };
            let wire = work_command_request("rpc", &command).unwrap();
            assert_eq!(wire.method, "work.command");
            let sent: WorkCommandRequest = wire.decode_params().unwrap();
            assert_eq!(sent.command, action);
            assert_eq!(sent.expected_graph_rev, Some(10));
            assert_eq!(sent.graph_hash.as_deref(), Some("graph-hash"));
            assert_eq!(sent.expected_revision, Some(19));
            assert_eq!(sent.expected_owner_epoch, Some(4));
        }
    }
    frontier.graph_hash = " ".into();
    let view = PlanView {
        frontier: &frontier,
        limits: &limits,
    };
    for action in PLAN_ACTIONS {
        assert!(matches!(
            view.begin_action(action, &header, json!({}), "write"),
            Err(ErrorCode::InvalidParams)
        ));
    }
}

#[test]
fn graph_cas_conflict_shows_server_current() {
    let conflict = ProtocolError::with_data(
        ErrorCode::Conflict,
        json!({
            "current": {"graph_rev": 11, "graph_hash": "new-hash\x1b[31m", "revision": 20}
        }),
    );
    let output = PlanView::render_conflict(&conflict).unwrap();
    assert!(output.contains("E_CONFLICT"));
    assert!(output.contains("current.graph_rev: 11"));
    assert!(output.contains("current.graph_hash: new-hash"));
    assert!(!output.contains('\x1b'));
    assert!(PlanView::render_conflict(&ProtocolError::new(ErrorCode::InvalidParams)).is_none());
}

#[test]
fn force_accept_and_change_goal_need_two_confirmations() {
    let header = header();
    let frontier = frontier();
    let limits = Limits::default();
    let view = PlanView {
        frontier: &frontier,
        limits: &limits,
    };
    for action in [WorkCommand::PlanForceAccept, WorkCommand::PlanChangeGoal] {
        let ReviewAction::Confirm(mut confirmation) = view
            .begin_action(
                action,
                &header,
                json!({"goal": "Keep existing API", "max_revisions": 99}),
                "write",
            )
            .unwrap()
        else {
            panic!("missing confirmation")
        };
        assert!(confirmation.render().contains("Confirm 1/2"));
        assert_eq!(view.confirm(&mut confirmation, &header).unwrap(), None);
        assert!(confirmation.render().contains("Confirm 2/2"));
        let request = view.confirm(&mut confirmation, &header).unwrap().unwrap();
        assert_eq!(request.payload["confirm"], true);
        if action == WorkCommand::PlanForceAccept {
            assert_eq!(request.payload["max_revisions"], MAX_REVISIONS);
        } else {
            assert_eq!(request.payload["goal"], "Keep existing API");
        }
        assert_eq!(view.confirm(&mut confirmation, &header).unwrap(), None);
    }
}

#[test]
fn changing_graph_or_cancelling_confirmation_emits_nothing() {
    let header = header();
    let frontier = frontier();
    let limits = Limits::default();
    let view = PlanView {
        frontier: &frontier,
        limits: &limits,
    };
    let prepare = || {
        let ReviewAction::Confirm(confirmation) = view
            .begin_action(WorkCommand::PlanChangeGoal, &header, json!({}), "write")
            .unwrap()
        else {
            panic!("missing confirmation")
        };
        confirmation
    };
    let mut confirmation = prepare();
    assert_eq!(view.confirm(&mut confirmation, &header).unwrap(), None);
    let updated = PlanFrontier {
        graph_hash: "updated".into(),
        ..frontier.clone()
    };
    let updated_view = PlanView {
        frontier: &updated,
        limits: &limits,
    };
    assert_eq!(
        updated_view.confirm(&mut confirmation, &header),
        Err(ErrorCode::Conflict)
    );
    assert_eq!(view.confirm(&mut confirmation, &header).unwrap(), None);
    let mut confirmation = prepare();
    confirmation.cancel();
    assert_eq!(view.confirm(&mut confirmation, &header).unwrap(), None);
}
