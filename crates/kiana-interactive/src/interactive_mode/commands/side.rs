use super::InteractiveMode;
use crate::interactive_mode::side_state::SideUiState;

impl InteractiveMode {
    pub(super) fn handle_side_command(&mut self, args: &str) {
        let session = self.session();
        match args {
            "" => match session.start_side() {
                Ok(side) => {
                    let draft = self.inner.borrow().editor.get_text();
                    self.inner.borrow_mut().side_ui = Some(SideUiState {
                        parent_session_id: side.parent_session_id,
                        parent_draft: draft,
                    });
                    self.clear_editor();
                    self.render_side_session_state();
                    self.show_status(
                        "Side conversation boundary. Side conversations cannot use tools.",
                    );
                }
                Err(error) => self.show_warning(&error.to_string()),
            },
            "exit" | "save" => {
                match session.exit_side(args == "save") {
                    Ok(result) => {
                        let side = self.inner.borrow_mut().side_ui.take();
                        let draft = side
                            .filter(|side| side.parent_session_id == session.session_id())
                            .map_or_else(String::new, |side| side.parent_draft);
                        self.inner.borrow().editor.set_text(&draft);
                        self.render_side_session_state();
                        if let Some(path) = result.saved_session_file {
                            self.show_status(&format!("Side conversation saved to {path}"));
                        } else if args == "save" {
                            self.show_status("Returned to the main conversation. This session has no file to save.");
                        } else {
                            self.show_status("Side conversation discarded");
                        }
                    }
                    Err(error) => self.show_warning(&error.to_string()),
                }
            }
            _ => self.show_warning("Usage: /side [exit|save]"),
        }
    }
}
