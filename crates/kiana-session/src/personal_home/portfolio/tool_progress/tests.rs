use super::*;

const MCP: &str = "mcp__test_runner__run_suite";

fn start(id: &str, tool: &str) -> AgentEvent {
    AgentEvent::ToolExecutionStart {
        tool_call_id: id.into(),
        tool_name: tool.into(),
        args: json!({}),
    }
}

fn finish(id: &str, failed: bool) -> AgentEvent {
    AgentEvent::ToolExecutionEnd {
        tool_call_id: id.into(),
        tool_name: MCP.into(),
        result: json!({"isError":failed}),
        is_error: failed,
        duration_ms: Some(10.0),
    }
}

fn update(id: &str, phase: &str, count: Option<(u64, u64)>) -> AgentEvent {
    AgentEvent::ToolExecutionUpdate {
        tool_call_id: id.into(),
        tool_name: MCP.into(),
        args: json!({"command":"private fixture argument"}),
        partial_result: json!({"details":{"workProgress":{
            "source":"mcp","phase":phase,"current":count.map(|(n,_)| n),
            "total":count.map(|(_,total)| total)
        }}, "content":[{"type":"text","text":"private fixture output"}]}),
    }
}

fn ticket(run: &str) -> Ticket {
    Ticket {
        id: uuid::Uuid::new_v4().to_string(),
        project: "project".into(),
        binding: "fixture".into(),
        created_at_ms: 100,
        updated_at_ms: 100,
        objective: "Use the fixture".into(),
        acceptance_criteria: vec![],
        objective_item: None,
        check_items: vec![],
        opinions: vec![],
        origin: Vec::new(),
        delivery: None,
        after: vec![],
        charter: None,
        outdated: false,
        state: State::Running,
        reserved_run_id: Some(run.into()),
        receipt: Some(Receipt {
            work_id: 17,
            work_uid: "work-fixture".into(),
            run_id: None,
            lifecycle: "open".into(),
            evidence: 0,
            phase: None,
            progress: None,
        }),
        receipt_history: Vec::new(),
        site_check: None,
        assignment: None,
        device: None,
    }
}

fn assert_unknown(view: Value) {
    assert_eq!(view["status"], "unknown");
    assert!(view["current"].is_null() && view["total"].is_null());
}

#[test]
fn counts_are_idempotent_and_stop_at_the_first_contradiction() {
    for conflicting in [(3, 10), (4, 11)] {
        let mut run = Tracker::default();
        assert!(
            run.observe(&update("a", "running", Some((2, 10))), false, 100)
                .is_none()
        );
        assert!(run.observe(&start("a", MCP), false, 101).is_none());
        let first = run
            .observe(&update("a", "running", Some((4, 10))), false, 102)
            .unwrap();
        assert_eq!(first.count, Some((4, 10)));
        assert!(
            run.observe(&update("a", "running", Some((4, 10))), false, 112)
                .is_none()
        );
        assert_eq!(run.latest.as_ref().unwrap().updated_at_ms, 102);
        let invalid = run
            .observe(&update("a", "running", Some(conflicting)), false, 113)
            .unwrap();
        assert_eq!((invalid.phase, invalid.count), (Phase::Inconsistent, None));
        assert!(
            run.observe(&update("a", "running", Some((5, 10))), false, 114)
                .is_none()
        );
    }
}

#[test]
fn a_phase_and_full_count_both_wait_for_the_terminal_result() {
    let mut run = Tracker::default();
    run.observe(&start("a", MCP), false, 100);
    let phase = run
        .observe(&update("a", "finalizing", None), false, 101)
        .unwrap();
    assert_eq!((phase.phase, phase.count), (Phase::Finalizing, None));
    let full = run
        .observe(&update("a", "finalizing", Some((10, 10))), false, 102)
        .unwrap();
    assert_eq!(
        (full.phase, full.count),
        (Phase::Finalizing, Some((10, 10)))
    );
    let settled = run.observe(&finish("a", true), false, 103).unwrap();
    assert_eq!((settled.phase, settled.count), (Phase::Settling, None));
    assert!(
        run.observe(&update("a", "finalizing", Some((10, 10))), false, 104)
            .is_none()
    );
}

