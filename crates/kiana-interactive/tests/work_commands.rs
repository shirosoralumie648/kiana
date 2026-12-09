use kiana_interactive::workbench::core as workbench;

use std::cell::RefCell;
use std::rc::Rc;

use kiana_config::keybindings::work_keybinding_slash_equivalents;
use kiana_session_core::work_protocol::{
    SCHEMA_VERSION,
    commands::{ApprovalDecision, FocusLease, FocusUse, WorkCommand, WorkCommandRequest},
    errors::ErrorCode,
    foreground::{FocusResolution, ForegroundSnapshot},
    manifest,
    partitions::{DetailKind, DetailReadParams},
};
use serde_json::{Map, Value, json};
use workbench::{
    commands::{CommandRoute, LocalAction, candidate_focus_request, keybinding, parse},
    layout::BoardContent,
    local_source::LocalForegroundSource,
    source::request,
    store::{Workbench, WorkbenchStore, project_error},
};

fn route(input: &str) -> CommandRoute {
    parse(&format!("/work {input}")).unwrap().unwrap().route
}

fn snapshot() -> ForegroundSnapshot {
    let frame: Value = serde_json::from_str(
        include_str!("../../../protocol/fixtures/replay/normal.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    serde_json::from_value(frame["payload"].clone()).unwrap()
}

#[test]
fn every_m30_row_registers_a_local_wire_or_unconnected_route() {
    use CommandRoute::{Approval, Detail, Local, Read, Unconnected, Work, WriteMethod};
    let work_guide = "docs/guide/interactive-mode.md#work-工作台";
    for (input, expected) in [
        ("", Local(LocalAction::Open)),
        ("help", Local(LocalAction::Help)),
        ("list --all", Local(LocalAction::List)),
        ("board", Local(LocalAction::Board)),
        ("runs", Local(LocalAction::CurrentRun)),
        ("focus", Local(LocalAction::Focus)),
        ("link --copy", Local(LocalAction::Link)),
        ("use w_01", WriteMethod("focus.use")),
        ("focus renew", WriteMethod("focus.renew")),
        ("focus release", WriteMethod("focus.release")),
        ("inbox --read i", WriteMethod("inbox.read")),
        ("inbox --ack i", WriteMethod("inbox.ack")),
        ("inbox", Read(&["inbox.list"])),
        ("approvals", Read(&["foreground.snapshot", "inbox.list"])),
        ("approvals detail approval-1", Detail(DetailKind::Approval)),
        ("receipts", Read(&["receipts.list"])),
        ("receipts get rec", Read(&["receipts.get"])),
        ("receipts detail rec", Detail(DetailKind::Receipt)),
        ("evidence ev", Detail(DetailKind::Evidence)),
        ("budget", Read(&["budget.get"])),
        ("facts --review", Read(&["facts.list"])),
        ("compile", Read(&["compile.report"])),
        ("subpm", Read(&["sub_pm.tree"])),
        ("memory --pending", Read(&["memory_candidates.list"])),
        ("handoff", Read(&["handoff.get"])),
        ("return", Read(&["return_view.get"])),
        ("decisions", Read(&["decisions.list"])),
        ("audit trace-id", Detail(DetailKind::Audit)),
        ("plan", Read(&["plan.frontier"])),
        ("plan diff", Read(&["plan.diff"])),
        ("acceptance", Read(&["acceptance.get"])),
        (
            "status",
            Read(&[
                "work.header",
                "plan.frontier",
                "acceptance.get",
                "budget.get",
                "receipts.list",
                "return_view.get",
            ]),
        ),
        ("plan approve", Work(WorkCommand::PlanApprove)),
        ("plan reject", Work(WorkCommand::PlanReject)),
        ("plan force-accept", Work(WorkCommand::PlanForceAccept)),
        ("plan change-goal", Work(WorkCommand::PlanChangeGoal)),
        (
            "acceptance close",
            Work(WorkCommand::AcceptanceCloseOrReconcile),
        ),
        (
            "acceptance reconcile",
            Work(WorkCommand::AcceptanceCloseOrReconcile),
        ),
        ("submit", Work(WorkCommand::AcceptanceSubmit)),
        ("verify", Work(WorkCommand::AcceptanceProve)),
        ("rework", Work(WorkCommand::ReviewRequestChange)),
        ("close", Work(WorkCommand::WorkArchive)),
        ("pause", Work(WorkCommand::RunPause)),
        ("resume", Work(WorkCommand::RunResume)),
        ("facts correct", Work(WorkCommand::FactCorrect)),
        ("grants revoke grant", WriteMethod("approval.revoke_grant")),
        ("budget --top-up", Work(WorkCommand::BudgetTopupTemporary)),
        ("budget --wait", Work(WorkCommand::BudgetWait)),
        (
            "budget top-up-permanent",
            Work(WorkCommand::BudgetTopupPermanent),
        ),
        (
            "budget --accept-partial",
            Work(WorkCommand::BudgetAcceptPartial),
        ),
        ("memory approve", Work(WorkCommand::MemoryCandidatePromote)),
        ("memory suppress", Work(WorkCommand::MemoryCandidateDiscard)),
        (
            "approve approval --decision-seq 3",
            Approval(ApprovalDecision::AllowOnce),
        ),
        (
            "deny approval --decision-seq 3",
            Approval(ApprovalDecision::Deny),
        ),
    ] {
        let resolved = route(input);
        assert_eq!(resolved, expected, "{input}");
        let mut methods = vec![];
        match resolved {
            Read(reads) => methods.extend_from_slice(reads),
            Detail(_) => methods.push("detail.read"),
            WriteMethod(method) => methods.push(method),
            Approval(_) => methods.push("approval.decide"),
            Work(command) => {
                assert!(
                    manifest()["enums"]["WorkCommand"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|value| value == command.as_str())
                );
                methods.push("work.command");
            }
            Local(_) | Unconnected { .. } => {}
        }
        for method in methods {
            assert_eq!(manifest()["methods"][method]["since"], SCHEMA_VERSION);
            assert_ne!(method, "work.get");
        }
    }
    for (input, phase) in [
        ("create objective", "S1"),
        ("grants", "S3"),
        ("fork work", "S4"),
        ("contract clarify", "S4"),
        ("contract approve", "S4"),
        ("contract change", "S4"),
        ("runs --all", "S4"),
        ("facts invalidate", "S4"),
        ("budget --release", "S5"),
        ("memory delete", "S5"),
        ("memory --search query", "S5"),
        ("handoff generate", "S5"),
        ("pin", "S5"),
        ("unpin", "S5"),
        ("workspace", "S5"),
        ("recovery", "S5"),
        ("portfolio", "S5"),
        ("run-now", "S6"),
        ("abandon", "S6"),
        ("schedule", "S6"),
        ("profile", "S6"),
        ("connector", "S6"),
        ("model", "S6"),
        ("integration", "S6"),
    ] {
        let resolved = route(input);
        assert!(
            matches!(resolved, Unconnected { phase: actual, doc_url } if actual == phase && doc_url == work_guide)
        );
        assert_eq!(
            resolved.unconnected_label().unwrap(),
            format!("Unconnected · {phase} · {work_guide}")
        );
        assert_eq!(
            resolved
                .read_requests("unused", None, &Map::new())
                .unwrap_err()
                .code,
            ErrorCode::FeatureDeferred
        );
    }
    assert!(matches!(
        route("subpm").availability(&[]),
        Unconnected { phase: "S5", doc_url } if doc_url == work_guide
    ));
    assert_eq!(
        route("subpm").availability(&["sub_pm.tree".into()]),
        Read(&["sub_pm.tree"])
    );
    assert!(parse("/other work").unwrap().is_none());
    assert!(parse("/work nonexistent").is_err());
}

#[test]
fn shortcuts_use_slash_equivalents_and_candidates_use_focus_cas() {
    for binding in work_keybinding_slash_equivalents() {
        if let Some(index) = binding.id.strip_prefix("app.work.focus.") {
            let index = index.parse::<usize>().unwrap() - 1;
            assert_eq!(
                keybinding(binding.id),
                Some(CommandRoute::Local(LocalAction::FocusCandidate(index)))
            );
            assert_eq!(binding.slash_equivalent, "/work use");
        } else {
            assert_eq!(
                keybinding(binding.id),
                Some(parse(binding.slash_equivalent).unwrap().unwrap().route)
            );
        }
    }
    for command in [
        "facts", "subpm", "use", "status", "runs", "compile", "handoff", "return", "plan",
        "contract", "rework", "focus",
    ] {
        assert_eq!(
            keybinding(&format!("app.work.{command}")),
            Some(route(command))
        );
    }
    assert_eq!(keybinding("app.work.plan.diff"), Some(route("plan diff")));
    assert_eq!(keybinding("app.work.focus.10"), None);
    let mut snapshot = snapshot();
    let board = BoardContent {
        sub_pm_trees: serde_json::from_value(
            json!([{"work_uid":"w_01","children":[{"work_uid":"child","lifecycle":"Open"}]}]),
        )
        .unwrap(),
        ..BoardContent::default()
    };
    snapshot.candidates = serde_json::from_value(
        json!([{"work_uid":"child","reference":"Sub-PM"}, {"work_uid":"root","reference":"Root"}]),
    )
    .unwrap();
    assert!(candidate_focus_request(&snapshot, &board, 0, 9, "use-key".into()).is_err());
    snapshot.focus = FocusResolution::Required;
    let request = candidate_focus_request(&snapshot, &board, 0, 9, "use-key".into()).unwrap();
    assert_eq!(request.method, "focus.use");
    let request: FocusUse = request.decode_params().unwrap();
    assert_eq!(request.work_uid, "root");
    assert_eq!(request.expected_focus_epoch, 9);
    assert_eq!(request.idempotency_key.as_deref(), Some("use-key"));
}

#[test]
fn status_and_evidence_build_v3_requests() {
    let requests = route("status")
        .read_requests("status", Some("work"), &Map::new())
        .unwrap();
    assert_eq!(requests.len(), 6);
    assert!(
        requests
            .iter()
            .all(|request| request.params["work_uid"] == "work")
    );
    assert!(
        requests
            .iter()
            .any(|request| request.method == "return_view.get")
    );
    assert!(requests.iter().all(|request| request.method != "work.get"));
    let fields = Map::from_iter([("id".into(), json!("evidence-ref"))]);
    let requests = route("evidence evidence-ref")
        .read_requests("detail", None, &fields)
        .unwrap();
    let request: DetailReadParams = requests[0].decode_params().unwrap();
    assert_eq!(request.kind, DetailKind::Evidence);
    assert_eq!(request.id, "evidence-ref");
}

fn params() -> WorkCommandRequest {
    WorkCommandRequest {
        work_uid: "w_01".into(),
        command: WorkCommand::ReviewContinue,
        expected_revision: Some(4),
        expected_owner_epoch: Some(1),
        expected_graph_rev: None,
        graph_hash: None,
        acceptance_key: None,
        expected_focus_epoch: None,
        expected_repair_generation: None,
        payload: json!({"reason":"reproduce"}),
        idempotency_key: "confirm-key".into(),
    }
}

#[tokio::test]
async fn bare_accept_reject_are_blocked_and_rework_confirms_without_optimistic_writes() {
    let calls = Rc::new(RefCell::new(Vec::<WorkCommandRequest>::new()));
    let source = LocalForegroundSource::in_memory(snapshot()).with_commands({
        let calls = calls.clone();
        move |request| {
            assert_eq!(
                request.method, "work.command",
                "only the v3 command can run"
            );
            calls.borrow_mut().push(request.decode_params().unwrap());
            Ok(json!({"command_id":"c","state":"held","server_time_ms":100,"trace_id":"t"}))
        }
    });
    let bench = Workbench::new(Rc::new(source), WorkbenchStore::default().shared());
    bench.reload_snapshot().await.unwrap();
    for (input, action) in [
        ("/work accept w_01", "action.open_acceptance_gate"),
        ("/work reject w_01", "action.request_change"),
    ] {
        let error = parse(input).unwrap_err();
        assert_eq!(error.suggested_action.unwrap().label_key, action);
    }
    assert!(parse("/work approve approval").is_err());
    assert!(parse("/work deny approval --decision-seq wrong").is_err());
    let pending = route("rework w_01 --reason reproduce")
        .prepare_work_write(params())
        .unwrap();
    assert!(
        pending
            .label()
            .contains("w_01 · Revision 4 · review.request_change")
    );
    assert!(calls.borrow().is_empty());
    assert_eq!(pending.confirm(&bench).await.unwrap()["state"], "held");
    let calls = calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].command, WorkCommand::ReviewRequestChange);
    assert_eq!(calls[0].expected_revision, Some(4));
    assert_eq!(bench.store.borrow().snapshot(), Some(&snapshot()));
}

