//! 启动界面的内置组件、提示和辅助功能设置。

use std::cell::Cell;
use std::rc::Rc;

use kiana_config::settings::QuietStartup;
use kiana_tui::components::markdown::MarkdownTheme;
use kiana_tui::components::spacer::Spacer;
use kiana_tui::components::text_component::Text;
use kiana_tui::theme::get_markdown_theme;
use kiana_tui::theme::theme_tokens::ThemeColor;
use kiana_tui::tui::Component;
use kiana_tui::ui_kit::dynamic_border::DynamicBorder;
use kiana_tui::ui_kit::keybinding_hints::key_display_text;
use kiana_tui::ui_kit::themed_text::ThemedText;

use crate::render_core::i18n::Translator;

use super::startup::changelog_version_regex;
use super::{Expandable, HeaderComponent, InteractiveMode};

/// `theme.fg(color, text)`（主题未初始化时与 TS 一样视为调用错误）。
pub(super) fn fg(color: ThemeColor, text: &str) -> String {
    kiana_tui::theme::THEME
        .fg(color, text)
        .expect("theme must be initialized before rendering (TS throws here)")
}

/// `theme.bold(text)`。
pub(super) fn bold(text: &str) -> String {
    kiana_tui::theme::THEME
        .bold(text)
        .expect("theme must be initialized before rendering (TS throws here)")
}

/// `class ExpandableText extends ThemedText implements Expandable`。
///
/// Rust 没有类继承：这里用组合包一层 [`ThemedText`]，展开状态由 `Rc<Cell<bool>>` 与
/// `ThemedText` 的惰性构建闭包共享。
pub(crate) struct ExpandableText {
    text: ThemedText,
    state: Rc<Cell<bool>>,
    collapsed: Rc<dyn Fn() -> String>,
    expanded: Rc<dyn Fn() -> String>,
    padding_x: usize,
    padding_y: usize,
}

impl ExpandableText {
    /// `constructor(getCollapsedText, getExpandedText, expanded = false, paddingX = 0, paddingY = 0)`。
    pub(crate) fn new(
        get_collapsed_text: Rc<dyn Fn() -> String>,
        get_expanded_text: Rc<dyn Fn() -> String>,
        expanded: bool,
        padding_x: usize,
        padding_y: usize,
    ) -> Self {
        let state = Rc::new(Cell::new(expanded));
        let closure_state = Rc::clone(&state);
        let closure_collapsed = Rc::clone(&get_collapsed_text);
        let closure_expanded = Rc::clone(&get_expanded_text);
        let text = ThemedText::with_padding(
            Box::new(move || {
                if closure_state.get() {
                    closure_expanded()
                } else {
                    closure_collapsed()
                }
            }),
            padding_x,
            padding_y,
        );
        ExpandableText {
            text,
            state,
            collapsed: get_collapsed_text,
            expanded: get_expanded_text,
            padding_x,
            padding_y,
        }
    }

    /// `setExpanded(expanded)`。
    pub(crate) fn set_expanded(&mut self, expanded: bool) {
        self.state.set(expanded);
        Component::invalidate(self);
    }

    /// 当前是否展开。
    pub(crate) fn expanded(&self) -> bool {
        self.state.get()
    }

    /// 折叠文本闭包。
    pub(crate) fn collapsed_text(&self) -> String {
        (self.collapsed)()
    }

    /// 展开文本闭包。
    pub(crate) fn expanded_text(&self) -> String {
        (self.expanded)()
    }

    /// 内边距。
    pub(crate) fn padding(&self) -> (usize, usize) {
        (self.padding_x, self.padding_y)
    }
}

impl Component for ExpandableText {
    fn render(&mut self, width: usize) -> Vec<String> {
        self.text.render(width)
    }

    fn handles_input(&self) -> bool {
        false
    }

    fn invalidate(&mut self) {
        self.text.invalidate();
    }

    /// TS `isExpandable(child)` 的结构判定的 Rust 对应物：容器子项（`&mut dyn Component`）
    /// 需要先向下转型才能调用 `set_expanded`（TS 走 `"setExpanded" in child`）。
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }

    /// 可变向下转型（见 [`Self::as_any`]）。
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}

pub(crate) fn screen_reader() -> bool {
    std::env::var("KIANA_SCREEN_READER").as_deref() == Ok("1")
}

pub(crate) fn reduced_motion() -> bool {
    screen_reader() || std::env::var("KIANA_REDUCE_MOTION").as_deref() == Ok("1")
}

