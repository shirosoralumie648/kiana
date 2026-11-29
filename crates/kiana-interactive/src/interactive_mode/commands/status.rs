use crate::components::status_dialog::StatusDialog;

use super::super::InteractiveMode;
use super::{SelectorCreation, SelectorFocus, shared_component};

impl InteractiveMode {
    pub(super) fn inspection_page_size(&self) -> usize {
        self.inner
            .borrow()
            .ui
            .terminal()
            .borrow()
            .rows()
            .saturating_sub(5)
    }

    pub(super) fn show_inspection(&mut self, title: &'static str, rows: Vec<String>) {
        self.show_selector(move |mode, done| SelectorCreation {
            component: shared_component(StatusDialog::new(
                title,
                rows,
                mode.inspection_page_size(),
                move || done.finish(),
            )),
            focus: SelectorFocus::Component,
            dispose: None,
        });
    }

    pub(super) fn handle_status_command(&mut self, name: &str, args: &str) {
        let Some(result) =
            kiana_session::readonly_commands::execute_named(&self.session(), name, args)
        else {
            return;
        };
        match result {
            Ok(text) if args == "--json" => self.show_panel_text(&text),
            Ok(text) => {
                if name == "cost" {
                    self.handle_cost_command(args);
                }
                let title = match name {
                    "cost" => "Cost",
                    "usage" => "Usage",
                    "context" => "Context",
                    _ => "Status",
                };
                self.show_inspection(title, text.lines().map(str::to_owned).collect());
            }
            Err(_) if name == "context" => {
                self.show_warning("Usage: /context [all] or /context --json")
            }
            Err(message) => self.show_warning(&message),
        }
    }
}
