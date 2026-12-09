use std::cell::{Cell, RefCell};
use std::rc::Rc;

use kiana_session::agent_session_runtime::AgentSessionRuntime;
use kiana_tui::text::{truncate_to_width, visible_width};
use kiana_tui::theme::theme_tokens::ThemeColor;
use kiana_tui::tui::{Component, Container};
use kiana_tui::ui_kit::keybinding_hints::{KeyTextFormatOptions, format_key_text};

use super::{DefaultEditorProxy, EditorComponentProxy};
use crate::components::custom_editor::CustomEditor;
use crate::render_core::i18n::Translator;

#[derive(Clone, Copy)]
enum Submission {
    Idle,
    Streaming,
    Compacting,
}

/// The slot is shared by the composer, selectors and extension dialogs. Read
/// the mounted child so the hints also follow editor replacement and restoration.
pub(super) struct ComposerHints {
    slot: Rc<RefCell<Container>>,
    runtime: Rc<AgentSessionRuntime>,
    translator: Rc<RefCell<Translator>>,
    ready: Rc<Cell<bool>>,
}

impl ComposerHints {
    pub(super) fn new(
        slot: Rc<RefCell<Container>>,
        runtime: Rc<AgentSessionRuntime>,
        translator: Rc<RefCell<Translator>>,
        ready: Rc<Cell<bool>>,
    ) -> Self {
        Self {
            slot,
            runtime,
            translator,
            ready,
        }
    }
}

impl Component for ComposerHints {
    fn render(&mut self, width: usize) -> Vec<String> {
        // The temporary startup submit handler keeps the draft in the editor.
        if !self.ready.get() {
            return Vec::new();
        }
        let slot = self.slot.borrow();
        let Some(child) = slot.children.last().and_then(|child| child.as_any()) else {
            return Vec::new();
        };
        let (submit, follow_up) = if let Some(editor) = child.downcast_ref::<DefaultEditorProxy>() {
            let editor = editor.0.borrow();
            if is_command_draft(&editor.get_text()) {
                return Vec::new();
            }
            editor.composer_keys()
        } else if let Some(editor) = child.downcast_ref::<EditorComponentProxy>() {
            let editor = editor.0.borrow();
            if is_command_draft(&editor.get_text()) {
                return Vec::new();
            }
            // An arbitrary extension editor can implement different key handling.
            editor
                .as_any()
                .and_then(|editor| editor.downcast_ref::<CustomEditor>())
                .map(CustomEditor::composer_keys)
                .unwrap_or_default()
        } else {
            return Vec::new();
        };
        let session = self.runtime.session();
        let submission = if session.is_compacting() {
            Submission::Compacting
        } else if session.is_streaming() {
            Submission::Streaming
        } else {
            Submission::Idle
        };
        let lines = render_hints(
            width,
            &self.translator.borrow(),
            submission,
            submit.first().map(String::as_str),
            follow_up.first().map(String::as_str),
        );
        match kiana_tui::theme::theme::current_theme() {
            Some(theme) => lines
                .into_iter()
                .map(|line| theme.fg(ThemeColor::Muted, &line))
                .collect(),
            None => lines,
        }
    }

    fn handles_input(&self) -> bool {
        false
    }
}

fn is_command_draft(text: &str) -> bool {
    // The submit path handles slash and shell commands before ordinary
    // messages. A slash prefix can still be completing a command name.
    super::commands::js_trim_start(text).starts_with(['/', '!'])
}

fn render_hints(
    width: usize,
    translator: &Translator,
    submission: Submission,
    submit: Option<&str>,
    follow_up: Option<&str>,
) -> Vec<String> {
    let margin = if width >= 20 { " " } else { "" };
    let available = width.saturating_sub(margin.len());
    if available == 0 {
        return Vec::new();
    }
    let recipient = translator.t("shell.composer.recipient", &[]);
    let recipient = if visible_width(&recipient) > available {
        translator.t("shell.composer.recipient_short", &[])
    } else {
        recipient
    };
    let mut labels = vec![recipient];
    let mut add_hint = |key: Option<&str>, label, compact| {
        if let Some(key) = key {
            let key = format_key_text(key, KeyTextFormatOptions { capitalize: true });
            let params = &[("key", key.as_str())];
            let label = translator.t(label, params);
            labels.push(match compact {
                Some(compact) if visible_width(&label) > available => translator.t(compact, params),
                _ => label,
            });
        }
    };
    match submission {
        Submission::Idle => add_hint(submit.or(follow_up), "shell.composer.send", None),
        Submission::Streaming => {
            add_hint(submit, "shell.composer.steer", None);
            add_hint(
                follow_up,
                "shell.composer.queue_follow_up",
                Some("shell.composer.follow_up_short"),
            );
        }
        Submission::Compacting => {
            add_hint(
                submit,
                "shell.composer.queue_steer",
                Some("shell.composer.steer"),
            );
            add_hint(
                follow_up,
                "shell.composer.queue_follow_up",
                Some("shell.composer.follow_up_short"),
            );
        }
    }

    const SEPARATOR: &str = "  ·  ";
    let mut lines: Vec<String> = Vec::new();
    for label in labels {
        let label = truncate_to_width(&label, available, "…", false);
        if let Some(row) = lines.last_mut()
            && visible_width(row) + visible_width(SEPARATOR) + visible_width(&label) <= width
        {
            row.push_str(SEPARATOR);
            row.push_str(&label);
        } else {
            lines.push(format!("{margin}{label}"));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render_core::i18n::builtin_pack;

    #[test]
    fn compaction_hints_show_distinct_queues_without_expanding_each_hint() {
        let english = builtin_pack("en").expect("English locale");
        let translator = Translator::new(english.clone(), english);
        let wide = render_hints(
            80,
            &translator,
            Submission::Compacting,
            Some("ctrl+enter"),
            Some("ctrl+q"),
        )
        .join(" ");
        assert!(wide.contains("Ctrl+Enter Queue steering"), "{wide}");
        assert!(wide.contains("Ctrl+Q Queue follow-up"), "{wide}");

        let rows = render_hints(
            18,
            &translator,
            Submission::Compacting,
            Some("ctrl+enter"),
            Some("ctrl+q"),
        );
        assert!(rows.iter().all(|row| visible_width(row) <= 18));
        assert_eq!(
            rows,
            ["To: Main session", "Ctrl+Enter Steer", "Ctrl+Q Follow-up"]
        );
    }
}
