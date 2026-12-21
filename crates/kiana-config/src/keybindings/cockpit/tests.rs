//! Regression tests for cockpit.

use std::collections::HashSet;

use kiana_core::keybindings::tui_keybindings;

use super::*;
use crate::keybindings::{
    KeyIdList, KeybindingsConfig, KeybindingsManager, app_keybindings, canonical_chord,
    key_id::is_valid_key_id, keybindings, schema::keybindings_schema,
    work_keybinding_slash_equivalents,
};

fn legacy_sequence_for_chord(chord: &str) -> String {
    if let Some(key) = chord.strip_prefix("alt+") {
        return format!("\x1b{key}");
    }
    match chord {
        "f1" => "\x1bOP".to_owned(),
        "f2" => "\x1bOQ".to_owned(),
        "f3" => "\x1bOR".to_owned(),
        other => panic!("unsupported chord in legacy test helper: {other}"),
    }
}

#[test]
fn default_tables_have_expected_sizes() {
    let extra = work_keybinding_slash_equivalents().len() + cockpit_keybindings().len();
    assert_eq!(app_keybindings().len(), 47 + extra);
    assert_eq!(keybindings().len(), 96 + extra);
}

#[test]
fn cockpit_keybindings_are_registered_valid_and_distinct_from_work_chords() {
    let app = app_keybindings();
    let all = keybindings();
    let schema = keybindings_schema();
    let properties = schema["properties"].as_object().expect("schema properties");
    let work_chords: HashSet<String> = work_keybinding_slash_equivalents()
        .iter()
        .map(|binding| canonical_chord(binding.default_chord))
        .collect();

    for binding in cockpit_keybindings() {
        let expected_chords: Vec<String> = binding
            .default_chords()
            .into_iter()
            .map(str::to_owned)
            .collect();
        for chord in &expected_chords {
            assert!(
                is_valid_key_id(chord),
                "invalid default chord {chord:?} for {}",
                binding.id
            );
            assert!(
                !work_chords.contains(&canonical_chord(chord)),
                "{} ({chord}) collides with a workbench default chord",
                binding.id
            );
        }
        assert_eq!(
            app.get(binding.id).map(|def| def.default_keys.normalize()),
            Some(expected_chords.clone()),
            "{}",
            binding.id
        );
        assert_eq!(
            all.get(binding.id)
                .and_then(|def| def.description.as_deref()),
            Some(binding.description),
            "{}",
            binding.id
        );
        if binding.alias_chords.is_empty() {
            assert_eq!(properties[binding.id]["default"], binding.default_chord);
        } else {
            assert_eq!(
                properties[binding.id]["default"],
                serde_json::json!(expected_chords)
            );
        }
    }

    let manager = KeybindingsManager::new(KeybindingsConfig::new(), None);
    assert!(manager.diagnostics().is_empty());
    assert!(manager.get_conflicts().is_empty());
    // Canonical F1/F2/F3 bindings plus Alt+K / Alt+B compatibility aliases.
    assert!(manager.matches("\x1bOP", "app.cockpit.palette"));
    assert!(manager.matches("\x1bk", "app.cockpit.palette"));
    assert!(manager.matches("\x1bOQ", "app.work.board"));
    assert!(manager.matches("\x1bOR", "app.cockpit.inspector"));
    assert!(manager.matches("\x1bb", "app.cockpit.inspector"));
    // Scoped SessionSelector F3 preview & Ctrl+R rename remain intact.
    assert!(manager.matches("\x1bOR", "app.session.preview"));
    assert!(manager.matches("\x12", "app.session.rename"));
    // Cockpit secondary bindings.
    assert!(manager.matches("\x1bw", "app.cockpit.focusInspector"));
    assert!(manager.matches("\x1bo", "app.cockpit.expand"));
    assert!(manager.matches("\x1bs", "app.cockpit.steer"));
    assert!(manager.matches("\x1ba", "app.cockpit.mode"));
    // Emacs primitives & Shift+Tab permission cycle remain intact.
    assert!(manager.matches("\x02", "tui.editor.cursorLeft"));
    assert!(manager.matches("\x0b", "tui.editor.deleteToLineEnd"));
    assert!(manager.matches("\x1b[Z", "app.permission.cycle"));
    // Alt+I stays on AltScreen pageDown and never triggers Inspector.
    assert!(manager.matches("\x1bi", "tui.altScreen.pageDown"));
    assert!(!manager.matches("\x1bi", "app.cockpit.inspector"));
}

#[test]
fn cockpit_defaults_do_not_collide_with_core_tui_defaults() {
    let tui = tui_keybindings();
    let manager = kiana_core::keybindings::KeybindingsManager::with_defaults();
    let tui_chords: HashSet<_> = tui
        .values()
        .flat_map(|definition| definition.default_keys.normalize())
        .map(|chord| canonical_chord(&chord))
        .collect();
    for binding in cockpit_keybindings() {
        for chord in binding.default_chords() {
            assert!(
                !tui_chords.contains(&canonical_chord(chord)),
                "{} ({chord}) collides with a core TUI default",
                binding.id
            );
            let input = legacy_sequence_for_chord(chord);
            for id in tui.keys() {
                assert!(
                    !manager.matches(&input, id),
                    "{} ({chord}) shares a legacy key sequence with {id}",
                    binding.id,
                );
            }
        }
    }
}

#[test]
fn cockpit_keybindings_can_be_rebound_and_unbound() {
    let mut overrides = KeybindingsConfig::new();
    overrides.insert(
        "app.cockpit.inspector".to_string(),
        KeyIdList::One("alt+x".to_string()),
    );
    overrides.insert("app.cockpit.palette".to_string(), KeyIdList::Many(vec![]));
    let manager = KeybindingsManager::new(overrides, None);

    assert!(!manager.matches("\x1bOR", "app.cockpit.inspector"));
    assert!(!manager.matches("\x1bb", "app.cockpit.inspector"));
    assert!(manager.matches("\x1bx", "app.cockpit.inspector"));
    assert!(!manager.matches("\x1bOP", "app.cockpit.palette"));
    assert!(!manager.matches("\x1bk", "app.cockpit.palette"));
    assert!(manager.get_keys("app.cockpit.palette").is_empty());
    assert!(manager.matches("\x0b", "tui.editor.deleteToLineEnd"));
    assert!(manager.matches("\x02", "tui.editor.cursorLeft"));
}
