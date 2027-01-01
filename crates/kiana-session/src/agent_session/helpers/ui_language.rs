//! Resolve the interface language shared by session output and the terminal.

use super::AgentSession;

impl AgentSession {
    /// Whether the native interface currently uses English. This follows the
    /// same preference order as the terminal interface, not model output language.
    pub fn ui_uses_english(&self) -> bool {
        let settings = self.settings_manager().get_settings();
        let raw_ui = settings.raw("ui");
        let legacy = settings.raw("language");
        ui_english_from(
            [
                settings.ui.as_ref().and_then(|ui| ui.locale.as_deref()),
                raw_ui.as_ref().and_then(|ui| ui["locale"].as_str()),
                legacy.as_ref().and_then(|value| value.as_str()),
            ],
            |name| std::env::var(name).ok(),
        )
    }
}

fn ui_english_from<'a>(
    preferences: impl IntoIterator<Item = Option<&'a str>>,
    env: impl Fn(&str) -> Option<String>,
) -> bool {
    if let Some(code) = preferences.into_iter().flatten().find_map(language_code) {
        return code == "en";
    }
    // Keep explicit language choices compatible. Only system locales without
    // a native translation use English as their fallback.
    if let Some(value) = env("KIANA_LANG").filter(|s| !s.trim().is_empty()) {
        return language_code(&value).is_none_or(|code| code == "en");
    }
    let system = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(env)
        .find(|value| !value.trim().is_empty());
    system.as_deref().and_then(language_code) != Some("zh")
}

fn language_code(raw: &str) -> Option<&'static str> {
    let normalized = raw.trim().replace('_', "-").to_ascii_lowercase();
    let normalized = normalized.split(['.', '@']).next().unwrap_or("");
    let primary = normalized.split('-').next()?;
    ["en", "zh", "ja", "de", "fr", "pt", "ru", "ca"]
        .into_iter()
        .find(|code| *code == primary)
}

#[cfg(test)]
mod ui_language_tests {
    use super::ui_english_from;

    #[test]
    fn ui_language_uses_first_supported_preference() {
        let chinese = |_: &str| Some(String::from("zh"));
        assert!(ui_english_from(
            [Some("invalid"), Some("en_US.UTF-8")],
            chinese
        ));
        assert!(!ui_english_from([Some("zh-TW"), Some("en")], |_| None));
        assert!(!ui_english_from([Some("fr"), Some("en")], |_| None));
        assert!(ui_english_from([None, Some("unknown")], |_| None));
    }

    #[test]
    fn environment_uses_first_nonempty_locale() {
        let english = |values: &[(&str, &str)]| {
            ui_english_from([], |name| {
                values
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            })
        };
        assert!(english(&[("KIANA_LANG", "en"), ("LC_ALL", "zh")]));
        assert!(!english(&[("KIANA_LANG", "zh"), ("LC_ALL", "en")]));
        assert!(english(&[("LC_ALL", "C"), ("LANG", "zh")]));
        assert!(!english(&[
            ("LC_ALL", " "),
            ("LC_MESSAGES", "ZH_HK.UTF-8"),
            ("LANG", "en")
        ]));
        assert!(english(&[("LC_MESSAGES", "en"), ("LANG", "zh")]));
        assert!(!english(&[("LANG", "zh_CN@variant")]));
        assert!(english(&[("LANG", "fr_FR.UTF-8")]));
        assert!(english(&[("LANG", "unknown")]));
        assert!(english(&[]));
    }
}
