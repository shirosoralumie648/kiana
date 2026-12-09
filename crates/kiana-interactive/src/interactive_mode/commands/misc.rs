//! Interactive commands for changelog, hotkeys, new sessions, and diagnostics.
//!
//! # 这些命令的共同点
//!
//! 除了 `/new`（替换会话）与 `/debug`（写日志文件）外，它们都只往 chat 容器追加
//! 若干 UI 组件（`Spacer` + `DynamicBorder` + `Markdown`/自定义组件）然后
//! `request_render()`。`/new` 与 `/debug` 的失败路径见下文。
//!
//! # 两条需要注意的执行约束
//!
//! - **异步提示由事件驱动**：`/new` 成功时本文件打印 “✓ New session started”；失败时
//!   调 `handle_fatal_runtime_error`（记录崩溃并退出进程）。`new_session` 返回
//!   `cancelled = true`（扩展的 before-switch 处理器拦下替换）时什么也不做。
//! - **不能在输入分发期间重入渲染器**：`/debug` 要访问渲染器，
//!   而按键回调可能已经在渲染器的借用栈上。先 `try_borrow_mut`，失败就
//!   `spawn_local` 重新调用自身（见 `commands/mod.rs` 模块文档的“延后一拍”一节）。
//!
//! # 调用方与测试
//!
//! 斜杠命令由 `commands/mod.rs` 的 `dispatch_submit` 分派；`/debug` 还会被
//! `setup_key_handlers` 里注册的调试回调 `ui.onDebug` 直接调用（同一函数，两条入口）。
//! `test_*` 方法供 `tests/interactive_mode_commands.rs` 调用，只做转发。

use std::rc::Rc;

use kiana_config::keybindings::{canonical_chord, cockpit_keybindings};
use kiana_core::changelog::{get_changelog_path, normalize_changelog_links, parse_changelog};
use kiana_core::config::{APP_NAME, get_debug_log_path};
use kiana_json::js_trim;
use kiana_tui::components::markdown::Markdown;
use kiana_tui::components::spacer::Spacer;
use kiana_tui::get_keybindings;
use kiana_tui::theme::ThemeColor;
use kiana_tui::ui_kit::dynamic_border::DynamicBorder;
use kiana_tui::ui_kit::keybinding_hints::{
    KeyTextFormatOptions, format_key_text, key_display_text,
};
use kiana_tui::ui_kit::themed_text::ThemedText;

use super::super::InteractiveMode;

/// 按主题给文本着色/加粗；主题未初始化时 panic（TS 在同样位置抛错）。
fn fg(color: ThemeColor, text: &str) -> String {
    kiana_tui::theme::THEME
        .fg(color, text)
        .expect("theme must be initialized before rendering (TS throws here)")
}

/// 按主题加粗；主题未初始化时 panic。
fn bold(text: &str) -> String {
    kiana_tui::theme::THEME
        .bold(text)
        .expect("theme must be initialized before rendering (TS throws here)")
}

