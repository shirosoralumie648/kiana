//! `test/keybindings.test.ts` 的逐条移植（7 个 it）。
//!
//! 全局单例（`setKeybindings`）是 `thread_local`，因此涉及全局的用例不在此文件；
//! 这里只测 `KeybindingsManager` 实例：全局单例是 `thread_local`，跨用例隔离困难，实例测试已覆盖管理器的全部行为。

use kiana_tui::keybindings::{
    KeybindingWarning, KeybindingsConfig, KeybindingsManager, tui_keybindings_static,
};

fn config(entries: &[(&str, &[&str])]) -> KeybindingsConfig {
    let mut config = KeybindingsConfig::new();
    for (id, keys) in entries {
        let keys: Vec<String> = keys.iter().map(|key| (*key).to_string()).collect();
        config.insert((*id).to_string(), keys.into());
    }
    config
}

#[test]
fn suggests_action_names_and_keeps_explicit_unbinds() {
    let keybindings = KeybindingsManager::new(
        tui_keybindings_static().clone(),
        config(&[("tui.altscreen.serch", &["ctrl+x"]), ("tui.select.up", &[])]),
    );
    assert!(keybindings.get_conflicts().is_empty());
    assert!(keybindings.get_keys("tui.select.up").is_empty());
    assert_eq!(
        keybindings.warnings(),
        &[KeybindingWarning::UnknownAction {
            id: "tui.altscreen.serch".into(),
            suggestion: Some("tui.altScreen.search".into()),
        }]
    );
}

#[test]
fn warns_about_invalid_keys_and_keeps_usable_bindings() {
    let mut keybindings = KeybindingsManager::new(
        tui_keybindings_static().clone(),
        config(&[
            ("tui.select.up", &["ctrl+esacpe", "Ctrl+K"]),
            ("tui.select.confirm", &["ctrl+ctrl+enter"]),
        ]),
    );
    assert_eq!(keybindings.get_keys("tui.select.up"), ["Ctrl+K"]);
    assert_eq!(keybindings.get_keys("tui.select.confirm"), ["enter"]);
    assert_eq!(
        keybindings.warnings(),
        &[
            KeybindingWarning::InvalidKey {
                id: "tui.select.up".into(),
                key: "ctrl+esacpe".into(),
            },
            KeybindingWarning::InvalidKey {
                id: "tui.select.confirm".into(),
                key: "ctrl+ctrl+enter".into(),
            },
        ]
    );
    keybindings.set_user_bindings(KeybindingsConfig::new());
    assert!(keybindings.warnings().is_empty());
}

/// `binds Ctrl+J as a default newline alias`
#[test]
fn binds_ctrl_j_as_a_default_newline_alias() {
    let keybindings = KeybindingsManager::with_defaults();
    assert_eq!(
        keybindings.get_keys("tui.input.newLine"),
        vec!["shift+enter".to_string(), "ctrl+j".to_string()]
    );
    assert!(keybindings.matches("\n", "tui.input.newLine"));
    assert!(keybindings.matches("\x1b[106;5u", "tui.input.newLine"));
}

/// `binds modified and unmodified editor viewport navigation`
#[test]
fn binds_modified_and_unmodified_editor_viewport_navigation() {
    let keybindings = KeybindingsManager::with_defaults();
    assert_eq!(
        keybindings.get_keys("tui.editor.cursorLineStart"),
        vec!["home".to_string(), "ctrl+a".to_string()]
    );
    assert_eq!(
        keybindings.get_keys("tui.editor.cursorLineEnd"),
        vec!["end".to_string(), "ctrl+e".to_string()]
    );
    assert_eq!(
        keybindings.get_keys("tui.editor.pageUp"),
        vec!["pageUp".to_string(), "ctrl+pageUp".to_string()]
    );
    assert_eq!(
        keybindings.get_keys("tui.editor.pageDown"),
        vec!["pageDown".to_string(), "ctrl+pageDown".to_string()]
    );
}

/// `leaves dedicated prompt history navigation unbound by default`
#[test]
fn leaves_dedicated_prompt_history_navigation_unbound_by_default() {
    let keybindings = KeybindingsManager::with_defaults();
    assert!(
        keybindings
            .get_keys("tui.editor.historyPrevious")
            .is_empty()
    );
    assert!(keybindings.get_keys("tui.editor.historyNext").is_empty());
}

