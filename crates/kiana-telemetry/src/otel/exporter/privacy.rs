//! 在 OTLP 编码前按隐私设置筛选属性并处理本地路径，保持进程内记录可独立查询。

use crate::capture::{ContentCapture, is_content_key};
use crate::env::parse_env_bool;
use crate::index::{SpanStatus, StoredSpan};
use crate::memory::RecordedTelemetryMeasurement;
use crate::privacy_pipelines::{REDACTED, is_sensitive_key, scrub_text};
use crate::w3c::{SpanId, TraceId};

use super::super::settings::TelemetrySettings;
use super::super::types::{AnyValue, KeyValue, LogRecord, Resource};

// Path redaction is on by default. Only an explicit false keeps local paths.
const REDACT_LOCAL_PATHS_ENV: &str = "KIANA_OTLP_REDACT_LOCAL_PATHS";

pub(super) struct ExportPrivacy {
    capture: ContentCapture,
    scrub_paths: bool,
}

impl ExportPrivacy {
    pub(super) fn from_settings(
        settings: &TelemetrySettings,
        env: &impl Fn(&str) -> Option<String>,
    ) -> Self {
        Self::new(
            settings.capture_with_env(env),
            env(REDACT_LOCAL_PATHS_ENV).as_deref(),
        )
    }

    fn new(capture: ContentCapture, redact_local_paths: Option<&str>) -> Self {
        Self {
            capture,
            scrub_paths: redact_local_paths.and_then(parse_env_bool).unwrap_or(true),
        }
    }

    pub(super) fn capture(&self) -> ContentCapture {
        self.capture
    }

    pub(super) fn resource(&self, mut resource: Resource) -> Resource {
        let mut truncated = false;
        self.filter_fields(&mut resource.attributes, &mut truncated);
        if truncated {
            mark_truncated(&mut resource.attributes);
        }
        resource
    }

    pub(super) fn span(&self, span: &mut StoredSpan) {
        self.text(&mut span.name);
        if let SpanStatus::Error { error: Some(error) } = &mut span.status {
            self.text(&mut error.name);
            self.text(&mut error.message);
        }
        self.capture
            .filter_attributes_for_export(&mut span.attributes, self.scrub_paths);
        for event in &mut span.events {
            self.text(&mut event.name);
            self.capture
                .filter_attributes_for_export(&mut event.attributes, self.scrub_paths);
        }
        for link in &mut span.links {
            if let Some(attributes) = &mut link.attributes {
                self.capture
                    .filter_attributes_for_export(attributes, self.scrub_paths);
            }
        }
    }

    pub(super) fn metric(&self, metric: &mut RecordedTelemetryMeasurement) {
        self.text(&mut metric.name);
        for text in metric.description.iter_mut().chain(metric.unit.iter_mut()) {
            self.text(text);
        }
        self.capture
            .filter_attributes_for_export(&mut metric.attributes, self.scrub_paths);
    }

    pub(super) fn log(&self, log: &mut LogRecord) {
        self.text(&mut log.severity_text);
        normalize_log_id(&mut log.trace_id, TraceId::from_hex);
        normalize_log_id(&mut log.span_id, SpanId::from_hex);
        validate_timestamp(&mut log.time_unix_nano);
        validate_timestamp(&mut log.observed_time_unix_nano);
        let mut truncated = false;
        self.filter_fields(&mut log.attributes, &mut truncated);
        if !self.capture.is_enabled() {
            log.body = None;
        } else if let Some(body) = &mut log.body {
            self.scrub_value(body, &mut truncated);
            let mut limit = ContentLimit::new(self.capture);
            if !limit.retain_value(body) {
                log.body = None;
            }
            truncated |= limit.truncated;
        }
        if truncated {
            mark_truncated(&mut log.attributes);
        }
    }

    fn text(&self, text: &mut String) {
        scrub_text(text, self.scrub_paths);
    }

    fn filter_fields(&self, fields: &mut Vec<KeyValue>, truncated: &mut bool) {
        fields.retain_mut(|field| {
            let content = is_content_key(&field.key);
            if is_sensitive_key(&field.key) || (content && !self.capture.is_enabled()) {
                return false;
            }
            self.text(&mut field.key);
            self.scrub_value(&mut field.value, truncated);
            if content {
                let mut limit = ContentLimit::new(self.capture);
                let retained = limit.retain_value(&mut field.value);
                *truncated |= limit.truncated;
                return retained;
            }
            true
        });
    }

    fn scrub_value(&self, value: &mut AnyValue, truncated: &mut bool) {
        match value {
            AnyValue::StringValue(text) => self.text(text),
            AnyValue::IntValue(text) if text.parse::<i64>().is_err() => {
                *value = AnyValue::StringValue(REDACTED.into());
            }
            AnyValue::KvlistValue(list) => self.filter_fields(&mut list.values, truncated),
            AnyValue::ArrayValue(list) => {
                if let [AnyValue::StringValue(key), value] = list.values.as_mut_slice()
                    && is_sensitive_key(key)
                {
                    *value = AnyValue::StringValue(REDACTED.into());
                }
                for value in &mut list.values {
                    self.scrub_value(value, truncated);
                }
            }
            _ => {}
        }
    }
}

fn normalize_log_id<T>(id: &mut Option<String>, parse: fn(&str) -> Option<T>) {
    *id = id.take().and_then(|mut text| {
        text.make_ascii_lowercase();
        parse(&text).map(|_| text)
    });
}