pub(super) fn mode_cycle_hotkeys() -> [(String, &'static str); 2] {
    [
        ("app.permission.cycle", "Cycle permission mode"),
        ("app.thinking.cycle", "Cycle thinking level"),
    ]
    .map(|(binding, action)| {
        let keys = key_display_text(binding);
        (
            if keys.is_empty() {
                "Unbound".to_string()
            } else {
                keys
            },
            action,
        )
    })
}

fn active_cockpit_global_chords() -> Vec<(String, &'static str)> {
    let kb = get_keybindings();
    let mut overrides = Vec::new();
    for binding in cockpit_keybindings()
        .iter()
        .filter(|binding| binding.global)
    {
        for key in kb.get_keys(binding.id) {
            overrides.push((canonical_chord(&key), binding.description));
        }
    }
    overrides
}

fn format_hotkey_cell(action: &str, overrides: &[(String, &'static str)]) -> String {
    let keys = get_keybindings().get_keys(action);
    let mut active = Vec::new();
    let mut shadowed = None;
    for key in keys {
        let chord = canonical_chord(&key);
        if let Some((_, owner)) = overrides.iter().find(|(claimed, _)| *claimed == chord) {
            shadowed.get_or_insert((key, *owner));
        } else {
            active.push(key);
        }
    }
    let opts = KeyTextFormatOptions { capitalize: true };
    if !active.is_empty() {
        format!("`{}`", format_key_text(&active.join("/"), opts))
    } else if let Some((key, owner)) = shadowed {
        format!("Unbound (`{}` → {owner})", format_key_text(&key, opts))
    } else {
        "Unbound".to_owned()
    }
}

fn format_hotkey_group(actions: &[&str], overrides: &[(String, &'static str)]) -> String {
    actions
        .iter()
        .map(|action| format_hotkey_cell(action, overrides))
        .collect::<Vec<_>>()
        .join(" / ")
}

fn append_hotkey_table(
    hotkeys: &mut String,
    heading: &str,
    rows: &[(&str, &str)],
    overrides: &[(String, &'static str)],
) {
    hotkeys.push_str(&format!(
        "\n**{heading}**\n| Key | Action |\n|-----|--------|\n"
    ));
    for (action, description) in rows {
        let binding = format_hotkey_cell(action, overrides);
        hotkeys.push_str(&format!("| {binding} | {description} |\n"));
    }
}

impl InteractiveMode {
    /// `handleChangelogCommand()`。
    ///
    /// 读取 package 目录下的 `CHANGELOG.md`（`get_changelog_path`）→ **反转**
    /// `parse_changelog` 返回的文件顺序 → 逐条把相对链接改写成锁定 tag 的 GitHub 链接
    /// → 以空行连接成一段 Markdown 渲染。
    ///
    /// 条目为空（文件缺失或读取失败时 `parse_changelog` 都返回空数组）时渲染固定文案
    /// `No changelog entries found.`，不报错。
    pub(crate) fn handle_changelog_command(&mut self) {
        let changelog_path = get_changelog_path();
        let mut all_entries = parse_changelog(&changelog_path);

        let changelog_markdown = if all_entries.is_empty() {
            "No changelog entries found.".to_string()
        } else {
            all_entries.reverse();
            all_entries
                .iter()
                .map(|entry| normalize_changelog_links(&entry.content, entry))
                .collect::<Vec<_>>()
                .join("\n\n")
        };

        let markdown_theme = self.get_markdown_theme_with_settings();
        let chat = Rc::clone(&self.inner.borrow().chat_container);
        {
            let mut chat = chat.borrow_mut();
            chat.add_child(Box::new(Spacer::new()));
            chat.add_child(Box::new(DynamicBorder::default()));
            chat.add_child(Box::new(ThemedText::with_padding(
                Box::new(|| bold(&fg(ThemeColor::Accent, "What's New"))),
                1,
                0,
            )));
            chat.add_child(Box::new(Spacer::new()));
            chat.add_child(Box::new(Markdown::new(
                &changelog_markdown,
                1,
                1,
                markdown_theme,
            )));
            chat.add_child(Box::new(DynamicBorder::default()));
        }
        self.request_render();
    }

    /// `handleHotkeysCommand()`。
    ///
    /// 按当前生效键位配置渲染编辑器、全屏、会话选择器与 Cockpit 的 Markdown 快捷键表，
    /// 过滤已被全局 Cockpit 快捷键遮蔽的键位，再按需追加 Extensions 表。
    pub(crate) fn handle_hotkeys_command(&mut self) {
        let overrides = active_cockpit_global_chords();
        let key = |action: &str| format_hotkey_cell(action, &overrides);
        let group = |actions: &[&str]| format_hotkey_group(actions, &overrides);

        let nav_arrows = group(&[
            "tui.editor.cursorUp",
            "tui.editor.cursorDown",
            "tui.editor.cursorLeft",
            "tui.editor.cursorRight",
        ]);
        let nav_words = group(&["tui.editor.cursorWordLeft", "tui.editor.cursorWordRight"]);
        let nav_pages = group(&["tui.editor.pageUp", "tui.editor.pageDown"]);
        let cycle_models = group(&["app.model.cycleForward", "app.model.cycleBackward"]);
        let new_line_suffix = if cfg!(windows) {
            " (Ctrl+Enter on Windows Terminal)"
        } else {
            ""
        };

        let mut hotkeys = format!(
            "
**Navigation**
| Key | Action |
|-----|--------|
| {nav_arrows} | Move cursor / browse history |
| {nav_words} | Move by word |
| {} | Start of line |
| {} | End of line |
| {} | Jump forward to character |
| {} | Jump backward to character |
| {nav_pages} | Scroll by page |

**Editing**
| Key | Action |
|-----|--------|
| {} | Send message |
| {} | New line{new_line_suffix} |
| {} | Delete word backwards |
| {} | Delete word forwards |
| {} | Delete to start of line |
| {} | Delete to end of line |
| {} | Paste the most-recently-deleted text |
| {} | Cycle through the deleted text after pasting |
| {} | Undo |

**Other**
| Key | Action |
|-----|--------|
| {} | Path completion / accept autocomplete |
| {} | Cancel autocomplete / abort streaming |
| {} | Clear editor (first) / exit (second) |
| {} | Exit (when editor is empty) |
| {} | Suspend to background |
| {} | Cycle permission mode |
| {} | Cycle thinking level |
| {cycle_models} | Cycle models |
| {} | Open model selector |
| {} | Toggle tool output expansion |
| {} | Toggle thinking block visibility |
| {} | Edit message in external editor |
| {} | Copy selection or last assistant message |
| {} | Queue follow-up message |
| {} | Restore queued messages |
| {} | Paste files on macOS, images, or text from clipboard |
| `/` | Slash commands |
| `!` | Run bash command |
| `!!` | Run bash command (excluded from context)
",
            key("tui.editor.cursorLineStart"),
            key("tui.editor.cursorLineEnd"),
            key("tui.editor.jumpForward"),
            key("tui.editor.jumpBackward"),
            key("tui.input.submit"),
            key("tui.input.newLine"),
            key("tui.editor.deleteWordBackward"),
            key("tui.editor.deleteWordForward"),
            key("tui.editor.deleteToLineStart"),
            key("tui.editor.deleteToLineEnd"),
            key("tui.editor.yank"),
            key("tui.editor.yankPop"),
            key("tui.editor.undo"),
            key("tui.input.tab"),
            key("app.interrupt"),
            key("app.clear"),
            key("app.exit"),
            key("app.suspend"),
            key("app.permission.cycle"),
            key("app.thinking.cycle"),
            key("app.model.select"),
            key("app.tools.expand"),
            key("app.thinking.toggle"),
            key("app.editor.external"),
            key("app.message.copy"),
            key("app.message.followUp"),
            key("app.message.dequeue"),
            key("app.clipboard.pasteImage"),
        );

        for (heading, rows) in [
            (
                "Fullscreen transcript",
                &[
                    ("tui.altScreen.search", "Find text in transcript"),
                    (
                        "tui.altScreen.searchNext",
                        "Next match while search is focused",
                    ),
                    (
                        "tui.altScreen.searchPrevious",
                        "Previous match while search is focused",
                    ),
                    (
                        "tui.altScreen.searchClose",
                        "Close focused transcript search",
                    ),
                    (
                        "tui.altScreen.previousPrompt",
                        "Jump to previous user prompt",
                    ),
                    ("tui.altScreen.nextPrompt", "Jump to next user prompt"),
                ][..],
            ),
            (
                "Session picker (`/resume` or `kiana --resume`)",
                &[("app.session.preview", "Toggle selected session preview")][..],
            ),
        ] {
            append_hotkey_table(&mut hotkeys, heading, rows, &overrides);
        }

        let cockpit_rows: Vec<(&str, &str)> = cockpit_keybindings()
            .iter()
            .map(|binding| (binding.id, binding.description))
            .collect();
        append_hotkey_table(&mut hotkeys, "Cockpit", &cockpit_rows, &[]);

        // 扩展注册的快捷键。
        let extension_runner = self.session().extension_runner();
        let keybindings = self.inner.borrow().keybindings.get_effective_config();
        let shortcuts = extension_runner.get_shortcuts(&keybindings);
        if !shortcuts.is_empty() {
            hotkeys.push_str(
                "
**Extensions**
| Key | Action |
|-----|--------|
",
            );
            for (key, shortcut) in &shortcuts {
                let description = shortcut
                    .description
                    .clone()
                    .unwrap_or_else(|| shortcut.extension_path.clone());
                let key_display = format_key_text(key, KeyTextFormatOptions { capitalize: true });
                hotkeys.push_str(&format!("| `{key_display}` | {description} |\n"));
            }
        }

        let markdown_theme = self.get_markdown_theme_with_settings();
        let chat = Rc::clone(&self.inner.borrow().chat_container);
        {
            let mut chat = chat.borrow_mut();
            chat.add_child(Box::new(Spacer::new()));
            chat.add_child(Box::new(DynamicBorder::default()));
            chat.add_child(Box::new(ThemedText::with_padding(
                Box::new(|| bold(&fg(ThemeColor::Accent, "Keyboard Shortcuts"))),
                1,
                0,
            )));
            chat.add_child(Box::new(Spacer::new()));
            chat.add_child(Box::new(Markdown::new(
                js_trim(&hotkeys),
                1,
                1,
                markdown_theme,
            )));
            chat.add_child(Box::new(DynamicBorder::default()));
        }
        self.request_render();
    }

    /// `handleClearCommand()`（`/new`）。
    ///
    /// 先清状态指示器，再请求 runtime 新建会话（`NewSessionOptions` 为 `None`，即使用
    /// 默认选项；实际参数与是否保留某些状态由 `agent_session_runtime::new_session`
    /// 决定）。三个结局：
    /// - `cancelled = true`：静默（`new_session` 内部在 before-switch 被拦下时返回该值）。
    /// - 成功：在 chat 里追加 “✓ New session started”。
    /// - 失败：`handle_fatal_runtime_error`，记录崩溃后退出进程。
    pub(crate) async fn handle_clear_command(&mut self) {
        self.clear_status_indicator(None);
        let runtime = Rc::clone(&self.inner.borrow().runtime_host);
        let result = runtime.new_session(None).await;
        match result {
            Ok(result) if result.cancelled => {}
            Ok(_) => {
                let chat = Rc::clone(&self.inner.borrow().chat_container);
                {
                    let mut chat = chat.borrow_mut();
                    chat.add_child(Box::new(Spacer::new()));
                    chat.add_child(Box::new(ThemedText::with_padding(
                        Box::new(|| fg(ThemeColor::Accent, "✓ New session started")),
                        1,
                        1,
                    )));
                }
                self.request_render();
            }
            Err(error) => {
                self.handle_fatal_runtime_error(
                    "Failed to create session",
                    &error.to_string(),
                    None,
                );
            }
        }
    }

    /// `handleDebugCommand()`。
    ///
    /// 把“当前渲染出的所有行（附可见宽度）+ 会话全部消息”写进固定的调试日志文件
    /// （`<agent-dir>/kiana-debug.log`，由 `get_debug_log_path` 决定），没有日期文件名，
    /// 每次覆盖。即使没有任何会话消息也照写。
    ///
    /// **重入保护**：本方法可能由 `TuiBase::handle_terminal_input`（TS
    /// `handleTerminalInput`）里的 `ui.onDebug` 触发，此时
    /// 渲染器已被可变借用。先 `try_borrow_mut`；失败则把整个动作 `spawn_local` 延后，
    /// 由下一次调度重跑本函数（仍被借用就继续延后，直到借用释放）。成功后才读取终端
    /// 尺寸并渲染，因此日志里的行内容是本次重绘的真实结果。
    ///
    /// 写入失败时将文件系统错误交给生命周期诊断，保留系统错误码与 Node 风格的文案。
    pub(crate) fn handle_debug_command(&mut self) {
        // `ui.onDebug` 在 `TuiBase::handleInput` 里触发（渲染器已被借用）：延后一拍，
        // 避免在输入分发期间重入渲染器。
        if self.inner.borrow().renderer.try_borrow_mut().is_err() {
            let weak = self.downgrade();
            tokio::task::spawn_local(async move {
                if let Some(inner) = weak.upgrade() {
                    InteractiveMode { inner }.handle_debug_command();
                }
            });
            return;
        }
        let terminal = self.inner.borrow().ui.terminal();
        let (width, height) = {
            let terminal = terminal.borrow();
            (terminal.columns(), terminal.rows())
        };
        let all_lines = self.inner.borrow_mut().ui.render(width);

        // 日志头：时间戳、终端尺寸、总行数；随后是逐行转义后的渲染结果，再是会话的
        // JSONL 消息。时间戳格式 `%Y-%m-%dT%H:%M:%S%.3fZ` 对应 TS `toISOString()`
        // 的毫秒精度（chrono 的 `%.3f` 补足三位小数）。
        let debug_log_path = get_debug_log_path();
        let mut debug_lines: Vec<String> = Vec::new();
        debug_lines.push(format!(
            "Debug output at {}",
            chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ")
        ));
        debug_lines.push(format!("Terminal: {width}x{height}"));
        debug_lines.push(format!("Total lines: {}", all_lines.len()));
        debug_lines.push(String::new());
        debug_lines.push("=== All rendered lines with visible widths ===".to_string());
        for (index, line) in all_lines.iter().enumerate() {
            let visible = kiana_tui::text::visible_width(line);
            let escaped =
                kiana_json::js_object::stringify(&serde_json::Value::String(line.clone()));
            debug_lines.push(format!("[{index}] (w={visible}) {escaped}"));
        }
        debug_lines.push(String::new());
        debug_lines.push("=== Agent messages (JSONL) ===".to_string());
        for message in self.session().messages() {
            debug_lines.push(
                serde_json::to_value(&message)
                    .map(|value| kiana_json::js_object::stringify(&value))
                    .unwrap_or_default(),
            );
        }
        debug_lines.push(String::new());
        let debug_data = debug_lines.join("\n");

        if let Some(parent) = debug_log_path.parent()
            && !parent.as_os_str().is_empty()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            let error = crate::interactive_mode::lifecycle::NodeFsError::new(
                crate::session_share::node_mkdir_error(&error, parent),
                error,
            );
            self.uncaught_crash(&error, None);
            return;
        }
        if let Err(error) = std::fs::write(&debug_log_path, debug_data) {
            let error = crate::interactive_mode::lifecycle::NodeFsError::new(
                crate::session_share::node_write_file_error(&error, &debug_log_path),
                error,
            );
            self.uncaught_crash(&error, None);
            return;
        }

        let path_label = debug_log_path.to_string_lossy().into_owned();
        let chat = Rc::clone(&self.inner.borrow().chat_container);
        {
            let mut chat = chat.borrow_mut();
            chat.add_child(Box::new(Spacer::new()));
            chat.add_child(Box::new(ThemedText::with_padding(
                Box::new(move || {
                    format!(
                        "{}\n{}",
                        fg(ThemeColor::Accent, "✓ Debug log written"),
                        fg(ThemeColor::Muted, &path_label)
                    )
                }),
                1,
                1,
            )));
        }
        self.request_render();
    }

    /// `handleChangelogCommand()` 的测试接缝。
    #[doc(hidden)]
    pub fn test_handle_changelog_command(&mut self) {
        self.handle_changelog_command();
    }

    /// `handleHotkeysCommand()` 的测试接缝。
    #[doc(hidden)]
    pub fn test_handle_hotkeys_command(&mut self) {
        self.handle_hotkeys_command();
    }

    /// `handleDebugCommand()` 的测试接缝。
    #[doc(hidden)]
    pub fn test_handle_debug_command(&mut self) {
        self.handle_debug_command();
    }

    /// `handleClearCommand()` 的测试接缝。
    #[doc(hidden)]
    pub async fn test_handle_clear_command(&mut self) {
        self.handle_clear_command().await;
    }

    /// 应用名（`/hotkeys` 不直接使用，保留给测试做文案断言）。
    #[doc(hidden)]
    pub fn test_app_name(&self) -> &'static str {
        APP_NAME
    }
}
