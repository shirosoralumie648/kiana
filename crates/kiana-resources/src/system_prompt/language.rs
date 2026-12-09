use std::borrow::Cow;

use super::templates::PRESERVE_OUTPUT_LITERALS;

/// Model output language, independent of the UI locale.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum OutputLanguage<'a> {
    /// Follow the user's input language on each turn.
    #[default]
    Auto,
    /// Use the specified language for responses in every turn.
    Locked(&'a str),
}

impl<'a> From<&'a str> for OutputLanguage<'a> {
    fn from(setting: &'a str) -> Self {
        let setting = setting.trim();
        if setting.is_empty() || setting.eq_ignore_ascii_case("auto") {
            Self::Auto
        } else {
            Self::Locked(setting)
        }
    }
}

impl OutputLanguage<'_> {
    /// Returns the unwrapped language rule for the dynamic `output_language` section.
    pub fn system_rule(self) -> String {
        let rule = match self {
            Self::Auto => {
                "Follow the language of the user's current input for explanations and decision notes."
                    .to_string()
            }
            Self::Locked(language) => {
                let display = language_name(language);
                format!(
                    "Always respond in {display} for explanations and decision notes, even when the user writes in another language."
                )
            }
        };
        format!("{rule} {PRESERVE_OUTPUT_LITERALS}")
    }
}

fn language_name(language: &str) -> Cow<'static, str> {
    let language = language.trim().to_ascii_lowercase();
    let name = match language.as_str() {
        "en" | "en-us" | "en-gb" | "english" => "English",
        "zh" | "zh-cn" | "zh-hans" | "chinese" | "中文" | "简体中文" => "Chinese (简体中文)",
        "zh-tw" | "zh-hk" | "zh-hant" | "繁體中文" | "繁体中文" => {
            "Traditional Chinese (繁體中文)"
        }
        "ja" | "ja-jp" | "japanese" => "Japanese (日本語)",
        "de" | "de-de" | "german" => "German",
        "fr" | "fr-fr" | "french" => "French",
        "pt" | "pt-br" | "portuguese" => "Portuguese",
        "ru" | "ru-ru" | "russian" => "Russian",
        other => {
            let name = other
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('`', "&#96;")
                .replace(['\r', '\n'], " ");
            return format!("the language identified by `{name}`").into();
        }
    };
    name.into()
}

/// Returns an optional override for legacy callers that omit a rule for English.
/// Use [`OutputLanguage::system_rule`] for layered prompts, including explicit English.
pub fn output_language_system_rule(language: &str) -> Option<String> {
    match language.trim().to_ascii_lowercase().as_str() {
        "" | "en" | "en-us" | "english" => None,
        normalized => Some(OutputLanguage::from(normalized).system_rule()),
    }
}
