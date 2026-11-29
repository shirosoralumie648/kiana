use kiana_interactive::workbench::core as workbench;

use kiana_session_core::work_protocol::{
    WireState,
    foreground::{
        FocusResolution, FocusSlot, ForegroundSnapshot, GateOutcome, ReceiptStatus, RunState,
        SpecTestConflict, TerminalOutcome, Verdict, WorkForegroundView, WorkLifecycle,
    },
    partitions::SubPmTree,
};
use kiana_tui::keys::matches_key;
use unicode_width::UnicodeWidthStr;
use workbench::layout::{
    BoardState, LayoutMode, ScreenAction, WorkbenchBoard, WorkbenchTab, completion_strip,
};
use workbench::store::WorkbenchStore;

fn snapshot() -> ForegroundSnapshot {
    let input = include_str!("../../../protocol/fixtures/replay/normal.jsonl");
    let raw: serde_json::Value = serde_json::from_str(input.lines().next().unwrap()).unwrap();
    let mut snapshot: ForegroundSnapshot = serde_json::from_value(raw["payload"].clone()).unwrap();
    snapshot.focus = FocusResolution::Applied(FocusSlot {
        work_uid: "w_01".into(),
        focus_epoch: 1,
        owner_client_id: "client".into(),
        lease_expires_at_ms: 60_000,
    });
    snapshot
}

fn board(snapshot: ForegroundSnapshot) -> WorkbenchBoard {
    let mut store = WorkbenchStore::default();
    store.install_snapshot(snapshot).unwrap();
    WorkbenchBoard::new(store.shared())
}

#[test]
fn terminal_receipt_verdict_gate_and_lifecycle_are_independent() {
    let mut work = snapshot().work_views.remove(0);
    work.run_terminal.state = RunState::Terminal.into();
    let assert_cell = |work: &WorkForegroundView, column: usize, expected: &str| {
        let strip = completion_strip(Some(work), 160, false);
        let columns = strip
            .iter()
            .map(|line| line.split(" │ ").nth(column).unwrap_or_default().trim())
            .filter(|value| !value.is_empty())
            .collect::<Vec<_>>();
        assert!(
            columns.join(" ").contains(expected),
            "{strip:#?} · expected {expected}"
        );
        assert_eq!(strip[0].matches(" │ ").count(), 3);
    };
    for &outcome in TerminalOutcome::ALL {
        work.run_terminal.terminal = Some(outcome.into());
        assert_cell(&work, 0, outcome.as_str());
    }
    for &status in ReceiptStatus::ALL {
        work.last_receipt_status = Some(status.into());
        assert_cell(&work, 1, status.as_str());
    }
    for &verdict in Verdict::ALL {
        work.acceptance.verdict = Some(verdict.into());
        assert_cell(
            &work,
            2,
            if verdict == Verdict::UserAcceptedUnverified {
                "Unverified · User override"
            } else {
                verdict.as_str()
            },
        );
    }
    work.acceptance.verdict = Some(Verdict::Passed.into());
    for &gate in GateOutcome::ALL {
        work.acceptance.gate_outcome = Some(gate.into());
        assert_cell(&work, 2, gate.as_str());
    }
    for &lifecycle in WorkLifecycle::ALL {
        work.lifecycle = lifecycle.into();
        assert_cell(
            &work,
            3,
            if lifecycle == WorkLifecycle::UserAcceptedUnverified {
                "Unverified · User override"
            } else {
                lifecycle.as_str()
            },
        );
    }
}

#[test]
fn partial_unverified_missing_and_unknown_are_explicit() {
    let mut work = snapshot().work_views.remove(0);
    work.last_receipt_status = Some(ReceiptStatus::Partial.into());
    work.lifecycle = WorkLifecycle::Submitted.into();
    let rendered = completion_strip(Some(&work), 120, false).join("\n");
    assert!(rendered.contains("Partial"));
    assert!(rendered.contains("Unverified"));
    for forbidden in ["accepted", "passed", "done", "完成"] {
        assert!(!rendered.to_lowercase().contains(forbidden));
    }
    work.acceptance.gate_outcome = Some(GateOutcome::Accept.into());
    work.lifecycle = WorkLifecycle::Accepted.into();
    let rendered = completion_strip(Some(&work), 160, false).join("\n");
    assert!(rendered.contains("Gate conflict") && rendered.contains("Ledger conflict"));
    assert!(!rendered.contains("Passed") && !rendered.contains("Accepted"));
    work.last_receipt_status = Some(WireState::UnsupportedState(
        "Future\x1b]52;x;bad\x07".into(),
    ));
    work.acceptance.verdict = None;
    work.acceptance.gate_outcome = None;
    let rendered = completion_strip(Some(&work), 160, true).join("\n");
    assert!(rendered.contains("未产生"));
    assert!(rendered.contains("No gate record"));
    assert!(rendered.contains("Unsupported (Future)"));
    assert!(!rendered.contains("bad"));
}

