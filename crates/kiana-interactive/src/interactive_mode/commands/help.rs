use kiana_config::keybindings::{cockpit_keybindings, work_keybinding_slash_equivalents};
use kiana_core::config::VERSION;
use kiana_session::command_registry::command_registry;
use kiana_session::panel_commands::sanitize_status_text;

use crate::components::help_dialog::HelpDialog;

use super::super::InteractiveMode;
use super::{SelectorCreation, SelectorFocus, shared_component};

pub(super) const FULLSCREEN_HOTKEYS: &[(&str, &str)] = &[
    ("tui.altScreen.pageUp", "Scroll transcript up one page"),
    ("tui.altScreen.pageDown", "Scroll transcript down one page"),
    (
        "tui.altScreen.halfPageUp",
        "Scroll transcript up half a page",
    ),
    (
        "tui.altScreen.halfPageDown",
        "Scroll transcript down half a page",
    ),
    ("tui.altScreen.lineUp", "Scroll transcript up one line"),
    ("tui.altScreen.lineDown", "Scroll transcript down one line"),
    ("tui.altScreen.top", "Jump to top of transcript"),
    ("tui.altScreen.bottom", "Jump to latest message"),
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
    (
        "tui.altScreen.toggleMouse",
        "Toggle app mouse capture and native terminal selection",
    ),
];

pub(super) const MODEL_PICKER_HOTKEYS: &[(&str, &str)] = &[
    ("Tab / Shift+Tab", "Cycle effort forward or backward"),
    ("Alt+U", "Toggle Ultra effort when supported"),
    ("Alt+S", "Switch between all and scoped models in /model"),
    ("Ctrl+D", "Discover provider models"),
    ("Ctrl+P", "Run preflight for the selected model"),
];

impl InteractiveMode {
    pub(super) fn show_help_dialog(&mut self, query: &str) {
        let session = self.session();
        let model = session.model().map_or_else(
            || "unknown".to_owned(),
            |model| format!("{}/{}", model.provider, model.id),
        );
        let mut general = vec![
            format!("Version: {VERSION}"),
            format!("Model: {}", sanitize_status_text(&model)),
            format!(
                "Cwd: {}",
                sanitize_status_text(session.session_manager().get_cwd())
            ),
            "Docs: docs/guide/interactive-mode.md".to_owned(),
            "Workbench shortcuts".to_owned(),
        ];
        let inner = self.inner.borrow();
        for binding in work_keybinding_slash_equivalents() {
            let keys = inner.keybindings.get_keys(binding.id).join(", ");
            let keys = if keys.is_empty() { "Unbound" } else { &keys };
            general.push(format!("{keys}  {}", binding.slash_equivalent));
        }
        general.push("Cockpit shortcuts".to_owned());
        for binding in cockpit_keybindings() {
            let keys = inner.keybindings.get_keys(binding.id).join(", ");
            let keys = if keys.is_empty() { "Unbound" } else { &keys };
            general.push(format!("{keys}  {}", binding.description));
        }
        general.push("Fullscreen transcript shortcuts".to_owned());
        for &(binding, action) in FULLSCREEN_HOTKEYS {
            let keys = inner.keybindings.get_keys(binding).join(", ");
            let keys = if keys.is_empty() { "Unbound" } else { &keys };
            general.push(format!("{keys}  {action}"));
        }
        general.push("Model selector shortcuts".to_owned());
        for (key, action) in MODEL_PICKER_HOTKEYS {
            general.push(format!("{key}  {action}"));
        }
        general.push("Run /hotkeys for editor and extension shortcuts.".to_owned());
        drop(inner);

        let mut commands: Vec<_> = command_registry()
            .iter()
            .map(|entry| (entry.name.to_owned(), entry.description.to_owned()))
            .collect();
        for &(name, description, usage) in Self::EXTRA_INTERACTIVE_COMMANDS {
            if commands.iter().any(|(registered, _)| registered == name) {
                continue;
            }
            let detail = usage.map_or_else(
                || description.to_owned(),
                |usage| format!("{description} · {usage}"),
            );
            commands.push((name.to_owned(), detail));
        }
        for command in session.extension_runner().get_registered_commands() {
            if commands
                .iter()
                .all(|(name, _)| name != &command.invocation_name)
            {
                commands.push((
                    sanitize_status_text(&command.invocation_name),
                    sanitize_status_text(command.description.as_deref().unwrap_or("")),
                ));
            }
        }
        let query = query.to_owned();
        self.show_selector(move |mode, done| SelectorCreation {
            component: shared_component(HelpDialog::new(
                general,
                commands,
                &query,
                mode.inspection_page_size(),
                move || done.finish(),
            )),
            focus: SelectorFocus::Component,
            dispose: None,
        });
    }
}
