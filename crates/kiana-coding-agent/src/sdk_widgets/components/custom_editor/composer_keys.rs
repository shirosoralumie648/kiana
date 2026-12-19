//! Resolve the shortcuts actually available to the current composer.

use super::CustomEditor;

impl CustomEditor {
    /// Return the active submit and follow-up bindings after shortcut precedence.
    pub fn composer_keys(&self) -> (Vec<String>, Vec<String>) {
        let follow_up = "app.message.followUp";
        let bindings = kiana_tui::get_keybindings();
        // App actions take precedence over native submit in handle_input.
        let reserved = [
            "app.clipboard.pasteImage",
            "app.interrupt",
            "tui.editor.historyPrevious",
            "tui.editor.historyNext",
        ]
        .into_iter()
        .flat_map(|action| self.keybindings.get_keys(action))
        .collect::<Vec<_>>();
        let mut claimed = reserved;
        let mut follow_up_keys = Vec::new();
        for (action, _) in &self.action_handlers {
            let keys = self.keybindings.get_keys(action);
            if *action == follow_up {
                follow_up_keys.extend(keys.iter().filter(|key| !claimed.contains(key)).cloned());
            }
            claimed.extend(keys);
        }
        claimed.extend(bindings.get_keys("tui.input.newLine"));
        let mut submit = Vec::new();
        if (self.editor.on_submit.is_some() || self.image_submit.is_some())
            && !self.editor.disable_submit
        {
            submit.extend(
                bindings
                    .get_keys("tui.input.submit")
                    .into_iter()
                    .filter(|key| !claimed.contains(key)),
            );
        }
        (submit, follow_up_keys)
    }
}
