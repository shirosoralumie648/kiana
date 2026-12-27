use super::*;
use crate::fleet::{AgentSnapshot, AgentStatus, TaskSpec};

fn id(value: u128) -> uuid::Uuid {
    uuid::Uuid::from_u128(value)
}

fn tree(
    agent_id: uuid::Uuid,
    parent_id: Option<uuid::Uuid>,
    status: AgentStatus,
    needs_approval: bool,
    work_uid: Option<&str>,
    children: Vec<AgentTree>,
) -> AgentTree {
    AgentTree {
        agent: AgentSnapshot {
            work_uid: work_uid.map(|uid| WorkUid(uid.to_owned())),
            agent_id,
            parent_id,
            role: "worker".into(),
            model: "test-model".into(),
            effective_thinking: "medium".into(),
            worktree: None,
            status,
            current_tool: None,
            elapsed_ms: 100,
            tokens: 0,
            cost_usd: 0.0,
            needs_approval,
            agent_revision: 0,
        },
        children,
    }
}

fn task(task_id: &str, owner: Option<uuid::Uuid>, completed: bool) -> FleetTask {
    FleetTask {
        spec: TaskSpec {
            id: task_id.into(),
            description: "test task".into(),
            depends_on: Vec::new(),
            write_scope: Vec::new(),
        },
        owner,
        completed,
        note: None,
    }
}

fn run(run_id: &str, work_uid: Option<&str>) -> WorkflowRunSummary {
    WorkflowRunSummary {
        run_id: run_id.into(),
        work_uid: work_uid.map(str::to_owned),
        status: "running".into(),
        node_id: Some("node-1".into()),
        message: None,
        outcome: None,
        graph_revision: 1,
    }
}

fn build(observation: &BackgroundObservation) -> BackgroundProjection {
    build_background_projection(ExecutionIdentity::for_session("session-1"), observation)
}

#[test]
fn parent_can_continue_while_background_runs_and_waits_counted_once() {
    let a = id(1);
    let b = id(2);
    let c = id(3);
    let d = id(4);
    let waiting = tree(d, Some(c), AgentStatus::Running, true, None, vec![]);
    let c_branch = tree(
        c,
        Some(a),
        AgentStatus::Running,
        false,
        None,
        vec![waiting.clone(), waiting],
    );
    let b_branch = tree(b, Some(a), AgentStatus::Running, false, None, vec![]);
    let root = tree(
        a,
        None,
        AgentStatus::Completed,
        false,
        None,
        vec![b_branch, c_branch],
    );
    let observation = BackgroundObservation {
        now_ms: 1_000,
        main_turn_active: false,
        include_unscoped_agents: true,
        readable: true,
        trees: vec![root],
        tasks: vec![
            task("task-b", Some(b), false),
            task("task-d", Some(d), false),
        ],
        ..Default::default()
    };

    let projection = build(&observation);

    assert!(projection.can_continue);
    assert!(!projection.main_turn_active);
    assert!(projection.keep_in_list);
    assert_eq!(projection.knowledge, BackgroundKnowledge::Known);
    assert_eq!(projection.running, Some(2));
    assert_eq!(projection.waiting_approval, Some(1));
    assert_eq!(projection.items.len(), 3);
    let waiting_item = projection
        .items
        .iter()
        .find(|item| item.agent_id == d.to_string())
        .expect("waiting grandchild");
    let c_id = c.to_string();
    assert_eq!(waiting_item.parent_id.as_deref(), Some(c_id.as_str()));
    assert_eq!(waiting_item.task_id.as_deref(), Some("task-d"));
    assert_eq!(waiting_item.depth, 2);
    assert!(waiting_item.needs_approval);
    assert_eq!(projection.summary, "可继续聊 · 2 个助手在跑 · 1 个等你确认");
    assert_eq!(projection.last_confirmed_at_ms, Some(1_000));
    let json = projection.to_canonical_json().expect("canonical json");
    let decoded: BackgroundProjection = serde_json::from_str(&json).expect("round trip");
    assert_eq!(decoded, projection);
}

