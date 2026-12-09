//! TUI keybindings and compatibility exports for the shared keybinding manager.

use std::cell::RefCell;

pub use kiana_core::keybindings::*;

thread_local! {
    /// TS `globalKeybindings`：全局单例。`thread_local!` 决定它是**每线程一份**，不是进程级
    /// 共享状态；TUI 的单线程模型下等价于进程级。
    static GLOBAL_KEYBINDINGS: RefCell<Option<&'static KeybindingsManager>> = const { RefCell::new(None) };
}

/// 安装全局键位管理器（`setKeybindings`）。
///
/// 管理器被泄漏到进程生命周期，因此后续 [`get_keybindings`] 可以返回 `&'static`。
/// 这在 TS 里是普通赋值；Rust 侧的泄漏只会发生在启动、配置重载与测试替换时。
///
/// 每次调用都会泄漏一个新的管理器，**旧管理器不会被释放**；且槽位是 thread-local，安装只影响
/// 当前线程（见下方 `GLOBAL_KEYBINDINGS` 的定义）。
pub fn set_keybindings(keybindings: KeybindingsManager) {
    let leaked: &'static KeybindingsManager = Box::leak(Box::new(keybindings));
    GLOBAL_KEYBINDINGS.with(|slot| *slot.borrow_mut() = Some(leaked));
}

/// 取全局键位管理器（`getKeybindings`）；未设置时懒初始化为默认表。
///
/// 懒初始化只发生在**当前线程**：首次调用会泄漏一个 [`KeybindingsManager::with_defaults`]
/// 实例，之后同一线程反复调用返回同一个 `&'static` 引用。
pub fn get_keybindings() -> &'static KeybindingsManager {
    GLOBAL_KEYBINDINGS.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            *slot = Some(Box::leak(Box::new(KeybindingsManager::with_defaults())));
        }
        slot.expect("just initialized")
    })
}

/// 清除全局键位管理器（测试用；TS 无对应，但测试需要重置）。
///
/// 只把槽位置空，**不会**回收之前泄漏的管理器；下一次 [`get_keybindings`] 会在当前线程重新
/// 初始化默认表。
pub fn reset_global_keybindings() {
    GLOBAL_KEYBINDINGS.with(|slot| *slot.borrow_mut() = None);
}

#[cfg(test)]
mod tests {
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
}
