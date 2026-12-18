//! Cockpit TUI shortcut definitions and helpers.

use super::{AppKeybinding, KeybindingDefinition, KeybindingDefinitions, many, one};

/// A Cockpit TUI shortcut registered in `KeybindingsManager`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CockpitKeybinding {
    /// Action identifier (e.g. `"app.cockpit.palette"`).
    pub id: AppKeybinding,
    /// Primary default key chord (configurable or unbindable in `keybindings.json`).
    pub default_chord: &'static str,
    /// Backward-compatible alias chords registered alongside `default_chord`.
    pub alias_chords: &'static [&'static str],
    /// Human-readable description shown in schemas and `/hotkeys`.
    pub description: &'static str,
    /// Whether this binding is matched by the global TUI input listener before editor input.
    pub global: bool,
}

impl CockpitKeybinding {
    const fn new(
        id: AppKeybinding,
        default_chord: &'static str,
        alias_chords: &'static [&'static str],
        description: &'static str,
        global: bool,
    ) -> Self {
        Self {
            id,
            default_chord,
            alias_chords,
            description,
            global,
        }
    }

    /// Return all default chords for this binding (primary first, followed by compatibility aliases).
    pub fn default_chords(&self) -> Vec<&'static str> {
        let mut chords = Vec::with_capacity(1 + self.alias_chords.len());
        chords.push(self.default_chord);
        chords.extend_from_slice(self.alias_chords);
        chords
    }
}

const COCKPIT_KEYBINDINGS: [CockpitKeybinding; 6] = [
    CockpitKeybinding::new(
        "app.cockpit.inspector",
        "f3",
        &["alt+b"],
        "Toggle cockpit inspector drawer",
        true,
    ),
    CockpitKeybinding::new(
        "app.cockpit.focusInspector",
        "alt+w",
        &[],
        "Focus or unfocus cockpit inspector",
        false,
    ),
    CockpitKeybinding::new(
        "app.cockpit.palette",
        "f1",
        &["alt+k"],
        "Open command palette",
        true,
    ),
    CockpitKeybinding::new(
        "app.cockpit.expand",
        "alt+o",
        &[],
        "Toggle recent execution cell expansion",
        true,
    ),
    CockpitKeybinding::new(
        "app.cockpit.steer",
        "alt+s",
        &[],
        "Steer active agent turn",
        true,
    ),
    CockpitKeybinding::new(
        "app.cockpit.mode",
        "alt+a",
        &[],
        "Open the direct Agent workspace",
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
        let default_keys = if binding.alias_chords.is_empty() {
            one(binding.default_chord)
        } else {
            let chords = binding.default_chords();
            many(&chords)
        };
        table.insert(
            binding.id.to_string(),
            KeybindingDefinition {
                default_keys,
                description: Some(binding.description.to_string()),
            },
        );
    }
}

#[cfg(test)]
mod tests;