fn validate_timestamp(timestamp: &mut String) {
    if !timestamp.bytes().all(|byte| byte.is_ascii_digit()) || timestamp.parse::<u64>().is_err() {
        timestamp.clear();
        timestamp.push('0');
    }
}

fn mark_truncated(fields: &mut Vec<KeyValue>) {
    fields.retain(|field| field.key != "truncated");
    fields.push(KeyValue {
        key: "truncated".into(),
        value: AnyValue::BoolValue(true),
    });
}

struct ContentLimit {
    remaining: usize,
    truncated: bool,
}

impl ContentLimit {
    fn new(capture: ContentCapture) -> Self {
        Self {
            remaining: capture.max_chars(),
            truncated: false,
        }
    }

    fn spend(&mut self, chars: usize) -> bool {
        if chars > self.remaining {
            self.remaining = 0;
            self.truncated = true;
            return false;
        }
        self.remaining -= chars;
        true
    }

    // Keep a valid AnyValue tree. Count text and keys by Unicode characters,
    // including one character of overhead for each entry of a list.
    fn retain_value(&mut self, value: &mut AnyValue) -> bool {
        match value {
            AnyValue::StringValue(text) => {
                if let Some((end, _)) = text.char_indices().nth(self.remaining) {
                    text.truncate(end);
                    self.remaining = 0;
                    self.truncated = true;
                } else {
                    self.remaining -= text.chars().count();
                }
                true
            }
            AnyValue::IntValue(text) => self.spend(text.chars().count()),
            AnyValue::DoubleValue(number) => self.spend(number.to_string().len()),
            AnyValue::BoolValue(flag) => self.spend(if *flag { 4 } else { 5 }),
            AnyValue::KvlistValue(list) => {
                list.values.retain_mut(|field| {
                    self.spend(1 + field.key.chars().count()) && self.retain_value(&mut field.value)
                });
                true
            }
            AnyValue::ArrayValue(list) => {
                list.values
                    .retain_mut(|value| self.spend(1) && self.retain_value(value));
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::convert::{log_record, string_key_value};
    use super::super::super::types::{ArrayValue, KvlistValue};
    use super::*;

    #[test]
    fn path_redaction_environment_defaults_to_enabled() {
        for (value, expected) in [
            (None, "<local-path>"),
            (Some(" 1 "), "<local-path>"),
            (Some("YeS"), "<local-path>"),
            (Some("yes please"), "<local-path>"),
            (Some("0"), "/home/alice/private"),
            (Some("false"), "/home/alice/private"),
            (Some("NO"), "/home/alice/private"),
            (Some(" oFf "), "/home/alice/private"),
            (Some(""), "/home/alice/private"),
        ] {
            let privacy = ExportPrivacy::from_settings(&TelemetrySettings::default(), &|key| {
                value
                    .filter(|_| key == REDACT_LOCAL_PATHS_ENV)
                    .map(str::to_owned)
            });
            let mut text = "/home/alice/private".to_owned();
            privacy.text(&mut text);
            assert_eq!(text, expected, "{value:?}");
        }
    }

    #[test]
    fn disabled_capture_removes_the_body_and_keeps_safe_metadata() {
        let mut log = log_record(
            "message",
            vec![
                string_key_value("note", "/home/alice/private"),
                string_key_value("provider.private_key", "opaque-secret"),
                string_key_value("gen_ai.input.messages", "message"),
            ],
            Some("password=opaque-secret".into()),
            Some("0000000000000000".into()),
        );
        log.time_unix_nano = "password=opaque-secret".into();
        log.observed_time_unix_nano = "18446744073709551615".into();
        ExportPrivacy::new(ContentCapture::disabled(), None).log(&mut log);
        assert!(log.body.is_none());
        assert!(log.trace_id.is_none());
        assert!(log.span_id.is_none());
        assert_eq!(log.time_unix_nano, "0");
        assert_eq!(log.observed_time_unix_nano, "18446744073709551615");
        assert_eq!(log.attributes, [string_key_value("note", "<local-path>")]);
    }

    #[test]
    fn enabled_capture_scrubs_and_bounds_a_structured_body() {
        let mut log = log_record(
            "",
            vec![
                string_key_value("note", "/home/alice/kept"),
                string_key_value("truncated", "upstream value"),
            ],
            Some("0123456789ABCDEF0123456789ABCDEF".into()),
            Some("0123456789ABCDEF".into()),
        );
        log.body = Some(AnyValue::ArrayValue(ArrayValue {
            values: vec![
                AnyValue::KvlistValue(KvlistValue {
                    values: vec![
                        string_key_value("access_token", "opaque-secret"),
                        string_key_value("text", "password=inline 🦀🦀🦀🦀"),
                    ],
                }),
                AnyValue::StringValue("discarded tail".into()),
            ],
        }));
        let capture = ContentCapture::from_settings(true, 28, None);
        ExportPrivacy::new(capture, Some("false")).log(&mut log);
        assert_eq!(
            log.trace_id.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
        assert_eq!(log.span_id.as_deref(), Some("0123456789abcdef"));
        assert_eq!(
            log.body,
            Some(AnyValue::ArrayValue(ArrayValue {
                values: vec![AnyValue::KvlistValue(KvlistValue {
                    values: vec![string_key_value("text", "password=[REDACTED] 🦀🦀")],
                })],
            })),
        );
        assert_eq!(
            log.attributes,
            [
                string_key_value("note", "/home/alice/kept"),
                KeyValue {
                    key: "truncated".into(),
                    value: AnyValue::BoolValue(true)
                },
            ],
        );
    }
}