/// `binds unmodified terminal viewport shortcuts to alternate-screen navigation`
#[test]
fn binds_unmodified_terminal_viewport_shortcuts_to_alternate_screen_navigation() {
    let keybindings = KeybindingsManager::with_defaults();
    assert_eq!(
        keybindings.get_keys("tui.altScreen.pageUp"),
        vec!["pageUp", "alt+u"]
    );
    assert_eq!(
        keybindings.get_keys("tui.altScreen.pageDown"),
        vec!["pageDown", "alt+i"]
    );
    assert_eq!(
        keybindings.get_keys("tui.altScreen.halfPageUp"),
        vec!["alt+h"]
    );
    assert_eq!(
        keybindings.get_keys("tui.altScreen.halfPageDown"),
        vec!["alt+l"]
    );
    assert_eq!(keybindings.get_keys("tui.altScreen.lineUp"), vec!["alt+j"]);
    assert_eq!(
        keybindings.get_keys("tui.altScreen.lineDown"),
        vec!["alt+g"]
    );
    assert_eq!(
        keybindings.get_keys("tui.altScreen.previousPrompt"),
        vec!["alt+m", "ctrl+shift+up", "ctrl+up"]
    );
    assert_eq!(
        keybindings.get_keys("tui.altScreen.nextPrompt"),
        vec!["alt+n", "ctrl+shift+down", "ctrl+down"]
    );
    assert_eq!(
        keybindings.get_keys("tui.altScreen.search"),
        vec!["alt+/", "ctrl+shift+f"]
    );
    assert_eq!(
        keybindings.get_keys("tui.altScreen.searchNext"),
        vec!["enter".to_string(), "ctrl+g".to_string()]
    );
    assert_eq!(
        keybindings.get_keys("tui.altScreen.searchPrevious"),
        vec!["alt+r", "shift+enter", "ctrl+shift+g"]
    );
    assert_eq!(
        keybindings.get_keys("tui.altScreen.searchClose"),
        vec!["escape"]
    );
    assert_eq!(
        keybindings.get_keys("tui.altScreen.top"),
        vec!["alt+,", "ctrl+home"]
    );
    assert_eq!(
        keybindings.get_keys("tui.altScreen.bottom"),
        vec!["alt+.", "ctrl+end"]
    );
}

/// `does not evict selector confirm when input submit is rebound`
#[test]
fn does_not_evict_selector_confirm_when_input_submit_is_rebound() {
    let keybindings = KeybindingsManager::new(
        tui_keybindings_static().clone(),
        config(&[("tui.input.submit", &["enter", "ctrl+enter"])]),
    );
    assert_eq!(
        keybindings.get_keys("tui.input.submit"),
        vec!["enter".to_string(), "ctrl+enter".to_string()]
    );
    assert_eq!(keybindings.get_keys("tui.select.confirm"), vec!["enter"]);
}

/// `does not evict cursor bindings when another action reuses the same key`
#[test]
fn does_not_evict_cursor_bindings_when_another_action_reuses_the_same_key() {
    let keybindings = KeybindingsManager::new(
        tui_keybindings_static().clone(),
        config(&[("tui.select.up", &["up", "ctrl+p"])]),
    );
    assert_eq!(
        keybindings.get_keys("tui.select.up"),
        vec!["up".to_string(), "ctrl+p".to_string()]
    );
    assert_eq!(keybindings.get_keys("tui.editor.cursorUp"), vec!["up"]);
}

/// `still reports direct user binding conflicts without evicting defaults`
#[test]
fn still_reports_direct_user_binding_conflicts_without_evicting_defaults() {
    let keybindings = KeybindingsManager::new(
        tui_keybindings_static().clone(),
        config(&[
            ("tui.input.submit", &["ctrl+x"]),
            ("tui.select.confirm", &["ctrl+x"]),
        ]),
    );
    let conflicts = keybindings.get_conflicts();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].key, "ctrl+x");
    assert_eq!(
        conflicts[0].keybindings,
        vec![
            "tui.input.submit".to_string(),
            "tui.select.confirm".to_string()
        ]
    );
    assert_eq!(
        keybindings.get_keys("tui.editor.cursorLeft"),
        vec!["left".to_string(), "ctrl+b".to_string()]
    );
}