// Cell lengths of the opening underline. The final frames ease into the resting width.
pub(super) const HEADER_ACCENT_WIDTHS: [usize; 7] = [1, 4, 7, 9, 11, 12, 13];

/// The built-in session header, with optional keyboard help below the title.
pub(crate) struct BuiltInHeader {
    version: String,
    pub(super) expanded: bool,
    translator: Translator,
    pub(super) animation_frame: usize,
}

impl BuiltInHeader {
    pub(super) fn new(version: String, expanded: bool, translator: Translator) -> Self {
        Self {
            version,
            expanded,
            translator,
            animation_frame: HEADER_ACCENT_WIDTHS.len() - 1,
        }
    }
}

impl Component for BuiltInHeader {
    fn render(&mut self, width: usize) -> Vec<String> {
        use kiana_tui::text::{truncate_to_width, visible_width};

        let name = bold("Kiana");
        let version = fg(ThemeColor::Dim, &format!("v{}", self.version));
        let title = format!(
            "{} {}  {version}",
            fg(ThemeColor::Accent, "◇"),
            fg(ThemeColor::Text, &name)
        );
        let hint = |key: &str, label: &str| {
            format!(
                "{} {}",
                fg(ThemeColor::Text, key),
                fg(ThemeColor::Muted, &self.translator.t(label, &[]))
            )
        };
        let model_key = key_display_text("app.model.select");
        let model_key = if model_key.is_empty() {
            "/model"
        } else {
            &model_key
        };
        let mut shortcuts = vec![hint(model_key, "shell.models")];
        shortcuts.push(hint("/", "shell.commands"));
        let expand_key = key_display_text("app.tools.expand");
        if !expand_key.is_empty() {
            shortcuts.push(hint(&expand_key, "shell.shortcuts"));
        }
        let mut lines = vec![title];
        let content_width = width.saturating_sub(2);
        let title_width = visible_width(&lines[0]);
        let mut right = String::new();
        for shortcut in shortcuts {
            let candidate = if right.is_empty() {
                shortcut
            } else {
                format!("{right}   {shortcut}")
            };
            if title_width + visible_width(&candidate) + 3 <= content_width {
                right = candidate;
            }
        }
        let right_width = visible_width(&right);
        if !right.is_empty() {
            lines[0].push_str(&" ".repeat(content_width.saturating_sub(title_width + right_width)));
            lines[0].push_str(&right);
        }

        if !self.expanded && width >= 48 && !screen_reader() {
            let accent_width = HEADER_ACCENT_WIDTHS[self.animation_frame];
            lines.push(format!(
                "{}{}",
                fg(ThemeColor::Accent, &"━".repeat(accent_width)),
                fg(ThemeColor::Dim, &"─".repeat(content_width - accent_width))
            ));
        }

        if self.expanded {
            lines.push(String::new());
            lines.push(fg(
                ThemeColor::Accent,
                &self.translator.t("shell.shortcuts", &[]),
            ));
            for (binding, label) in [
                ("app.interrupt", "shell.interrupt"),
                ("app.clear", "shell.clear"),
                ("app.exit", "shell.exit"),
                ("app.suspend", "shell.suspend"),
                ("tui.editor.deleteToLineEnd", "shell.delete_to_end"),
                ("app.thinking.cycle", "shell.cycle_thinking"),
                ("app.thinking.toggle", "shell.show_thinking"),
                ("app.model.select", "shell.models"),
                ("app.model.cycleForward", "shell.next_model"),
                ("app.model.cycleBackward", "shell.previous_model"),
                ("app.editor.external", "shell.external_editor"),
                ("app.message.copy", "shell.copy_message"),
                ("app.message.followUp", "shell.follow_up"),
                ("app.message.dequeue", "shell.edit_queue"),
                ("app.clipboard.pasteImage", "shell.paste_image"),
            ] {
                let key = key_display_text(binding);
                if !key.is_empty() {
                    lines.push(hint(&key, label));
                }
            }
            lines.push(hint("!", "shell.bash"));
            lines.push(hint("!!", "shell.bash_detached"));
        }
        lines
            .into_iter()
            .map(|line| {
                if width < 3 {
                    return truncate_to_width(&line, width, "", false);
                }
                format!(" {}", truncate_to_width(&line, content_width, "…", false))
            })
            .collect()
    }

    fn handles_input(&self) -> bool {
        false
    }
}

impl Expandable for BuiltInHeader {
    fn set_expanded(&mut self, expanded: bool) {
        self.expanded = expanded;
    }
}

