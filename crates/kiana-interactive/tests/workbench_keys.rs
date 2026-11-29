use std::collections::HashSet;

use kiana_config::keybindings::{
    ESCAPE_PRIORITY, EscapeTarget, KeyIdList, KeybindingsManager, work_keybinding_slash_equivalents,
};
use kiana_core::slash_commands::lookup_command_metadata;

#[test]
fn keys_and_slash_equivalents() {
    let registered = work_keybinding_slash_equivalents();
    let manager = KeybindingsManager::new(Default::default(), None);
    let mut chords = HashSet::new();
    let mut ids = HashSet::new();
    assert_eq!(registered.len(), 17);
    for binding in registered {
        assert!(chords.insert(binding.default_chord));
        assert!(ids.insert(binding.id));
        assert!(manager.get_definition(binding.id).is_some());
        assert_eq!(manager.get_keys(binding.id), [binding.default_chord]);
        let (command, subcommand) = binding
            .slash_equivalent
            .strip_prefix('/')
            .unwrap()
            .split_once(' ')
            .unwrap();
        assert!(lookup_command_metadata(command).is_some());
        assert!(!subcommand.is_empty());
    }
    assert_eq!(manager.get_keys("app.thinking.toggle"), ["ctrl+t"]);
    assert_eq!(
        ESCAPE_PRIORITY,
        [
            EscapeTarget::ApprovalOrOverlay,
            EscapeTarget::Selector,
            EscapeTarget::AppInterrupt
        ]
    );
}

#[test]
fn user_conflict_retains_the_slash_path() {
    let overrides = [("app.thinking.toggle".into(), KeyIdList::from("f10"))]
        .into_iter()
        .collect();
    let manager = KeybindingsManager::new(overrides, None);
    assert_eq!(manager.get_keys("app.thinking.toggle"), ["f10"]);
    assert!(manager.get_keys("app.work.memory").is_empty());
    assert!(
        manager
            .diagnostics()
            .iter()
            .any(|diagnostic| diagnostic.contains("/work memory"))
    );
}
