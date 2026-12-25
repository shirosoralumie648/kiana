use crate::common;

use kiana_telemetry::otel::{
    AnyValue, ArrayValue, KeyValue, KvlistValue, OtlpExporter, OtlpSignalConfig, TelemetrySettings,
    string_key_value,
};
use kiana_telemetry::{AttributeValue, SpanStatus, StatusError, StoredSpanEvent, StoredSpanLink};
use serde_json::{Value, json};

use common::collector::spawn_collector;

fn settings(endpoint: &str, capture: bool, max_chars: usize) -> TelemetrySettings {
    let signal = |name: &str| OtlpSignalConfig {
        endpoint: Some(format!("{endpoint}/v1/{name}")),
        protocol: Some("http/json".into()),
        ..Default::default()
    };
    TelemetrySettings {
        traces: signal("traces"),
        logs: signal("logs"),
        metrics: signal("metrics"),
        service_name: "service password=raw-resource-secret".into(),
        content_capture: capture,
        content_capture_max_chars: max_chars,
        ..Default::default()
    }
}

#[tokio::test]
async fn all_three_signals_scrub_secrets_and_paths_at_export() {
    let (endpoint, mut requests) = spawn_collector(3).await;
    let exporter =
        OtlpExporter::from_settings_with_env(&settings(&endpoint, false, 64), |_| None).unwrap();

    let mut span = common::span("open https://alice:raw-url-pass@example.test/v1");
    span.status = SpanStatus::Error {
        error: Some(StatusError {
            name: "error".into(),
            message: "AWS AKIAABCDEFGHIJKLMNOP".into(),
        }),
    };
    span.attributes.insert(
        "/home/alice/raw-key-path".into(),
        AttributeValue::String("github_pat_fake_example_123".into()),
    );
    span.events.push(StoredSpanEvent {
        name: "Basic dXNlcjpwYXNz".into(),
        time_ms: 0.5,
        attributes: [(
            "http.request.header.cookie".into(),
            AttributeValue::String("raw-cookie".into()),
        )]
        .into(),
    });
    span.links.push(StoredSpanLink {
        trace_id: "12345678912345678912345678912345".into(),
        span_id: "1234567891234567".into(),
        attributes: Some(
            [(
                "message".into(),
                AttributeValue::String("api_key=raw-link-secret".into()),
            )]
            .into(),
        ),
    });
    assert!(exporter.try_enqueue_span(span));

    let mut metric = common::metric();
    metric.description = Some(r"read C:\Users\Alice\raw-metric-path".into());
    metric.attributes.insert(
        "provider.private_key".into(),
        AttributeValue::String("raw-metric-secret".into()),
    );
    metric.attributes.insert(
        "gen_ai.usage.output_tokens".into(),
        AttributeValue::Number(3.0),
    );
    metric.attributes.insert(
        "note".into(),
        AttributeValue::String("xoxb-fake_value_123".into()),
    );
    assert!(exporter.try_enqueue_metric(metric));

    let mut log = common::log();
    log.body = Some(AnyValue::KvlistValue(KvlistValue {
        values: vec![string_key_value("body", "raw-log-body")],
    }));
    log.trace_id = Some("password=raw-log-identifier".into());
    log.span_id = Some("0000000000000000".into());
    log.attributes = vec![string_key_value("note", "open /home/alice/raw-log-path")];
    assert!(exporter.try_enqueue_log(log));

    let outcome = exporter.flush().await;
    assert_eq!(outcome.attempted_requests, 3);
    assert!(outcome.failures.is_empty());
    for _ in 0..3 {
        let request = requests.recv().await.unwrap();
        let payload = String::from_utf8(request.body).unwrap();
        assert!(!payload.contains("raw-"), "{}: {payload}", request.path);
        assert!(payload.contains("<local-path>"));
        assert!(payload.contains("password=[REDACTED]"));
        match request.path.as_str() {
            "/v1/traces" => {
                assert!(!payload.contains("dXNlcjpwYXNz"));
                assert!(!payload.contains("AKIA"));
                assert!(!payload.contains("github_pat"));
                assert!(payload.contains("https://[REDACTED]@example.test/v1"));
                assert!(payload.contains("api_key=[REDACTED]"));
            }
            "/v1/metrics" => {
                assert!(!payload.contains("xoxb"));
                assert!(payload.contains("gen_ai.usage.output_tokens"));
            }
            "/v1/logs" => {
                let payload: Value = serde_json::from_str(&payload).unwrap();
                let log = &payload["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0];
                assert!(log.get("body").is_none());
                assert!(log.get("traceId").is_none());
                assert!(log.get("spanId").is_none());
            }
            path => panic!("unexpected signal path {path}"),
        }
    }
}

#[tokio::test]
async fn captured_log_bodies_are_redacted_before_unicode_truncation() {
    let (endpoint, mut requests) = spawn_collector(1).await;
    let exporter = OtlpExporter::from_settings_with_env(&settings(&endpoint, true, 24), |key| {
        (key == "KIANA_OTLP_REDACT_LOCAL_PATHS").then(|| "false".into())
    })
    .unwrap();
    let mut message = common::log();
    message.trace_id = Some("0123456789ABCDEF0123456789ABCDEF".into());
    message.span_id = Some("0123456789ABCDEF".into());
    message.body = Some(AnyValue::StringValue(format!(
        "password=raw-password {}",
        "🦀".repeat(25)
    )));
    message.attributes = vec![
        string_key_value("note", "/home/alice/kept"),
        KeyValue {
            key: "truncated".into(),
            value: AnyValue::BoolValue(false),
        },
        KeyValue {
            key: "truncated".into(),
            value: AnyValue::BoolValue(false),
        },
    ];
    let mut structured = common::log();
    structured.body = Some(AnyValue::KvlistValue(KvlistValue {
        values: vec![
            string_key_value("password", "raw-structured-secret"),
            string_key_value("message", "爱".repeat(25)),
            string_key_value("tail", "too late"),
        ],
    }));
    let mut content_attribute = common::log();
    content_attribute.body = None;
    content_attribute.attributes = vec![KeyValue {
        key: "gen_ai.tool.call.result".into(),
        value: AnyValue::ArrayValue(ArrayValue {
            values: vec![AnyValue::StringValue("é".repeat(32))],
        }),
    }];

    exporter
        .export_logs(&[message, structured, content_attribute])
        .await
        .unwrap();
    let request = requests.recv().await.unwrap();
    let payload = String::from_utf8(request.body).unwrap();
    assert!(!payload.contains("raw-"), "{payload}");
    let payload: Value = serde_json::from_str(&payload).unwrap();
    let records = payload["resourceLogs"][0]["scopeLogs"][0]["logRecords"]
        .as_array()
        .unwrap();
    for record in records {
        let markers: Vec<_> = record["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["key"] == "truncated")
            .cloned()
            .collect();
        assert_eq!(
            markers,
            [json!({"key": "truncated", "value": {"boolValue": true}})]
        );
    }
    assert_eq!(
        records[0]["body"]["stringValue"],
        "password=[REDACTED] 🦀🦀🦀🦀"
    );
    assert_eq!(records[0]["traceId"], "0123456789abcdef0123456789abcdef");
    assert_eq!(records[0]["spanId"], "0123456789abcdef");
    assert_eq!(
        records[0]["attributes"][0]["value"]["stringValue"],
        "/home/alice/kept"
    );
    assert_eq!(
        records[1]["body"]["kvlistValue"]["values"],
        json!([
            {"key": "message", "value": {"stringValue": "爱".repeat(16)}}
        ])
    );
    assert_eq!(
        records[2]["attributes"][0]["value"]["arrayValue"]["values"][0]["stringValue"],
        "é".repeat(23)
    );
}