#[test]
fn completion_rejection_and_cancel_remove_counts_without_ghosts() {
    let b = id(11);
    let c = id(12);
    let observation = |b_status, c_status, c_wait| BackgroundObservation {
        now_ms: 2_000,
        main_turn_active: false,
        include_unscoped_agents: true,
        readable: true,
        trees: vec![
            tree(b, None, b_status, false, None, vec![]),
            tree(c, None, c_status, c_wait, None, vec![]),
        ],
        ..Default::default()
    };

    let initial = build(&observation(
        AgentStatus::Running,
        AgentStatus::Running,
        true,
    ));
    assert_eq!(initial.running, Some(1));
    assert_eq!(initial.waiting_approval, Some(1));

    // B 完成后数字减少。
    let after_b = build(&observation(
        AgentStatus::Completed,
        AgentStatus::Running,
        true,
    ));
    assert_eq!(after_b.running, Some(0));
    assert_eq!(after_b.waiting_approval, Some(1));

    // C 拒绝审批或重试后不再处于等待确认，也不留下幽灵计数。
    let after_retry = build(&observation(
        AgentStatus::Completed,
        AgentStatus::Running,
        false,
    ));
    assert_eq!(after_retry.running, Some(1));
    assert_eq!(after_retry.waiting_approval, Some(0));
    assert!(after_retry.items.iter().all(|item| !item.needs_approval));

    // 取消和失败都属于终态，全部清空；不改写验收结论。
    for terminal in [AgentStatus::Cancelled, AgentStatus::Failed] {
        let finished = build(&observation(AgentStatus::Completed, terminal, true));
        assert_eq!(finished.running, Some(0));
        assert_eq!(finished.waiting_approval, Some(0));
        assert!(finished.items.is_empty());
        assert!(!finished.keep_in_list);
        assert_eq!(finished.summary, "可继续聊 · 没有后台任务");
        assert!(!finished.summary.contains("成功"));
        assert!(!finished.summary.contains("交付"));
    }
}

#[test]
fn detached_and_unscoped_work_do_not_keep_parent_busy() {
    let visible = id(21);
    let detached = id(22);
    let unscoped = id(23);
    let mut observation = BackgroundObservation {
        now_ms: 5_000,
        main_turn_active: false,
        include_unscoped_agents: false,
        visible_work_uids: ["w-visible".to_owned()].into_iter().collect(),
        detached_work_uids: ["w-detached".to_owned()].into_iter().collect(),
        readable: true,
        trees: vec![
            tree(
                visible,
                None,
                AgentStatus::Running,
                false,
                Some("w-visible"),
                vec![],
            ),
            tree(
                detached,
                None,
                AgentStatus::Running,
                false,
                Some("w-detached"),
                vec![],
            ),
            tree(unscoped, None, AgentStatus::Running, false, None, vec![]),
        ],
        workflow_runs: vec![
            run("run-visible", Some("w-visible")),
            run("run-detached", Some("w-detached")),
            run("run-unscoped", None),
        ],
        ..Default::default()
    };

    let work = build(&observation);
    assert_eq!(work.running, Some(1));
    assert_eq!(work.items.len(), 1);
    assert_eq!(work.items[0].agent_id, visible.to_string());
    assert_eq!(work.workflow_runs.len(), 1);
    assert_eq!(work.workflow_runs[0].run_id, "run-visible");
    assert_eq!(work.summary, "可继续聊 · 1 个助手在跑");

    // Agent 模式下无 Work 归属的 Agent 才属于当前对话。
    observation.include_unscoped_agents = true;
    let agents = build(&observation);
    assert_eq!(agents.running, Some(2));
    assert_eq!(agents.items.len(), 2);
    assert_eq!(agents.workflow_runs.len(), 2);
}

#[test]
fn unreadable_fleet_is_unknown_with_last_confirmation() {
    let observation = BackgroundObservation {
        now_ms: 2_000,
        last_confirmed_at_ms: Some(1_700_000_000_000),
        main_turn_active: false,
        readable: false,
        trees: vec![tree(
            id(31),
            None,
            AgentStatus::Running,
            false,
            None,
            vec![],
        )],
        ..Default::default()
    };

    let unknown = build(&observation);
    assert_eq!(unknown.knowledge, BackgroundKnowledge::Unknown);
    assert_eq!(unknown.running, None);
    assert_eq!(unknown.waiting_approval, None);
    assert!(unknown.items.is_empty());
    assert!(unknown.can_continue);
    assert!(unknown.keep_in_list);
    assert_eq!(unknown.last_confirmed_at_ms, Some(1_700_000_000_000));
    assert!(unknown.summary.contains("可继续聊"));
    assert!(unknown.summary.contains("后台状态未知"));
    assert!(unknown.summary.contains("最后确认 2023-11-14 22:13:20 UTC"));
    assert!(!unknown.summary.contains("0 个"));

    let never = build(&BackgroundObservation {
        now_ms: 2_000,
        last_confirmed_at_ms: None,
        readable: false,
        ..Default::default()
    });
    assert_eq!(never.knowledge, BackgroundKnowledge::Unknown);
    assert_eq!(never.last_confirmed_at_ms, None);
    assert!(never.summary.contains("尚未确认"));
    assert!(!never.summary.contains("0 个"));
}

#[test]
fn timestamps_format_epoch_and_leap_days() {
    assert_eq!(format_timestamp_ms(0), "1970-01-01 00:00:00 UTC");
    assert_eq!(
        format_timestamp_ms(951_782_400_000),
        "2000-02-29 00:00:00 UTC"
    );
}
