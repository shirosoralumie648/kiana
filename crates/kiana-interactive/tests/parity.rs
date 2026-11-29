use kiana_interactive::workbench::operations;

use std::collections::HashSet;

use kiana_session_core::work_protocol::{
    WireState,
    envelope::Frame,
    foreground::{DeltaEvent, FocusKind, ForegroundEvent, ForegroundReplay},
    manifest,
    partitions::{BudgetThreshold, CompileItemState, MemoryCandidateState},
    sanitize::LinkResolution,
};
use operations::i18n::{Locale, MessageKey, PARITY_STATE_TABLE, state_key};

#[test]
fn every_rendered_state_has_one_shared_message_key() {
    let domains = [
        (
            "FocusKind",
            FocusKind::ALL
                .iter()
                .map(|v| v.as_str())
                .collect::<Vec<_>>(),
        ),
        (
            "LinkResolution",
            LinkResolution::ALL.iter().map(|v| v.as_str()).collect(),
        ),
        (
            "BudgetThreshold",
            BudgetThreshold::ALL.iter().map(|v| v.as_str()).collect(),
        ),
        (
            "CompileItemState",
            CompileItemState::ALL.iter().map(|v| v.as_str()).collect(),
        ),
        (
            "MemoryCandidateState",
            MemoryCandidateState::ALL
                .iter()
                .map(|v| v.as_str())
                .chain(["Quarantined"])
                .collect(),
        ),
    ];
    let pairs = PARITY_STATE_TABLE
        .iter()
        .map(|(kind, state, _)| (*kind, *state))
        .collect::<HashSet<_>>();
    let keys = PARITY_STATE_TABLE
        .iter()
        .map(|(_, _, key)| key)
        .collect::<HashSet<_>>();
    let expected = domains
        .into_iter()
        .flat_map(|(kind, states)| states.into_iter().map(move |state| (kind, state)))
        .collect::<HashSet<_>>();
    assert_eq!(pairs, expected);
    assert_eq!(keys.len(), PARITY_STATE_TABLE.len());
    for &(kind, state, key) in PARITY_STATE_TABLE {
        assert_eq!(state_key(kind, state), key);
        assert_ne!(Locale::En.text(key), key.id());
        assert_ne!(Locale::ZhCn.text(key), key.id());
        let canonical = kiana_session_core::work_protocol::sanitize::message_key(kind, state);
        if canonical != "state.unsupported" {
            assert_eq!(canonical, key.id());
        }
    }
    let candidate: WireState<MemoryCandidateState> =
        serde_json::from_str("\"Quarantined\"").unwrap();
    assert!(candidate.is_unsupported());
    assert_eq!(
        state_key("FutureState", "whatever"),
        MessageKey::Unsupported
    );
}

#[test]
fn existing_wp21_snapshot_and_events_use_shared_types() {
    let mut replay = ForegroundReplay::default();
    let fixtures = include_str!("../../../protocol/fixtures/replay/normal.jsonl");
    for line in fixtures.lines() {
        let value = serde_json::from_str(line).unwrap();
        assert!(matches!(Frame::decode(value), Ok(Frame::Event(_))));
        replay
            .receive_frame(serde_json::from_str(line).unwrap(), 1)
            .unwrap();
    }
    let expected: serde_json::Value = serde_json::from_str(include_str!(
        "../../../protocol/fixtures/expected/normal.json"
    ))
    .unwrap();
    assert_eq!(
        serde_json::to_value(replay.snapshot().unwrap()).unwrap(),
        expected["snapshot"]
    );
}

#[test]
fn foreground_event_dispatch_is_exhaustive() {
    fn kind(event: ForegroundEvent) -> &'static str {
        match event {
            ForegroundEvent::FocusChanged(_) => "focus_changed",
            ForegroundEvent::EntryAppended(_) => "entry_appended",
            ForegroundEvent::InboxAdded(_) => "inbox_added",
            ForegroundEvent::InboxRead(_) => "inbox_read",
            ForegroundEvent::ReceiptStatusChanged(_) => "receipt_status_changed",
        }
    }
    let lines = include_str!("../../../protocol/fixtures/replay/normal.jsonl");
    let value: serde_json::Value = serde_json::from_str(lines.lines().nth(1).unwrap()).unwrap();
    let events: Vec<DeltaEvent> =
        serde_json::from_value(value["payload"]["events"].clone()).unwrap();
    assert!(!events.is_empty());
    for event in events {
        if let Some(typed) = event.typed().unwrap() {
            assert_eq!(kind(typed), event.event_type);
        }
    }
    assert_eq!(manifest()["schema_version"], 3);
}
