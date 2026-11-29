mod common;

use std::time::Duration;

use common::collector::spawn_collector_with;
use kiana_telemetry::otel::{OtlpExporter, OtlpSignalConfig, TelemetrySettings};

#[tokio::test]
async fn traces_500_does_not_block_others() {
    let (endpoint, mut requests) = spawn_collector_with(4, |request| {
        if request.path == "/v1/traces" {
            (500, Duration::from_millis(100))
        } else {
            (200, Duration::ZERO)
        }
    })
    .await;
    let exporter = OtlpExporter::from_settings_with_env(&TelemetrySettings::default(), |key| {
        (key == "OTEL_EXPORTER_OTLP_ENDPOINT").then(|| endpoint.clone())
    })
    .unwrap();
    assert!(exporter.try_enqueue_span(common::span("trace")));
    assert!(exporter.try_enqueue_metric(common::metric()));
    assert!(exporter.try_enqueue_log(common::log()));
    let mut flush = std::pin::pin!(exporter.flush());
    let mut paths = Vec::new();
    for _ in 0..3 {
        tokio::select! {
            biased;
            request = requests.recv() => paths.push(request.unwrap().path),
            _ = &mut flush => panic!("flush completed before all three signals reached the collector"),
        }
    }
    paths.sort();
    assert_eq!(paths, ["/v1/logs", "/v1/metrics", "/v1/traces"]);
    let outcome = flush.await;
    assert_eq!(requests.recv().await.unwrap().path, "/v1/traces");
    assert_eq!(outcome.attempted_requests, 4);
    assert_eq!(outcome.exported_logs, 1);
    assert_eq!(outcome.exported_metrics, 1);
    assert_eq!(outcome.exported_spans, 0);
    assert_eq!(outcome.failures.len(), 1);
    let error = exporter.last_export_error().unwrap();
    assert!(error.contains("traces") && error.contains("500"), "{error}");
}

#[tokio::test]
async fn timeout_is_configurable() {
    let (endpoint, mut requests) = spawn_collector_with(2, |_| (200, Duration::from_secs(2))).await;
    let settings = TelemetrySettings {
        traces: OtlpSignalConfig {
            timeout_ms: Some(100),
            ..OtlpSignalConfig::default()
        },
        ..TelemetrySettings::default()
    };
    let exporter = OtlpExporter::from_settings_with_env(&settings, |key| {
        (key == "OTEL_EXPORTER_OTLP_ENDPOINT").then(|| endpoint.clone())
    })
    .unwrap();
    let outcome = tokio::time::timeout(
        Duration::from_millis(400),
        exporter.export_spans_best_effort(&[common::span("trace")]),
    )
    .await
    .expect("custom timeout applied to both attempts");
    assert_eq!(outcome.attempted_requests, 2);
    assert_eq!(outcome.failures.len(), 1);
    let error = exporter.last_export_error().unwrap();
    assert!(
        error.contains("traces") && error.contains("timeout"),
        "{error}"
    );
    for _ in 0..2 {
        assert_eq!(requests.try_recv().unwrap().path, "/v1/traces");
    }
}

#[tokio::test]
async fn retry_at_most_once() {
    let (endpoint, mut requests) = spawn_collector_with(3, |_| (500, Duration::ZERO)).await;
    let exporter = OtlpExporter::from_settings_with_env(&TelemetrySettings::default(), |key| {
        (key == "OTEL_EXPORTER_OTLP_ENDPOINT").then(|| endpoint.clone())
    })
    .unwrap();
    let outcome = exporter
        .export_spans_best_effort(&[common::span("trace")])
        .await;
    assert_eq!(outcome.attempted_requests, 2);
    assert_eq!(outcome.failures.len(), 1);
    for _ in 0..2 {
        assert_eq!(requests.try_recv().unwrap().path, "/v1/traces");
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(100), requests.recv())
            .await
            .is_err()
    );
}
