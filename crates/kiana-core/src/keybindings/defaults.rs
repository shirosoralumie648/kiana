use std::sync::LazyLock;

use super::{KeyIdList, KeybindingDefinition, KeybindingDefinitions};
use crate::keys::KeyId;

/// `TUI_KEYBINDINGS` 默认表（**【逐字】**，`as const satisfies KeybindingDefinitions`）。
///
/// 保持源码顺序：`getResolvedBindings()` 的键顺序依赖它（冲突列表的顺序则来自用户配置的
/// 遍历顺序，见 `rebuild`）。
///
/// 共享的只读副本见 [`tui_keybindings_static`]，宿主可以另行追加 `app.*` 键位。
pub fn tui_keybindings() -> KeybindingDefinitions {
    let mut table = KeybindingDefinitions::new();
    let mut add = |id: &str, keys: KeyIdList, description: &str| {
        table.insert(
            id.to_string(),
            KeybindingDefinition {
                default_keys: keys,
                description: Some(description.to_string()),
            },
        );
    };
    add_editor_keybindings(&mut add);
    add_input_and_select_keybindings(&mut add);
    add_alt_screen_keybindings(add);
    table
}

fn add_editor_keybindings(mut add: impl FnMut(&str, KeyIdList, &str)) {
    add("tui.editor.cursorUp", "up".into(), "Move cursor up");
    add("tui.editor.cursorDown", "down".into(), "Move cursor down");
    add(
        "tui.editor.historyPrevious",
        Vec::<KeyId>::new().into(),
        "Select previous prompt history entry",
    );
    add(
        "tui.editor.historyNext",
        Vec::<KeyId>::new().into(),
        "Select next prompt history entry",
    );
    add(
        "tui.editor.cursorLeft",
        vec!["left", "ctrl+b"].into(),
        "Move cursor left",
    );
    add(
        "tui.editor.cursorRight",
        vec!["right", "ctrl+f"].into(),
        "Move cursor right",
    );
    add(
        "tui.editor.cursorWordLeft",
        vec!["alt+left", "ctrl+left"].into(),
        "Move cursor word left",
    );
    add(
        "tui.editor.cursorWordRight",
        vec!["alt+right", "ctrl+right", "alt+f"].into(),
        "Move cursor word right",
    );
    add(
        "tui.editor.cursorLineStart",
        vec!["home", "ctrl+a"].into(),
        "Move to line start",
    );
    add(
        "tui.editor.cursorLineEnd",
        vec!["end", "ctrl+e"].into(),
        "Move to line end",
    );
    add(
        "tui.editor.jumpForward",
        "ctrl+]".into(),
        "Jump forward to character",
    );
    add(
        "tui.editor.jumpBackward",
        "ctrl+alt+]".into(),
        "Jump backward to character",
    );
    add(
        "tui.editor.pageUp",
        vec!["pageUp", "ctrl+pageUp"].into(),
        "Page up",
    );
    add(
        "tui.editor.pageDown",
        vec!["pageDown", "ctrl+pageDown"].into(),
        "Page down",
    );
    add(
        "tui.editor.deleteCharBackward",
        "backspace".into(),
        "Delete character backward",
    );
    add(
        "tui.editor.deleteCharForward",
        vec!["delete", "ctrl+d"].into(),
        "Delete character forward",
    );
    add(
        "tui.editor.deleteWordBackward",
        vec!["ctrl+w", "alt+backspace"].into(),
        "Delete word backward",
    );
    add(
        "tui.editor.deleteWordForward",
        vec!["alt+d", "alt+delete"].into(),
        "Delete word forward",
    );
    add(
        "tui.editor.deleteToLineStart",
        "ctrl+u".into(),
        "Delete to line start",
    );
    add(
        "tui.editor.deleteToLineEnd",
        "ctrl+k".into(),
        "Delete to line end",
    );
    add("tui.editor.yank", "ctrl+y".into(), "Yank");
    add("tui.editor.yankPop", "alt+y".into(), "Yank pop");
    add("tui.editor.undo", ["ctrl+_", "ctrl+-"].into(), "Undo");
    add(
        "tui.editor.expandPaste",
        "alt+e".into(),
        "Expand folded paste",
    );
}

