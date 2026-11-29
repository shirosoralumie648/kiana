use kiana_config::keybindings::work_keybinding_slash_equivalents;
use kiana_core::config::VERSION;
use kiana_session::command_registry::command_registry;
use kiana_session::panel_commands::sanitize_status_text;

use crate::components::help_dialog::HelpDialog;

use super::super::InteractiveMode;
use super::{SelectorCreation, SelectorFocus, shared_component};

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
        drop(inner);

        let mut commands: Vec<_> = command_registry()
            .iter()
            .map(|entry| (entry.name.to_owned(), entry.description.to_owned()))
            .collect();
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