#[test]
fn cancellation_and_new_calls_cannot_reuse_old_counts() {
    let mut run = Tracker::default();
    run.observe(&start("one", MCP), false, 100);
    assert!(
        run.observe(&update("unrelated", "running", Some((1, 10))), false, 101)
            .is_none()
    );
    let first = run
        .observe(&update("one", "running", Some((9, 10))), false, 102)
        .unwrap();
    run.observe(&finish("one", true), false, 103);
    run.observe(&start("two", MCP), false, 104);
    let second = run
        .observe(&update("two", "running", Some((1, 10))), false, 105)
        .unwrap();
    assert_ne!(first.call, second.call);
    assert_eq!(second.count, Some((1, 10)));
    let stopped = run
        .observe(&update("two", "running", Some((2, 10))), true, 106)
        .unwrap();
    assert_eq!(stopped.phase, Phase::Settling);
    assert!(
        run.observe(&update("two", "running", Some((3, 10))), false, 107)
            .is_none()
    );
}

#[test]
fn projection_hides_expired_and_mismatched_runs_without_changing_the_ticket() {
    let root = tempfile::tempdir().unwrap();
    private_directory(&directory(root.path())).unwrap();
    let mut ticket = ticket("run-076a3684-9335-4d2c-a957-b0647ecf92b8");
    let id = file(root.path(), &ticket).unwrap();
    assert_unknown(view(root.path(), &ticket, 100).unwrap());
    let snapshot = Snapshot {
        run_id: ticket.reserved_run_id.clone().unwrap(),
        work_id: 17,
        attempt: 1,
        signal: Signal {
            call: 1,
            phase: Phase::Running,
            count: Some((4, 10)),
            updated_at_ms: 200,
        },
    };
    persist(&id, &snapshot).unwrap();
    let bytes = private_bytes(&id, SNAPSHOT_LIMIT).unwrap();
    assert!(bytes.len() <= 192, "extra bytes: {}", bytes.len());
    let current = view(root.path(), &ticket, 200 + STALE_MS - 1).unwrap();
    assert_eq!(current["current"], 4);
    let stale = view(root.path(), &ticket, 200 + STALE_MS).unwrap();
    assert_eq!(stale, json!({"status":"stale","updatedAtMs":200}));
    assert_eq!(view(root.path(), &ticket, 199).unwrap()["status"], "stale");
    ticket.reserved_run_id = Some("run-67fe5954-e61e-41aa-b615-b037375a84aa".into());
    assert_unknown(view(root.path(), &ticket, 200).unwrap());
    ticket.state = State::Failed;
    assert!(view(root.path(), &ticket, 200).is_none());
    ticket.state = State::Cancelled;
    assert!(view(root.path(), &ticket, 200).is_none());
}

#[tokio::test]
async fn writer_finishes_cleanup_before_the_worker_exits() {
    let root = tempfile::tempdir().unwrap();
    private_directory(&directory(root.path())).unwrap();
    let ticket = ticket("run-076a3684-9335-4d2c-a957-b0647ecf92b8");
    let path = file(root.path(), &ticket).unwrap();
    let writer = Writer::open(root.path(), &ticket, WorkId(17)).unwrap();
    writer.sink.shared.output.send_replace(Some(Signal {
        call: 1,
        phase: Phase::Running,
        count: Some((4, 10)),
        updated_at_ms: 200,
    }));
    tokio::time::timeout(Duration::from_secs(2), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let next_ticket = Ticket {
        reserved_run_id: Some("run-67fe5954-e61e-41aa-b615-b037375a84aa".into()),
        ..ticket.clone()
    };
    let next_path = file(root.path(), &next_ticket).unwrap();
    fs::write(&next_path, b"future worker data").unwrap();
    writer.finish().await;
    assert!(!path.exists());
    assert_eq!(fs::read(next_path).unwrap(), b"future worker data");
}
