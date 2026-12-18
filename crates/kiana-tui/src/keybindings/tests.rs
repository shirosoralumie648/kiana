use super::*;

fn manager(user: impl IntoIterator<Item = (&'static str, KeyIdList)>) -> KeybindingsManager {
    let mut config = KeybindingsConfig::new();
    for (id, keys) in user {
        config.insert(id.to_string(), keys);
    }
    KeybindingsManager::new(tui_keybindings(), config)
}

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

#[test]
fn does_not_evict_selector_confirm_when_input_submit_is_rebound() {
    let keybindings = manager([("tui.input.submit", vec!["enter", "ctrl+enter"].into())]);
    assert_eq!(
        keybindings.get_keys("tui.input.submit"),
        vec!["enter".to_string(), "ctrl+enter".to_string()]
    );
    assert_eq!(
        keybindings.get_keys("tui.select.confirm"),
        vec!["enter".to_string()]
    );
}

#[test]
fn does_not_evict_cursor_bindings_when_another_action_reuses_the_same_key() {
    let keybindings = manager([("tui.select.up", vec!["up", "ctrl+p"].into())]);
    assert_eq!(
        keybindings.get_keys("tui.select.up"),
        vec!["up".to_string(), "ctrl+p".to_string()]
    );
    assert_eq!(
        keybindings.get_keys("tui.editor.cursorUp"),
        vec!["up".to_string()]
    );
}

#[test]
fn still_reports_direct_user_binding_conflicts_without_evicting_defaults() {
    let keybindings = manager([
        ("tui.input.submit", "ctrl+x".into()),
        ("tui.select.confirm", "ctrl+x".into()),
    ]);
    assert_eq!(
        keybindings.get_conflicts(),
        vec![KeybindingConflict {
            key: "ctrl+x".to_string(),
            keybindings: vec![
                "tui.input.submit".to_string(),
                "tui.select.confirm".to_string()
            ],
        }]
    );
    assert_eq!(
        keybindings.get_keys("tui.editor.cursorLeft"),
        vec!["left".to_string(), "ctrl+b".to_string()]
    );
}

#[test]
fn resolves_single_keys_to_single_values_in_definition_order() {
    let keybindings = KeybindingsManager::with_defaults();
    let resolved = keybindings.get_resolved_bindings();
    let ids: Vec<&str> = resolved.keys().map(String::as_str).collect();
    assert_eq!(ids, KEYBINDING_IDS.to_vec());
    assert_eq!(
        resolved.get("tui.input.submit"),
        Some(&KeyIdList::One("enter".to_string()))
    );
    assert_eq!(
        resolved.get("tui.editor.historyPrevious"),
        Some(&KeyIdList::Many(Vec::new()))
    );
}

#[test]
fn default_table_matches_the_interface_id_set() {
    let table = tui_keybindings();
    let ids: Vec<&str> = table.keys().map(String::as_str).collect();
    assert_eq!(ids, KEYBINDING_IDS.to_vec());
}

#[test]
fn reloading_keybindings_1000_times_frees_previous_instances_and_updates_bindings() {
    reset_global_keybindings();
    let initial_weak = Rc::downgrade(&get_keybindings_rc());
    assert!(initial_weak.upgrade().is_some());

    let mut retired = vec![initial_weak];
    for i in 0..1000usize {
        let key = if i % 2 == 0 { "ctrl+x" } else { "ctrl+y" };
        set_keybindings(manager([("tui.select.confirm", key.into())]));
        assert_eq!(get_keybindings().get_keys("tui.select.confirm"), vec![key]);
        // Previous generation must already be deallocated.
        assert!(
            retired.last().expect("previous weak").upgrade().is_none(),
            "reload {i} leaked previous KeybindingsManager"
        );
        retired.push(Rc::downgrade(&get_keybindings_rc()));
    }

    // Last entry is the currently active manager; all prior 1000 entries must be freed.
    let active = retired.pop().expect("active weak");
    assert!(active.upgrade().is_some());
    assert!(retired.iter().all(|weak| weak.upgrade().is_none()));
    assert_eq!(
        get_keybindings().get_keys("tui.select.confirm"),
        vec!["ctrl+y".to_string()]
    );

    // `reset_global_keybindings` drops the active instance and restores defaults lazily.
    reset_global_keybindings();
    assert!(active.upgrade().is_none());
    assert_eq!(
        get_keybindings().get_keys("tui.select.confirm"),
        vec!["enter".to_string()]
    );
    reset_global_keybindings();
}

#[test]
fn with_keybindings_supports_reentrant_reload_and_clone_returns_owned_manager() {
    reset_global_keybindings();
    let owned_snapshot: KeybindingsManager = get_keybindings().clone();
    assert_eq!(
        owned_snapshot.get_keys("tui.select.confirm"),
        vec!["enter".to_string()]
    );

    let before = with_keybindings(|kb| {
        let keys = kb.get_keys("tui.select.confirm");
        set_keybindings(manager([("tui.select.confirm", "ctrl+k".into())]));
        keys
    });
    assert_eq!(before, vec!["enter".to_string()]);
    assert_eq!(
        get_keybindings().get_keys("tui.select.confirm"),
        vec!["ctrl+k".to_string()]
    );

    set_keybindings(owned_snapshot);
    assert_eq!(
        get_keybindings().get_keys("tui.select.confirm"),
        vec!["enter".to_string()]
    );
    reset_global_keybindings();
}
