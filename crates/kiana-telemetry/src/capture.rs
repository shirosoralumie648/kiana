//! 内容捕获开关（GenAI 语义约定）。
//!
//! Content stays out of telemetry by default. The legacy GenAI environment
//! variable takes precedence over settings when present.

use crate::index::{AttributeValue, SpanAttributes};

/// 内容捕获环境变量名。
pub const CAPTURE_MESSAGE_CONTENT_ENV: &str = "OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT";

/// 内容捕获开关。
pub const DEFAULT_CONTENT_CAPTURE_MAX_CHARS: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentCapture {
    enabled: bool,
    max_chars: usize,
}

impl Default for ContentCapture {
    fn default() -> Self {
        Self::disabled()
    }
}

impl ContentCapture {
    pub fn disabled() -> Self {
        Self::from_settings(false, DEFAULT_CONTENT_CAPTURE_MAX_CHARS, None)
    }

    pub fn enabled() -> Self {
        Self::from_settings(true, DEFAULT_CONTENT_CAPTURE_MAX_CHARS, None)
    }

    pub fn from_env() -> Self {
        Self::from_value(std::env::var(CAPTURE_MESSAGE_CONTENT_ENV).ok().as_deref())
    }

    pub fn from_value(value: Option<&str>) -> Self {
        Self::from_settings(false, DEFAULT_CONTENT_CAPTURE_MAX_CHARS, value)
    }

    pub fn from_settings(enabled: bool, max_chars: usize, legacy_env: Option<&str>) -> Self {
        Self {
            enabled: legacy_env.map_or(enabled, |value| value.trim().eq_ignore_ascii_case("true")),
            max_chars,
        }
    }

    /// Captures at most the configured number of Unicode scalar values.
    pub fn capture(self, value: &str) -> Option<(&str, bool)> {
        if !self.enabled {
            return None;
        }
        match value.char_indices().nth(self.max_chars) {
            Some((end, _)) => Some((&value[..end], true)),
            None => Some((value, false)),
        }
    }

    /// 是否开启。
    pub fn is_enabled(self) -> bool {
        self.enabled
    }

    /// Apply the capture policy to known message, tool, and file content attributes.
    pub fn filter_attributes(self, attributes: &mut SpanAttributes) {
        let mut truncated = false;
        attributes.retain(|key, value| {
            if !matches!(
                key.as_str(),
                "gen_ai.input.messages"
                    | "gen_ai.output.messages"
                    | "gen_ai.tool.call.arguments"
                    | "gen_ai.tool.call.result"
                    | "kiana.file.content"
            ) {
                return true;
            }
            if !self.enabled {
                return false;
            }
            match value {
                AttributeValue::String(content) => {
                    if let Some((prefix, true)) = self.capture(content) {
                        let end = prefix.len();
                        content.truncate(end);
                        truncated = true;
                    }
                }
                AttributeValue::StringArray(contents) => {
                    let mut remaining = self.max_chars;
                    contents.retain_mut(|content| {
                        if remaining == 0 {
                            truncated = true;
                            return false;
                        }
                        if let Some((end, _)) = content.char_indices().nth(remaining) {
                            content.truncate(end);
                            truncated = true;
                            remaining = 0;
                        } else {
                            remaining -= content.chars().count();
                        }
                        true
                    });
                }
                _ => return false,
            }
            true
        });
        if truncated {
            attributes.insert("truncated".into(), AttributeValue::Boolean(true));
        }
    }

    pub fn maybe(self, value: &str) -> Option<&str> {
        self.capture(value).map(|(content, _)| content)
    }

    pub fn maybe_string(self, value: &str) -> Option<String> {
        self.maybe(value).map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_true_enables_capture() {
        assert!(ContentCapture::from_value(Some("true")).is_enabled());
        assert!(ContentCapture::from_value(Some("TRUE")).is_enabled());
        assert!(ContentCapture::from_value(Some(" true ")).is_enabled());
        for value in [None, Some(""), Some("1"), Some("yes"), Some("false")] {
            assert!(!ContentCapture::from_value(value).is_enabled(), "{value:?}");
        }
    }

    #[test]
    fn disabled_never_returns_content() {
        let capture = ContentCapture::disabled();
        assert_eq!(capture.maybe("secret prompt"), None);
        assert_eq!(capture.maybe_string("secret prompt"), None);
        let capture = ContentCapture::enabled();
        assert_eq!(capture.maybe("secret prompt"), Some("secret prompt"));
        assert_eq!(
            capture.maybe_string("secret prompt"),
            Some("secret prompt".to_string())
        );
    }
}
