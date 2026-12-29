//! Resolve the interface language shared by session output and the terminal.

use super::AgentSession;

impl AgentSession {
    /// Whether the native interface currently uses English. This follows the
    /// same preference order as the terminal interface, not model output language.
    pub fn ui_uses_english(&self) -> bool {
        let settings = self.settings_manager().get_settings();
        let raw_ui = settings.raw("ui");
        let legacy = settings.raw("language");
        let environment = std::env::var("KIANA_LANG").ok();
        ui_english_from([
            settings.ui.as_ref().and_then(|ui| ui.locale.as_deref()),
            raw_ui.as_ref().and_then(|ui| ui["locale"].as_str()),
            legacy.as_ref().and_then(|value| value.as_str()),
            environment.as_deref(),
        ])
    }
}

fn ui_english_from<'a>(preferences: impl IntoIterator<Item = Option<&'a str>>) -> bool {
    for raw in preferences.into_iter().flatten() {
        let normalized = raw.trim().replace('_', "-").to_ascii_lowercase();
        let normalized = normalized.split(['.', '@']).next().unwrap_or("");
        for code in ["en", "zh", "ja", "de", "fr", "pt", "ru", "ca"] {
            if normalized == code
                || normalized
                    .strip_prefix(code)
                    .is_some_and(|rest| rest.starts_with('-'))
            {
                return code == "en";
            }
        }
    }
    false
}

#[cfg(test)]
mod ui_language_tests {
    use super::ui_english_from;

    #[test]
    fn ui_language_uses_first_supported_preference() {
        assert!(ui_english_from([Some("invalid"), Some("en_US.UTF-8")]));
        assert!(!ui_english_from([Some("zh-TW"), Some("en")]));
        assert!(!ui_english_from([Some("fr"), Some("en")]));
        assert!(!ui_english_from([None, Some("unknown")]));
    }
}
