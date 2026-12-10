//! Cockpit TUI shortcut definitions and helpers.

use super::{AppKeybinding, KeybindingDefinition, KeybindingDefinitions, one};

/// A Cockpit TUI shortcut registered in `KeybindingsManager`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CockpitKeybinding {
    /// Action identifier (e.g. `"app.cockpit.palette"`).
    pub id: AppKeybinding,
    /// Default key chord (configurable or unbindable in `keybindings.json`).
    pub default_chord: &'static str,
    /// Human-readable description shown in schemas and `/hotkeys`.
    pub description: &'static str,
    /// Whether this binding is matched by the global TUI input listener before editor input.
    pub global: bool,
}

impl CockpitKeybinding {
    const fn new(
        id: AppKeybinding,
        default_chord: &'static str,
        description: &'static str,
        global: bool,
    ) -> Self {
        Self {
            id,
            default_chord,
            description,
            global,
        }
    }
}

const COCKPIT_KEYBINDINGS: [CockpitKeybinding; 5] = [
    CockpitKeybinding::new(
        "app.cockpit.inspector",
        "alt+b",
        "Toggle cockpit inspector drawer",
        true,
    ),
    CockpitKeybinding::new(
        "app.cockpit.focusInspector",
        "alt+w",
        "Focus or unfocus cockpit inspector",
        false,
    ),
    CockpitKeybinding::new("app.cockpit.palette", "alt+k", "Open command palette", true),
    CockpitKeybinding::new(
        "app.cockpit.expand",
        "alt+o",
        "Toggle recent execution cell expansion",
        true,
    ),
    CockpitKeybinding::new(
        "app.cockpit.steer",
        "alt+s",
        "Steer active agent turn",
        true,
    ),
];

/// Return all registered Cockpit TUI keybinding definitions in display order.
pub fn cockpit_keybindings() -> &'static [CockpitKeybinding] {
    &COCKPIT_KEYBINDINGS
}

pub(super) fn append_work_and_cockpit_keybindings(table: &mut KeybindingDefinitions) {
    for binding in super::work_keybinding_slash_equivalents() {
        table.insert(
            binding.id.to_string(),
            KeybindingDefinition {
                default_keys: one(binding.default_chord),
                description: Some(format!("Workbench ({})", binding.slash_equivalent)),
            },
        );
    }
    for binding in cockpit_keybindings() {
        table.insert(
            binding.id.to_string(),
            KeybindingDefinition {
                default_keys: one(binding.default_chord),
                description: Some(binding.description.to_string()),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use kiana_core::keybindings::tui_keybindings;

    use super::*;
    use crate::keybindings::{
        KeyIdList, KeybindingsConfig, KeybindingsManager, app_keybindings, canonical_chord,
        key_id::is_valid_key_id, keybindings, schema::keybindings_schema,
        work_keybinding_slash_equivalents,
    };

    #[test]
    fn default_tables_have_expected_sizes() {
        let extra = work_keybinding_slash_equivalents().len() + cockpit_keybindings().len();
        assert_eq!(app_keybindings().len(), 46 + extra);
        assert_eq!(keybindings().len(), 95 + extra);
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
            assert!(
                is_valid_key_id(binding.default_chord),
                "invalid default chord for {}",
                binding.id
            );
            assert!(
                !work_chords.contains(&canonical_chord(binding.default_chord)),
                "{} collides with a workbench default chord",
                binding.id
            );
            assert_eq!(
                app.get(binding.id).map(|def| def.default_keys.normalize()),
                Some(vec![binding.default_chord.to_string()]),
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
            assert_eq!(properties[binding.id]["default"], binding.default_chord);
        }

        let manager = KeybindingsManager::new(KeybindingsConfig::new(), None);
        assert!(manager.diagnostics().is_empty());
        assert!(manager.matches("\x1bb", "app.cockpit.inspector"));
        assert!(manager.matches("\x1bw", "app.cockpit.focusInspector"));
        assert!(manager.matches("\x1bk", "app.cockpit.palette"));
        assert!(manager.matches("\x1bo", "app.cockpit.expand"));
        assert!(manager.matches("\x1bs", "app.cockpit.steer"));
        assert!(manager.matches("\x02", "tui.editor.cursorLeft"));
        assert!(manager.matches("\x0b", "tui.editor.deleteToLineEnd"));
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
            assert!(
                !tui_chords.contains(&canonical_chord(binding.default_chord)),
                "{} collides with a core TUI default",
                binding.id
            );
            let key = binding.default_chord.strip_prefix("alt+").unwrap();
            let input = format!("\x1b{key}");
            for id in tui.keys() {
                assert!(
                    !manager.matches(&input, id),
                    "{} shares a legacy key sequence with {id}",
                    binding.id,
                );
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

        assert!(!manager.matches("\x1bb", "app.cockpit.inspector"));
        assert!(manager.matches("\x1bx", "app.cockpit.inspector"));
        assert!(!manager.matches("\x1bk", "app.cockpit.palette"));
        assert!(manager.get_keys("app.cockpit.palette").is_empty());
        assert!(manager.matches("\x0b", "tui.editor.deleteToLineEnd"));
    }
}
