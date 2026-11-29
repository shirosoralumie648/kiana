use kiana_interactive::workbench::core as workbench;

use kiana_session_core::work_protocol::foreground::{FocusResolution, ForegroundSnapshot};
use workbench::{
    layout::{WorkbenchBoard, WorkbenchTab},
    store::WorkbenchStore,
};

fn snapshot() -> ForegroundSnapshot {
    let frame: serde_json::Value = serde_json::from_str(
        include_str!("../../../protocol/fixtures/replay/normal.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    serde_json::from_value(frame["payload"].clone()).unwrap()
}

fn board(snapshot: Option<ForegroundSnapshot>) -> WorkbenchBoard {
    let mut store = WorkbenchStore::default();
    if let Some(snapshot) = snapshot {
        store.install_snapshot(snapshot).unwrap();
    }
    WorkbenchBoard::new(store.shared())
}

#[test]
fn empty_states_have_distinct_actions() {
    let mut no_work = snapshot();
    no_work.work_views.clear();
    let mut repair = snapshot();
    repair.focus = FocusResolution::RepairRequired {
        repair_reason: "ambiguous import".into(),
    };
    let mut filtered = board(Some(snapshot()));
    filtered.content.filtered_empty = true;
    for (name, fixture, text) in [
        ("no_work", board(Some(no_work)), "No Work · Open a Work"),
        (
            "no_focus",
            board(Some(snapshot())),
            "No focus · Choose a Work",
        ),
        (
            "read_gap",
            board(None),
            "Ledger unavailable (ReadGap) · Reload snapshot",
        ),
        ("repair", board(Some(repair)), "Repair focus"),
        ("filtered", filtered, "No matching Work · Clear filters"),
    ] {
        let rendered = fixture.render_board(120, 24).join("\n");
        assert!(rendered.contains(text));
        assert!(!rendered.contains("All done"));
        if name != "no_work" {
            assert!(!rendered.contains("No Work"));
        }
        insta::assert_snapshot!(name, rendered);
    }
}

#[test]
fn drawer_and_inbox_have_separate_empty_states() {
    let mut board = board(Some(snapshot()));
    assert!(
        board
            .render_board(120, 24)
            .join("\n")
            .contains("Context drawer is empty")
    );
    board.state.tab = WorkbenchTab::Inbox;
    let text = board.render_board(60, 20).join("\n");
    assert!(text.contains("Inbox is empty · Refresh inbox"));
    assert!(!text.contains("Context drawer is empty"));
}
