use crate::common;

use kiana_telemetry::capture::{CAPTURE_MESSAGE_CONTENT_ENV, DEFAULT_CONTENT_CAPTURE_MAX_CHARS};
use kiana_telemetry::otel::{
    LogRecord, OtlpExporter, SeverityNumber, TelemetrySettings, encode_trace_body,
    log_record_with_severity, trace_request,
};
use kiana_telemetry::{AttributeValue, ContentCapture};

#[test]
fn off_by_default() {
    let body = "private content".repeat(600);
    let mut span = common::span("turn");
    for key in [
        "gen_ai.input.messages",
        "gen_ai.output.messages",
        "gen_ai.tool.call.arguments",
        "gen_ai.tool.call.result",
        "kiana.file.content",
    ] {
        span.attributes
            .insert(key.into(), AttributeValue::String(body.clone()));
    }
    let capture = ContentCapture::default();
    assert_eq!(capture.capture(&body), None);
    capture.filter_attributes(&mut span.attributes);
    assert!(span.attributes.is_empty());
    let request = trace_request("kiana", &[span]);
    let output = String::from_utf8(encode_trace_body(&request)).unwrap();
    assert!(!output.contains("private content"));
}

#[test]
fn on_truncates() {
    let mut span = common::span("turn");
    let body = "🦀".repeat(8_192);
    span.attributes.insert(
        "gen_ai.tool.call.result".into(),
        AttributeValue::String(body.clone()),
    );
    let capture = ContentCapture::enabled();
    capture.filter_attributes(&mut span.attributes);
    let AttributeValue::String(content) = &span.attributes["gen_ai.tool.call.result"] else {
        panic!("enabled content must stay a string");
    };
    assert_eq!(content.chars().count(), DEFAULT_CONTENT_CAPTURE_MAX_CHARS);
    assert_eq!(span.attributes["truncated"], AttributeValue::Boolean(true));
    let capture = ContentCapture::from_settings(true, 3, None);
    assert_eq!(capture.capture(&body), Some(("🦀🦀🦀", true)));
    assert_eq!(capture.capture("🦀éa"), Some(("🦀éa", false)));
}

#[test]
fn legacy_env_still_enables() {
    let exporter = OtlpExporter::from_settings_with_env(&TelemetrySettings::default(), |key| {
        (key == CAPTURE_MESSAGE_CONTENT_ENV).then(|| "1".into())
    })
    .unwrap();
    assert!(exporter.content_capture().is_enabled());

    let settings = TelemetrySettings {
        content_capture: true,
        ..TelemetrySettings::default()
    };
    for value in ["0", "false", "NO", " off ", "", "maybe"] {
        let exporter = OtlpExporter::from_settings_with_env(&settings, |key| {
            (key == CAPTURE_MESSAGE_CONTENT_ENV).then(|| value.into())
        })
        .unwrap();
        assert!(!exporter.content_capture().is_enabled(), "{value:?}");
    }
}

#[test]
fn log_record_severity_numbers() {
    for (severity, number) in [
        (SeverityNumber::Error, 17),
        (SeverityNumber::Warn, 13),
        (SeverityNumber::Info, 9),
        (SeverityNumber::Debug, 5),
    ] {
        let record = log_record_with_severity(severity, "", None, Vec::new(), None, None);
        assert_eq!(record.severity_number.as_i32(), number);
        let wire = serde_json::to_value(&record).unwrap();
        assert_eq!(wire["severityNumber"], number);
        assert_eq!(serde_json::from_value::<LogRecord>(wire).unwrap(), record);
    }
}