#[test]
fn required_write_guards_are_checked_before_confirmation() {
    let mut input = params();
    input.idempotency_key.clear();
    assert!(route("rework").prepare_work_write(input).is_err());
    let mut input = params();
    input.expected_revision = None;
    assert!(route("rework").prepare_work_write(input).is_err());
    assert!(route("plan approve").prepare_work_write(params()).is_err());
    assert!(route("verify").prepare_work_write(params()).is_err());
}

#[tokio::test]
async fn stale_focus_cas_returns_current_owner_and_does_not_overwrite() {
    let lease = Rc::new(RefCell::new(FocusLease::default()));
    lease
        .borrow_mut()
        .apply(
            "other-client",
            &FocusUse {
                work_uid: "w_01".into(),
                expected_focus_epoch: 0,
                idempotency_key: Some("other-write".into()),
            },
            true,
            0,
        )
        .unwrap();
    let source = LocalForegroundSource::in_memory(snapshot()).with_commands({
        let lease = lease.clone();
        move |request| {
            lease
                .borrow_mut()
                .apply(
                    "this-client",
                    &request.decode_params::<FocusUse>().unwrap(),
                    true,
                    10,
                )
                .map(|value| serde_json::to_value(value).unwrap())
        }
    });
    let bench = Workbench::new(Rc::new(source), WorkbenchStore::default().shared());
    bench.reload_snapshot().await.unwrap();
    let error = bench
        .command(
            request(
                "focus",
                "focus.use",
                &FocusUse {
                    work_uid: "w_02".into(),
                    expected_focus_epoch: 0,
                    idempotency_key: Some("focus".into()),
                },
            )
            .unwrap(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    let projected = project_error(&error, "trace");
    assert_eq!(projected.reason, "focus_epoch_mismatch");
    assert!(
        workbench::layout::render_error(&projected)
            .join("\n")
            .contains("other-client")
    );
    assert_eq!(bench.store.borrow().snapshot(), Some(&snapshot()));
}

#[tokio::test]
async fn slash_arguments_reach_read_and_confirmed_write_requests() {
    let parsed = parse("/work evidence item-1 --layer 3").unwrap().unwrap();
    let fields = Map::from_iter([("cursor".into(), json!("page-2"))]);
    let reads = parsed.read_requests("read", None, &fields).unwrap();
    assert_eq!(reads[0].params["id"], "item-1");
    assert_eq!(reads[0].params["cursor"], "page-2");
    assert_eq!(reads[0].params["view"]["max_bytes"], 65_536);
    let parsed = parse("/work receipts get receipt-1").unwrap().unwrap();
    let reads = parsed
        .read_requests("read", Some("focused"), &Map::new())
        .unwrap();
    assert_eq!(reads[0].params["work_uid"], "focused");
    assert_eq!(reads[0].params["receipt_id"], "receipt-1");

    let calls = Rc::new(RefCell::new(Vec::new()));
    let source = LocalForegroundSource::in_memory(snapshot()).with_commands({
        let calls = calls.clone();
        move |request| {
            calls.borrow_mut().push(request);
            Ok(Value::Null)
        }
    });
    let bench = Workbench::new(Rc::new(source), WorkbenchStore::default().shared());
    bench.reload_snapshot().await.unwrap();
    let parsed = parse("/work use work-target").unwrap().unwrap();
    assert!(
        parsed
            .prepare_method_write(None, "focus-missing-epoch".into())
            .is_err()
    );
    let focus = parsed
        .prepare_method_write(Some(4), "focus-key".into())
        .unwrap();
    assert!(calls.borrow().is_empty());
    focus.confirm(&bench).await.unwrap();
    let parsed = parse("/work deny approval-9 --decision-seq 7")
        .unwrap()
        .unwrap();
    parsed
        .prepare_method_write(None, "approval-key".into())
        .unwrap()
        .confirm(&bench)
        .await
        .unwrap();
    let calls = calls.borrow();
    assert_eq!(calls[0].method, "focus.use");
    assert_eq!(calls[0].params["work_uid"], "work-target");
    assert_eq!(calls[0].params["expected_focus_epoch"], 4);
    assert_eq!(calls[1].method, "approval.decide");
    assert_eq!(calls[1].params["approval_id"], "approval-9");
    assert_eq!(calls[1].params["decision_seq"], 7);
    assert_eq!(calls[1].params["decision"], "deny");
}