impl InteractiveMode {
    pub(crate) fn apply_shell_translator(&mut self, translator: &Translator) {
        let mut inner = self.inner.borrow_mut();
        inner
            .default_editor
            .borrow_mut()
            .set_composer_translator(translator.clone());
        inner.footer.borrow_mut().set_translator(translator.clone());
        if let Some(HeaderComponent::BuiltIn(header)) = &inner.built_in_header {
            header.borrow_mut().translator = translator.clone();
        }
        *inner.transcript_translator.borrow_mut() = translator.clone();
        let working = translator.t("shell.working", &[]);
        let refresh_working = inner.default_working_message != working
            && inner.working_message.is_none()
            && inner
                .active_status_indicator
                .as_ref()
                .is_some_and(|indicator| {
                    indicator.kind()
                        == crate::components::status_indicator::StatusIndicatorKind::Working
                });
        inner.default_working_message = working;
        let thinking = translator.t("shell.thinking", &[]);
        let refresh_thinking = inner.hidden_thinking_label == inner.default_hidden_thinking_label
            && inner.default_hidden_thinking_label != thinking;
        inner.default_hidden_thinking_label = thinking;
        drop(inner);
        if refresh_working {
            self.show_working_status_indicator();
        }
        if refresh_thinking {
            self.set_hidden_thinking_label(None);
        }
    }

    /// `showStartupNoticesIfNeeded()`。
    ///
    /// 每个 `InteractiveMode` 实例只执行一次：先置 `startup_notices_shown`，即使没有
    /// changelog 也不会再执行。
    ///
    /// `get_collapse_changelog()` 为真时只显示一行“Updated to vX”，否则把 changelog 作为
    /// markdown 区块插入 chat 容器（前后各一条 [`DynamicBorder`]）。
    pub(crate) fn show_startup_notices_if_needed(&mut self) {
        if self.inner.borrow().startup_notices_shown {
            return;
        }
        self.inner.borrow_mut().startup_notices_shown = true;
        let changelog = self.inner.borrow().changelog_markdown.clone();
        let Some(changelog) = changelog.filter(|changelog| !changelog.is_empty()) else {
            return;
        };
        let collapse_changelog = self.settings_manager().get_collapse_changelog();
        let chat_container = Rc::clone(&self.inner.borrow().chat_container);
        {
            let mut chat = chat_container.borrow_mut();
            if !chat.children.is_empty() {
                chat.add_child(Box::new(Spacer::new()));
            }
            chat.add_child(Box::new(DynamicBorder::default()));
            if collapse_changelog {
                let latest_version = changelog_version_regex(&changelog)
                    .map(str::to_string)
                    .unwrap_or_else(|| self.inner.borrow().version.clone());
                let condensed = format!(
                    "Updated to v{latest_version}. Use {} to view full changelog.",
                    bold("/changelog")
                );
                chat.add_child(Box::new(Text::with_padding(condensed, 1, 0)));
            } else {
                chat.add_child(Box::new(ThemedText::with_padding(
                    Box::new(|| bold(&fg(ThemeColor::Accent, "What's New"))),
                    1,
                    0,
                )));
                chat.add_child(Box::new(Spacer::new()));
                chat.add_child(Box::new(kiana_tui::components::markdown::Markdown::new(
                    changelog.trim(),
                    1,
                    0,
                    self.get_markdown_theme_with_settings(),
                )));
                chat.add_child(Box::new(Spacer::new()));
            }
            chat.add_child(Box::new(DynamicBorder::default()));
        }
    }

    /// `getMarkdownThemeWithSettings()`。
    pub(crate) fn get_markdown_theme_with_settings(&self) -> MarkdownTheme {
        let mut theme = get_markdown_theme();
        theme.code_block_indent = Some(self.settings_manager().get_code_block_indent());
        theme
    }

    /// `getStartupExpansionState()`。
    pub(crate) fn get_startup_expansion_state(&self) -> bool {
        self.inner.borrow().options.verbose == Some(true)
            || self.inner.borrow().tool_output_expanded
    }

    /// `shouldShowStartupHeader()`。
    pub(crate) fn should_show_startup_header(&self) -> bool {
        if self.inner.borrow().options.verbose == Some(true) {
            return true;
        }
        !matches!(
            self.settings_manager().get_quiet_startup(),
            QuietStartup::Boolean(true)
        )
    }

    /// `shouldShowStartupDetails()`。
    pub(crate) fn should_show_startup_details(&self) -> bool {
        if self.inner.borrow().options.verbose == Some(true) {
            return true;
        }
        matches!(
            self.settings_manager().get_quiet_startup(),
            QuietStartup::Boolean(false)
        )
    }
}
