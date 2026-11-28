//! Session-local fast mode controls.

use super::InteractiveMode;

impl InteractiveMode {
    pub(super) fn handle_fast_command(&mut self, args: &str) {
        let session = self.session();
        let text = match args.trim() {
            "" => session.format_fast_mode_status(),
            action @ ("on" | "off") => match session.set_fast_mode_enabled(action == "on") {
                Ok(_) => match session.fast_mode_model() {
                    Some(model) => format!("Fast mode: {action} ({})", model.name),
                    None => format!("Fast mode: {action}"),
                },
                Err(error) => error,
            },
            _ => "Usage: /fast [on|off]".into(),
        };
        self.show_panel_text(&text);
    }

    #[doc(hidden)]
    pub fn test_handle_fast_command(&mut self, args: &str) {
        self.handle_fast_command(args);
    }
}