#[test]
fn distinct_conflict_and_reconciliation_actions() {
    let mut snapshot = snapshot();
    let work = &mut snapshot.work_views[0];
    work.acceptance.verdict = Some(Verdict::SpecTestConflict.into());
    work.acceptance.gate_outcome = Some(GateOutcome::SpecTestConflict.into());
    work.acceptance.spec_test_conflict = Some(SpecTestConflict {
        frozen_clause_refs: vec!["criterion-1".into()],
        reproduction_evidence_refs: vec!["test-evidence-1".into()],
    });
    work.lifecycle = WorkLifecycle::NeedsManualReconciliation.into();
    let view = board(snapshot).render_board(200, 50).join("\n");
    assert!(view.contains("! SpecTestConflict"));
    assert!(view.contains("Frozen clause · criterion-1"));
    assert!(view.contains("Test evidence · test-evidence-1"));
    assert!(view.contains("/work acceptance reconcile"));
}

#[test]
fn completion_and_panes_fit_all_five_terminal_sizes() {
    let mut snapshot = snapshot();
    snapshot.candidates = serde_json::from_value(serde_json::json!([
        {"work_uid":"root-option","reference":"任务🧑‍💻界面"},
        {"work_uid":"child-option","reference":"not a focus candidate"}
    ]))
    .unwrap();
    let mut board = board(snapshot);
    board.content.sub_pm_trees = vec![serde_json::from_value::<SubPmTree>(serde_json::json!({
        "work_uid":"w_01","children":[{"work_uid":"child-option","lifecycle":"Running","output_ref":null}]
    })).unwrap()];
    board.content.drawer = vec!["Report \x1b[31m界面🧑‍💻\x1b[0m\nrow".repeat(8)];
    for (width, height, mode) in [
        (40, 15, LayoutMode::SinglePane),
        (60, 20, LayoutMode::SinglePane),
        (80, 24, LayoutMode::TwoPanes),
        (120, 40, LayoutMode::ThreeColumns),
        (200, 50, LayoutMode::ThreeColumns),
    ] {
        assert_eq!(LayoutMode::for_width(width), mode);
        let lines = board.render_board(width, height);
        assert!(lines.len() <= height);
        for line in lines.iter().chain(&board.render_inline(width)) {
            assert!(
                UnicodeWidthStr::width(line.as_str()) <= width,
                "{width}: {line:?}"
            );
            assert!(!line.contains('\x1b'));
        }
        let text = lines.join("\n");
        for label in ["L1 Run", "L2", "L3 Gate", "L4 Work"] {
            assert!(text.contains(label), "{width}: {label}\n{text}");
        }
        assert!(!text.contains("not a focus candidate"));
        assert_eq!(text.contains("root-option"), mode != LayoutMode::SinglePane);
        let name = format!("board_{width}x{height}");
        insta::assert_snapshot!(name, text);
    }
}

#[test]
fn f2_escape_f2_keeps_tab_and_scroll_position() {
    let mut state = BoardState::default();
    assert!(matches_key("\x1bOQ", "f2"));
    assert_eq!(state.handle_key("\x1bOQ"), ScreenAction::EnterAltScreen);
    assert_eq!(state.handle_key("\t"), ScreenAction::Redraw);
    assert_eq!(state.tab, WorkbenchTab::Context);
    assert_eq!(state.handle_key("\x1b[B"), ScreenAction::Redraw);
    assert_eq!(state.handle_key("\x1b"), ScreenAction::LeaveAltScreen);
    assert!(!state.is_open());
    assert_eq!(state.handle_key("\x1bOQ"), ScreenAction::EnterAltScreen);
    assert_eq!(state.tab, WorkbenchTab::Context);
    assert_eq!(state.scroll_offset(WorkbenchTab::Context), 1);
    assert_eq!(state.handle_key("\x1bOS"), ScreenAction::Redraw);
    assert_eq!(state.tab, WorkbenchTab::Inbox);
}

#[test]
fn completion_matrix_keeps_four_columns_at_both_board_breakpoints() {
    let mut work = snapshot().work_views.remove(0);
    work.run_terminal.state = RunState::Terminal.into();
    for &lifecycle in WorkLifecycle::ALL {
        work.lifecycle = lifecycle.into();
        for &run in TerminalOutcome::ALL {
            work.run_terminal.terminal = Some(run.into());
            for &receipt in ReceiptStatus::ALL {
                work.last_receipt_status = Some(receipt.into());
                for &verdict in Verdict::ALL {
                    work.acceptance.verdict = Some(verdict.into());
                    for &gate in GateOutcome::ALL {
                        work.acceptance.gate_outcome = Some(gate.into());
                        for width in [57, 66] {
                            let strip = completion_strip(Some(&work), width, false);
                            assert_eq!(strip[0].matches(" │ ").count(), 3);
                            assert!(
                                strip
                                    .iter()
                                    .all(|line| UnicodeWidthStr::width(line.as_str()) <= width)
                            );
                        }
                    }
                }
            }
        }
    }
}
