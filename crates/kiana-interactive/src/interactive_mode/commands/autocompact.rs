use super::super::InteractiveMode;

impl InteractiveMode {
    pub(super) fn handle_autocompact_command(&mut self, args: &str) {
        let session = self.session();
        match kiana_session::readonly_commands::execute_autocompact(&session, args) {
            Ok(text) => {
                self.inner
                    .borrow()
                    .footer
                    .borrow_mut()
                    .set_auto_compact_enabled(session.auto_compaction_enabled());
                self.show_status(&text);
            }
            Err(message) => self.show_warning(&message),
        }
    }
}
