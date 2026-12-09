use kiana_config::keybindings::KeybindingsManager;

use super::overlay::workbench_hint;
use super::receipts::digest_prefix;
use super::*;

#[test]
fn only_latest_request_for_current_session_can_install() {
    let state = WorkbenchUiState {
        next_seq: 4,
        ..Default::default()
    };
    assert!(state.accepts_refresh(3, "current", "current"));
    assert!(!state.accepts_refresh(2, "current", "current"));
    assert!(!state.accepts_refresh(3, "old", "current"));
}

#[test]
fn footer_uses_rebound_and_unbound_work_shortcuts() {
    use kiana_config::keybindings::KeyIdList;
    let overrides = [
        ("app.work.inbox".into(), KeyIdList::One("ctrl+alt+y".into())),
        ("app.work.focus.1".into(), KeyIdList::Many(vec![])),
    ]
    .into_iter()
    .collect();
    let keys = KeybindingsManager::new(overrides, None);
    let hint = workbench_hint(&keys);
    assert!(hint.contains("ctrl+alt+y inbox"));
    assert!(!hint.contains("f4 inbox"));
    assert!(!hint.contains("alt+1 focus.1"));
    assert!(!keys.matches("\x1bOS", "app.work.inbox"));
}

#[test]
fn malformed_digest_preview_respects_character_boundaries() {
    assert_eq!(digest_prefix("0123456789界ab"), "0123456789界a");
    assert_eq!(digest_prefix("短"), "短");
}