fn add_input_and_select_keybindings(mut add: impl FnMut(&str, KeyIdList, &str)) {
    add(
        "tui.input.newLine",
        vec!["shift+enter", "ctrl+j"].into(),
        "Insert newline",
    );
    add("tui.input.submit", "enter".into(), "Submit input");
    add("tui.input.tab", "tab".into(), "Tab / autocomplete");
    add("tui.input.copy", "ctrl+c".into(), "Copy selection");
    add("tui.select.up", "up".into(), "Move selection up");
    add("tui.select.down", "down".into(), "Move selection down");
    add("tui.select.pageUp", "pageUp".into(), "Selection page up");
    add(
        "tui.select.pageDown",
        "pageDown".into(),
        "Selection page down",
    );
    add("tui.select.confirm", "enter".into(), "Confirm selection");
    // 这些键位在全屏模式下**故意**遮蔽编辑器的同名未修饰键。
    add(
        "tui.select.cancel",
        vec!["escape", "ctrl+c"].into(),
        "Cancel selection",
    );
}

fn add_alt_screen_keybindings(mut add: impl FnMut(&str, KeyIdList, &str)) {
    add(
        "tui.altScreen.pageUp",
        ["pageUp", "alt+u"].into(),
        "Scroll viewport up one page",
    );
    add(
        "tui.altScreen.pageDown",
        ["pageDown", "alt+i"].into(),
        "Scroll viewport down one page",
    );
    add(
        "tui.altScreen.halfPageUp",
        "alt+h".into(),
        "Scroll viewport up half a page",
    );
    add(
        "tui.altScreen.halfPageDown",
        "alt+l".into(),
        "Scroll viewport down half a page",
    );
    add(
        "tui.altScreen.lineUp",
        "alt+j".into(),
        "Scroll viewport up one line",
    );
    add(
        "tui.altScreen.lineDown",
        "alt+g".into(),
        "Scroll viewport down one line",
    );
    add(
        "tui.altScreen.previousPrompt",
        ["alt+m", "ctrl+shift+up", "ctrl+up"].into(),
        "Jump to previous semantic prompt",
    );
    add(
        "tui.altScreen.nextPrompt",
        ["alt+n", "ctrl+shift+down", "ctrl+down"].into(),
        "Jump to next semantic prompt",
    );
    add(
        "tui.altScreen.search",
        ["alt+/", "ctrl+shift+f"].into(),
        "Search the primary scroll view",
    );
    add(
        "tui.altScreen.searchNext",
        vec!["enter", "ctrl+g"].into(),
        "Select the next search match",
    );
    add(
        "tui.altScreen.searchPrevious",
        ["alt+r", "shift+enter", "ctrl+shift+g"].into(),
        "Select the previous search match",
    );
    add(
        "tui.altScreen.searchClose",
        "escape".into(),
        "Close transcript search",
    );
    add(
        "tui.altScreen.top",
        ["alt+,", "ctrl+home"].into(),
        "Scroll viewport to top",
    );
    add(
        "tui.altScreen.bottom",
        ["alt+.", "ctrl+end"].into(),
        "Scroll viewport to bottom",
    );
    add(
        "tui.altScreen.toggleMouse",
        "ctrl+\\".into(),
        "Switch between app mouse capture and native terminal selection (terminals may also support Shift/Option-drag)",
    );
}

/// `TUI_KEYBINDINGS` 的静态副本（首次访问时构造一次）。
///
/// 定义表在进程内不变，`LazyLock` 避免每次 `get_keybindings()` 都重建定义表。
static TUI_KEYBINDINGS_STATIC: LazyLock<KeybindingDefinitions> = LazyLock::new(tui_keybindings);

/// 默认键位表（TS `TUI_KEYBINDINGS`）。
///
/// 返回共享引用；需要修改时先 `.clone()`（[`super::KeybindingsManager::with_defaults`] 就是这么做的）。
pub fn tui_keybindings_static() -> &'static KeybindingDefinitions {
    &TUI_KEYBINDINGS_STATIC
}
