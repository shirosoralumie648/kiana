use indexmap::IndexMap;

use super::{KeybindingConflict, KeybindingDefinitions, KeybindingsManager};
use crate::keys::{KeyId, is_valid_key_id};
use crate::terminal_diagnostics::write_tui_diagnostic;

/// A user keybinding entry that could not be applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeybindingWarning {
    UnknownAction {
        id: String,
        suggestion: Option<String>,
    },
    InvalidKey {
        id: String,
        key: KeyId,
    },
}

impl KeybindingWarning {
    fn log(&self) {
        let event = match self {
            Self::UnknownAction { id, suggestion } => {
                let mut message = format!("Unknown keybinding action {id:?}.");
                if let Some(suggestion) = suggestion {
                    message.push_str(&format!(" Did you mean {suggestion:?}?"));
                }
                serde_json::json!({
                    "event": "tui.keybindings.unknown_action",
                    "level": "warn",
                    "action": id,
                    "suggestion": suggestion,
                    "message": message,
                })
            }
            Self::InvalidKey { id, key } => serde_json::json!({
                "event": "tui.keybindings.invalid_key",
                "level": "warn",
                "action": id,
                "key": key,
                "message": format!("Invalid key {key:?} for action {id:?}. Check the key name and modifiers."),
            }),
        };
        let _ = write_tui_diagnostic(None, event);
    }
}

fn suggest_action(id: &str, definitions: &KeybindingDefinitions) -> Option<String> {
    let id: Vec<char> = id.to_ascii_lowercase().chars().collect();
    definitions
        .keys()
        .filter(|candidate| candidate.chars().count().abs_diff(id.len()) <= 2)
        .map(|candidate| (edit_distance(&id, candidate), candidate))
        .min_by_key(|(distance, _)| *distance)
        .filter(|(distance, _)| *distance <= 2)
        .map(|(_, candidate)| candidate.clone())
}

fn edit_distance(id: &[char], candidate: &str) -> usize {
    let mut distances: Vec<usize> = (0..=id.len()).collect();
    for (row, ch) in candidate.chars().enumerate() {
        let mut diagonal = distances[0];
        distances[0] = row + 1;
        for (column, from) in id.iter().enumerate() {
            let above = distances[column + 1];
            distances[column + 1] = (1 + above.min(distances[column]))
                .min(diagonal + usize::from(*from != ch.to_ascii_lowercase()));
            diagonal = above;
        }
    }
    distances[id.len()]
}

impl KeybindingsManager {
    /// `rebuild()`：**精确顺序**见 `spec/tui-core.md` §2.6.3。
    ///
    /// 全量重建 `keys_by_id` 与 `conflicts`（没有增量路径）；调用方负责在此之前写好
    /// `definitions` / `user_bindings`，入口是 [`KeybindingsManager::new`] 与
    /// [`KeybindingsManager::set_user_bindings`]。
    pub(super) fn rebuild(&mut self) {
        self.keys_by_id.clear();
        self.conflicts.clear();
        self.warnings.clear();

        let mut user_claims: IndexMap<KeyId, Vec<String>> = IndexMap::new();
        let mut overrides = IndexMap::new();
        for (keybinding, keys) in &self.user_bindings {
            if !self.definitions.contains_key(keybinding) {
                self.warnings.push(KeybindingWarning::UnknownAction {
                    id: keybinding.clone(),
                    suggestion: suggest_action(keybinding, &self.definitions),
                });
                continue;
            }

            let mut keys = keys.normalize();
            let explicitly_unbound = keys.is_empty();
            keys.retain(|key| {
                if is_valid_key_id(key) {
                    user_claims
                        .entry(key.clone())
                        .or_default()
                        .push(keybinding.clone());
                    true
                } else {
                    self.warnings.push(KeybindingWarning::InvalidKey {
                        id: keybinding.clone(),
                        key: key.clone(),
                    });
                    false
                }
            });
            if explicitly_unbound || !keys.is_empty() {
                overrides.insert(keybinding.as_str(), keys);
            }
        }
        // 冲突只统计用户绑定之间；默认表里不同 id 复用同一个键是允许的，不在这里报。
        for (key, keybindings) in user_claims {
            if keybindings.len() > 1 {
                self.conflicts.push(KeybindingConflict { key, keybindings });
            }
        }

        // 遍历 definitions 的插入顺序：IndexMap 保序，get_resolved_bindings 的键顺序即来自这里。
        for (id, definition) in &self.definitions {
            // 用户配置存在即覆盖（空列表 = 解绑）；否则回退到默认键。
            let keys = overrides
                .swap_remove(id.as_str())
                .unwrap_or_else(|| definition.default_keys.normalize());
            self.keys_by_id.insert(id.clone(), keys);
        }
        for warning in &self.warnings {
            warning.log();
        }
    }
}

