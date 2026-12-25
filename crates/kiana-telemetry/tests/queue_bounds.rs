use crate::common;

use common::collector::spawn_collector;
use kiana_telemetry::metrics::{DropReason, TELEMETRY_DROPPED};
use kiana_telemetry::otel::settings::DEFAULT_MAX_QUEUED_PER_SIGNAL;
use kiana_telemetry::otel::{OtlpExporter, OtlpSignal, TelemetrySettings};
use serde_json::Value;

#[test]
fn flood_drops_and_counts() {
    let exporter =
        OtlpExporter::from_settings_with_env(&TelemetrySettings::default(), |_| None).unwrap();
    let accepted = (0..5_000)
        .filter(|_| exporter.try_enqueue_span(common::span("turn")))
        .count();
    assert_eq!(accepted, DEFAULT_MAX_QUEUED_PER_SIGNAL);
    assert_eq!(exporter.buffered(), (accepted, 0, 0));
    assert_eq!(
        exporter.dropped_count(OtlpSignal::Traces, DropReason::QueueFull) + accepted as u64,
        5_000
    );
    for _ in 0..DEFAULT_MAX_QUEUED_PER_SIGNAL {
        assert!(exporter.try_enqueue_log(common::log()));
        assert!(exporter.try_enqueue_metric(common::metric()));
    }
    assert!(!exporter.try_enqueue_log(common::log()));
    assert!(!exporter.try_enqueue_metric(common::metric()));
    assert_eq!(
        exporter.dropped_count(OtlpSignal::Logs, DropReason::QueueFull),
        1
    );
    assert_eq!(
        exporter.dropped_count(OtlpSignal::Metrics, DropReason::QueueFull),
        1
    );
    assert_eq!(exporter.buffered(), (accepted, accepted, accepted));
}

#[tokio::test]
async fn drop_counter_exported() {
    let (endpoint, mut requests) = spawn_collector(2).await;
    let settings = TelemetrySettings {
        max_queued_per_signal: 64,
        ..TelemetrySettings::default()
    };
    let exporter = OtlpExporter::from_settings_with_env(&settings, |key| match key {
        "OTEL_EXPORTER_OTLP_ENDPOINT" => Some(endpoint.clone()),
        "OTEL_EXPORTER_OTLP_PROTOCOL" => Some("http/json".into()),
        _ => None,
    })
    .unwrap();
    for index in 0..70 {
        assert_eq!(
            exporter.try_enqueue_span(common::span(&format!("span-{index}"))),
            index < 64
        );
    }
    let outcome = exporter.flush().await;
    assert!(outcome.is_success(), "{outcome:?}");
    assert_eq!(outcome.exported_spans, 64);
    assert_eq!(outcome.exported_metrics, 1);
    while let Some(request) = requests.recv().await {
        let value: Value = serde_json::from_slice(&request.body).unwrap();
        if request.path == "/v1/traces" {
            let spans = value["resourceSpans"][0]["scopeSpans"][0]["spans"]
                .as_array()
                .unwrap();
            assert_eq!(spans.last().unwrap()["name"], "span-63");
        } else {
            assert_eq!(request.path, "/v1/metrics");
            let metric = &value["resourceMetrics"][0]["scopeMetrics"][0]["metrics"][0];
            assert_eq!(metric["name"], TELEMETRY_DROPPED);
            let point = &metric["sum"]["dataPoints"][0];
            assert_eq!(point["asDouble"].as_f64(), Some(6.0));
            assert_eq!(
                point["attributes"],
                serde_json::json!([
                    {"key":"signal", "value":{"stringValue":"traces"}},
                    {"key":"reason", "value":{"stringValue":"queue_full"}}
                ])
            );
        }
    }
    assert_eq!(exporter.flush().await.attempted_requests, 0);
}
