use kiana_interactive::workbench::operations;

use kiana_session_core::work_protocol::{
    commands::{WorkCommand, WorkCommandRequest},
    envelope::Request,
    errors::ErrorCode,
    partitions::{MemoryCandidate, ReadPage},
};
use operations::{
    WriteTarget,
    governance::Phase,
    i18n::Locale,
    memory::{MemoryAction, MemoryCandidatePanel, MemoryConfirmed},
};
use serde_json::json;

const TARGET: WriteTarget<'static> = WriteTarget {
    work_uid: "w1",
    revision: 3,
    owner_epoch: 1,
};

fn candidate(state: &str) -> ReadPage<MemoryCandidate> {
    serde_json::from_value(json!({
        "items": [{"candidate_id": "m1", "state": state, "source_refs": ["evidence1"],
            "trust_label": "review", "summary_ref": "memory-secret"}],
        "as_of_seq": 3, "etag": "fixture"
    }))
    .unwrap()
}

fn promote(panel: &MemoryCandidatePanel<'_>) -> Request {
    let first = panel.prepare(TARGET, "m1", MemoryAction::Approve).unwrap();
    let MemoryConfirmed::ConfirmAgain(second) = first.confirm("r1", "idem").unwrap() else {
        panic!("first confirmation sent a write");
    };
    second.confirm("r1", "idem").unwrap()
}

#[test]
fn promote_discard_only() {
    let page = candidate("Proposed");
    let panel = MemoryCandidatePanel::new("w1", &page);
    let approve = promote(&panel);
    let MemoryConfirmed::Request(discard) = panel
        .prepare(TARGET, "m1", MemoryAction::Suppress("duplicate".into()))
        .unwrap()
        .confirm("r2", "idem-2")
        .unwrap()
    else {
        panic!("discard did not produce a request")
    };
    for (request, expected) in [
        (approve, WorkCommand::MemoryCandidatePromote),
        (discard, WorkCommand::MemoryCandidateDiscard),
    ] {
        assert_eq!(request.method, "work.command");
        let params: WorkCommandRequest = request.decode_params().unwrap();
        assert_eq!(params.command, expected);
        assert_eq!(params.expected_revision, Some(3));
        assert_eq!(params.payload["candidate_id"], "m1");
        assert!(!params.idempotency_key.is_empty());
    }
}

#[test]
fn confirm_required() {
    let page = candidate("Proposed");
    let panel = MemoryCandidatePanel::new("w1", &page);
    panel
        .prepare(TARGET, "m1", MemoryAction::Approve)
        .unwrap()
        .cancel();
    let MemoryConfirmed::ConfirmAgain(second) = panel
        .prepare(TARGET, "m1", MemoryAction::Approve)
        .unwrap()
        .confirm("req", "idem")
        .unwrap()
    else {
        panic!("second confirmation missing")
    };
    assert!(second.label(Locale::En).contains("again"));
    second.cancel();
    assert_eq!(
        panel
            .prepare(TARGET, "m1", MemoryAction::Suppress(" \x1b[31m".into()))
            .err(),
        Some(ErrorCode::InvalidParams)
    );
}

#[test]
fn delete_search_unconnected() {
    let page = candidate("Proposed");
    let panel = MemoryCandidatePanel::new("w1", &page);
    for action in [MemoryAction::Delete, MemoryAction::Search] {
        assert_eq!(action.unconnected().unwrap().phase, Phase::S5);
        assert_eq!(
            panel.prepare(TARGET, "", action).err(),
            Some(ErrorCode::FeatureDeferred)
        );
    }
    let text = panel.render(Locale::En);
    assert!(text.contains("Delete: Unconnected · S5"));
    assert!(text.contains("Search: Unconnected · S5"));
}

#[test]
fn no_auto_inject() {
    let page = candidate("Proposed");
    let issued = promote(&MemoryCandidatePanel::new("w1", &page));
    assert_eq!(
        issued.params["payload"],
        json!({"candidate_id": "m1", "confirm": true})
    );
    assert_eq!(
        page.items[0].state,
        kiana_session_core::work_protocol::partitions::MemoryCandidateState::Proposed.into()
    );
    let promoted = candidate("Promoted");
    let output = MemoryCandidatePanel::new("w1", &promoted).render(Locale::En);
    assert!(output.contains("Promoted"));
    assert!(!output.contains("memory-secret"));
    assert!(!output.contains("Approve candidate"));
}

#[test]
fn quarantined_not_usable() {
    let page = candidate("Quarantined");
    let panel = MemoryCandidatePanel::new("w1", &page);
    assert!(!MemoryCandidatePanel::reviewable(&page.items[0]));
    assert_eq!(
        panel.prepare(TARGET, "m1", MemoryAction::Approve).err(),
        Some(ErrorCode::Conflict)
    );
    let text = panel.render(Locale::En);
    assert!(text.contains("Quarantined"));
    assert!(!text.contains("memory-secret"));
    assert!(!text.contains("evidence1"));
}
