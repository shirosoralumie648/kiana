//! 内容捕获开关（GenAI 语义约定）。
//!
//! Content stays out of telemetry by default. The legacy GenAI environment
//! variable takes precedence over settings when present.

use crate::env::parse_env_bool;
use crate::index::{AttributeValue, SpanAttributes};
use crate::privacy_pipelines::{REDACTED, is_sensitive_key, scrub_text};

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

pub(crate) fn is_content_key(key: &str) -> bool {
    matches!(
        key,
        "gen_ai.system.instructions"
            | "gen_ai.tool.definitions"
            | "gen_ai.input.messages"
            | "gen_ai.output.messages"
            | "gen_ai.tool.call.arguments"
            | "gen_ai.tool.call.result"
            | "kiana.file.content"
    )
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
            enabled: legacy_env.map_or(enabled, |value| parse_env_bool(value) == Some(true)),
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
        self.filter_attributes_for_export(attributes, false);
    }

    /// 配置的字符上限。
    pub fn max_chars(self) -> usize {
        self.max_chars
    }

    /// 脱敏待写入 span 的正文内容（保留换行和路径，不改写普通文本）。
    pub fn scrub(self, text: &str) -> String {
        let mut text = text.to_owned();
        scrub_text(&mut text, false);
        text
    }

    pub(crate) fn filter_attributes_for_export(
        self,
        attributes: &mut SpanAttributes,
        scrub_paths: bool,
    ) {
        let mut truncated = false;
        for (mut key, mut value) in std::mem::take(attributes) {
            let content = is_content_key(&key);
            if is_sensitive_key(&key) || (content && !self.enabled) {
                continue;
            }
            scrub_text(&mut key, scrub_paths);
            match &mut value {
                AttributeValue::String(text) => scrub_text(text, scrub_paths),
                AttributeValue::StringArray(values) => {
                    if let [key, value] = values.as_mut_slice()
                        && is_sensitive_key(key)
                    {
                        *value = REDACTED.into();
                    }
                    for text in values {
                        scrub_text(text, scrub_paths);
                    }
                }
                _ => {}
            }
            if content {
                match &mut value {
                    AttributeValue::String(content) => {
                        if let Some((prefix, true)) = self.capture(content) {
                            content.truncate(prefix.len());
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
                    _ => continue,
                }
            }
            attributes.entry(key).or_insert(value);
        }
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
    #[test]
    fn enabled_capture_scrubs_token_values_and_secret_headers() {
        let mut attrs = crate::index::SpanAttributes::new();
        attrs.insert(
            "authorization".into(),
            crate::index::AttributeValue::String("credential".into()),
        );
        attrs.insert(
            "gen_ai.input.messages".into(),
            crate::index::AttributeValue::String("Bearer test-token".into()),
        );
        super::ContentCapture::enabled().filter_attributes(&mut attrs);
        assert!(!attrs.contains_key("authorization"));
        assert_eq!(
            attrs["gen_ai.input.messages"],
            crate::index::AttributeValue::String("Bearer [REDACTED]".into())
        );
    }

    use super::*;

    #[test]
    fn capture_respects_env_and_defaults_off() {
        for value in ["1", "true", " TrUE ", "YeS", "on"] {
            assert!(ContentCapture::from_value(Some(value)).is_enabled());
        }
        for value in [None, Some(""), Some("0"), Some("false"), Some("maybe")] {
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

    #[test]
    fn prompt_and_tool_definition_keys_follow_capture_and_scrub() {
        let mut attrs = crate::index::SpanAttributes::new();
        attrs.insert(
            "gen_ai.system.instructions".into(),
            crate::index::AttributeValue::String("token sk-testsecret1234567890abc".into()),
        );
        attrs.insert(
            "gen_ai.tool.definitions".into(),
            crate::index::AttributeValue::String("read tool".into()),
        );
        let mut disabled = attrs.clone();
        ContentCapture::disabled().filter_attributes(&mut disabled);
        assert!(disabled.is_empty(), "{disabled:?}");
        ContentCapture::enabled().filter_attributes(&mut attrs);
        assert_eq!(
            attrs["gen_ai.system.instructions"],
            crate::index::AttributeValue::String("token [REDACTED]".into())
        );
        assert_eq!(
            attrs["gen_ai.tool.definitions"],
            crate::index::AttributeValue::String("read tool".into())
        );
    }

    #[test]
    fn scrub_and_max_chars_are_exposed() {
        let capture = ContentCapture::from_settings(true, 7, None);
        assert_eq!(capture.max_chars(), 7);
        assert_eq!(
            capture.scrub("key sk-testsecret1234567890abc"),
            "key [REDACTED]"
        );
        assert_eq!(capture.capture("abcdefgh"), Some(("abcdefg", true)));
    }
}