/// Preserve portable keys when the Kiana application supplies older platform defaults.
/// Apply this before user overrides are resolved, including when the host exports a resolved map.
pub(super) fn merge_application_defaults(definitions: &mut KeybindingDefinitions) {
    if !definitions.contains_key("app.message.copy")
        || !definitions.contains_key("app.editor.external")
    {
        return;
    }

    let defaults = super::tui_keybindings_static();
    for id in [
        "tui.editor.undo",
        "tui.altScreen.previousPrompt",
        "tui.altScreen.nextPrompt",
        "tui.altScreen.search",
    ] {
        let Some(definition) = definitions.get_mut(id) else {
            continue;
        };
        let mut keys = definition.default_keys.normalize();
        let portable = defaults[id].default_keys.normalize().remove(0);
        if id == "tui.altScreen.search" && keys == ["ctrl+f"] {
            // Preserve the editor's standard Ctrl+F motion on Windows.
            definition.default_keys = defaults[id].default_keys.clone();
        } else if !keys.is_empty() && !keys.contains(&portable) {
            keys.insert(0, portable);
            definition.default_keys = keys.into();
        }
    }
}

#[cfg(test)]
mod portable_tests {
    use super::super::*;

    #[test]
    fn viewport_and_undo_bindings_work_with_legacy_sequences() {
        let bindings = KeybindingsManager::with_defaults();
        for (name, input) in [
            ("pageUp", "\x1b[5~"),
            ("pageDown", "\x1bi"),
            ("halfPageUp", "\x1bh"),
            ("halfPageDown", "\x1bl"),
            ("lineUp", "\x1bj"),
            ("lineDown", "\x1bg"),
            ("previousPrompt", "\x1bm"),
            ("nextPrompt", "\x1bn"),
            ("search", "\x1b/"),
            ("searchPrevious", "\x1br"),
            ("top", "\x1b,"),
            ("bottom", "\x1b."),
        ] {
            assert!(
                bindings.matches(input, &format!("tui.altScreen.{name}")),
                "{name}"
            );
        }
        assert!(bindings.matches("\x1f", "tui.editor.undo"));
        assert!(!bindings.matches("\x1bd", "tui.altScreen.pageDown"));
        assert!(!bindings.matches("\x1bu", "tui.altScreen.pageUp"));
    }

    #[test]
    fn resolves_platform_defaults_before_the_application_round_trips_the_map() {
        let mut definitions = tui_keybindings();
        definitions.insert(
            "app.message.copy".into(),
            KeybindingDefinition::new("ctrl+x", "Copy"),
        );
        definitions.insert(
            "app.editor.external".into(),
            KeybindingDefinition::new("ctrl+g", "Edit"),
        );
        definitions["tui.altScreen.search"].default_keys = "ctrl+f".into();
        definitions["tui.altScreen.previousPrompt"].default_keys = "ctrl+up".into();
        definitions["tui.editor.undo"].default_keys = "ctrl+z".into();

        let mut config = KeybindingsConfig::new();
        config.insert("tui.editor.undo".to_owned(), [].into());
        config.insert("tui.altScreen.previousPrompt".to_owned(), "ctrl+up".into());
        let host = KeybindingsManager::new(definitions.clone(), config);
        let bindings = KeybindingsManager::new(definitions, host.get_resolved_bindings());
        assert!(bindings.matches("\x1b/", "tui.altScreen.search"));
        assert!(!bindings.matches("\x06", "tui.altScreen.search"));
        assert!(bindings.matches("\x06", "tui.editor.cursorRight"));
        assert_eq!(
            bindings.get_keys("tui.altScreen.previousPrompt"),
            ["ctrl+up"]
        );
        assert!(bindings.get_keys("tui.editor.undo").is_empty());
    }
}
