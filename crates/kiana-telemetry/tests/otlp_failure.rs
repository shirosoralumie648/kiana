use crate::common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::collector::{
    spawn_collector_with, spawn_collector_with_headers, spawn_collector_with_response,
};
use kiana_telemetry::metrics::{DropReason, TELEMETRY_DROPPED};
use kiana_telemetry::otel::{OtlpExporter, OtlpSignal, OtlpSignalConfig, TelemetrySettings};

#[tokio::test]
async fn http_diagnostics_are_redacted_and_success_clears_last_export_error() {
    let calls = AtomicUsize::new(0);
    let (endpoint, _) =
        spawn_collector_with_response(3, move |_| match calls.fetch_add(1, Ordering::Relaxed) {
            0 => (
                401,
                Duration::ZERO,
                "",
                r#"{"message":"Denied: custom-credential at /home/alice/secret"}"#,
            ),
            1 => (
                404,
                Duration::ZERO,
                "",
                r#"{"message":"Trace route unavailable"}"#,
            ),
            _ => (200, Duration::ZERO, "", "{}"),
        })
        .await;
    let exporter =
        OtlpExporter::from_settings_with_env(&TelemetrySettings::default(), |key| match key {
            "OTEL_EXPORTER_OTLP_ENDPOINT" => Some(endpoint.clone()),
            "OTEL_EXPORTER_OTLP_HEADERS" => Some("x-collector-auth=custom-credential".into()),
            _ => None,
        })
        .unwrap();
    let spans = [common::span("trace")];
    let denied = exporter.export_spans(&spans).await.unwrap_err();
    assert_eq!(denied.status, Some(401));
    assert!(
        denied
            .message
            .contains("Denied: [REDACTED] at <local-path>"),
        "{denied}"
    );
    assert!(denied.message.contains("OTEL_EXPORTER_OTLP_HEADERS"));
    assert!(!denied.message.contains("custom-credential"));
    assert_eq!(exporter.last_export_error(), Some(denied.to_string()));
    assert_eq!(
        exporter.export_spans(&[]).await.unwrap().attempted_requests,
        0
    );
    assert_eq!(exporter.last_export_error(), Some(denied.to_string()));

    let missing = exporter.export_spans(&spans).await.unwrap_err();
    assert_eq!(missing.status, Some(404));
    assert!(missing.message.contains("Trace route unavailable"));
    assert!(missing.message.contains("/v1/traces path"));
    assert_eq!(exporter.last_export_error(), Some(missing.to_string()));

    assert_eq!(
        exporter.export_spans(&spans).await.unwrap().exported_spans,
        1
    );
    assert_eq!(exporter.last_export_error(), None);
}

#[tokio::test]
async fn traces_500_does_not_block_others() {
    let (endpoint, mut requests) = spawn_collector_with(3, |request| {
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
    assert_eq!(outcome.attempted_requests, 3);
    assert_eq!(outcome.exported_logs, 1);
    assert_eq!(outcome.exported_metrics, 1);
    assert_eq!(outcome.exported_spans, 0);
    assert_eq!(outcome.failures.len(), 1);
    assert_eq!(
        exporter.dropped_count(OtlpSignal::Traces, DropReason::ExportFailed),
        1
    );
    let error = exporter.last_export_error().unwrap();
    assert!(error.contains("traces") && error.contains("500"), "{error}");
}

#[tokio::test]
async fn timeout_is_configurable() {
    let (endpoint, mut requests) = spawn_collector_with(3, |_| (200, Duration::from_secs(2))).await;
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
        Duration::from_millis(800),
        exporter.export_spans_best_effort(&[common::span("trace")]),
    )
    .await
    .expect("custom timeout applied to all attempts");
    assert_eq!(outcome.attempted_requests, 3);
    assert_eq!(outcome.failures.len(), 1);
    let error = exporter.last_export_error().unwrap();
    assert!(
        error.contains("traces") && error.contains("timeout"),
        "{error}"
    );
    for _ in 0..3 {
        assert_eq!(requests.try_recv().unwrap().path, "/v1/traces");
    }
}

#[tokio::test]
async fn retryable_errors_have_bounded_exponential_backoff() {
    let (endpoint, mut requests) = spawn_collector_with(3, |_| (502, Duration::ZERO)).await;
    let exporter = OtlpExporter::from_settings_with_env(&TelemetrySettings::default(), |key| {
        (key == "OTEL_EXPORTER_OTLP_ENDPOINT").then(|| endpoint.clone())
    })
    .unwrap();
    let began = Instant::now();
    let outcome = exporter
        .export_spans_best_effort(&[common::span("trace")])
        .await;
    assert_eq!(outcome.attempted_requests, 3);
    assert!(began.elapsed() >= Duration::from_millis(75));
    assert_eq!(outcome.failures.len(), 1);
    for _ in 0..3 {
        assert_eq!(requests.try_recv().unwrap().path, "/v1/traces");
    }
}

#[tokio::test]
async fn throttled_request_observes_retry_after_and_can_recover() {
    let calls = AtomicUsize::new(0);
    let (endpoint, mut requests) = spawn_collector_with_headers(2, move |_| {
        if calls.fetch_add(1, Ordering::Relaxed) == 0 {
            (429, Duration::ZERO, "Retry-After: 1\r\n")
        } else {
            (200, Duration::ZERO, "")
        }
    })
    .await;
    let exporter = OtlpExporter::from_settings_with_env(&TelemetrySettings::default(), |key| {
        (key == "OTEL_EXPORTER_OTLP_ENDPOINT").then(|| endpoint.clone())
    })
    .unwrap();
    let began = Instant::now();
    let outcome = exporter
        .export_spans(&[common::span("trace")])
        .await
        .unwrap();
    assert!(began.elapsed() >= Duration::from_secs(1));
    assert_eq!(outcome.attempted_requests, 2);
    assert_eq!(outcome.exported_spans, 1);
    assert_eq!(
        requests.try_recv().unwrap().body,
        requests.try_recv().unwrap().body
    );
    assert_eq!(
        exporter.dropped_count(OtlpSignal::Traces, DropReason::ExportFailed),
        0
    );
}

#[tokio::test]
async fn failed_drop_metric_export_preserves_counters_until_delivery() {
    let calls = AtomicUsize::new(0);
    let (endpoint, mut requests) = spawn_collector_with(2, move |_| {
        let status = if calls.fetch_add(1, Ordering::Relaxed) == 0 {
            500
        } else {
            200
        };
        (status, Duration::ZERO)
    })
    .await;
    let exporter =
        OtlpExporter::from_settings_with_env(&TelemetrySettings::default(), |key| match key {
            "OTEL_EXPORTER_OTLP_ENDPOINT" => Some(endpoint.clone()),
            "OTEL_EXPORTER_OTLP_PROTOCOL" => Some("http/json".into()),
            _ => None,
        })
        .unwrap();
    exporter.note_dropped(OtlpSignal::Traces, DropReason::ExportFailed, 2);
    assert!(exporter.try_enqueue_metric(common::metric()));
    assert_eq!(exporter.flush().await.failures.len(), 1);
    assert_eq!(
        exporter.dropped_count(OtlpSignal::Metrics, DropReason::ExportFailed),
        1
    );
    exporter.note_dropped(OtlpSignal::Traces, DropReason::ExportFailed, 3);
    assert_eq!(exporter.flush().await.exported_metrics, 2);
    assert_eq!(exporter.flush().await.attempted_requests, 0);
    let first = requests.try_recv().unwrap();
    let delivered = requests.try_recv().unwrap();
    assert_eq!(first.path, "/v1/metrics");
    assert_eq!(delivered.path, "/v1/metrics");
    let data: serde_json::Value = serde_json::from_slice(&delivered.body).unwrap();
    let metric = &data["resourceMetrics"][0]["scopeMetrics"][0]["metrics"][0];
    assert_eq!(metric["name"], TELEMETRY_DROPPED);
    let points = metric["sum"]["dataPoints"].as_array().unwrap();
    assert_eq!(points.len(), 2);
    assert_eq!(points[0]["asDouble"], 5.0);
    assert_eq!(points[0]["attributes"][0]["value"]["stringValue"], "traces");
    assert_eq!(points[1]["asDouble"], 1.0);
    assert_eq!(
        points[1]["attributes"][0]["value"]["stringValue"],
        "metrics"
    );
}

#[tokio::test]
async fn failed_synthetic_drop_measurements_do_not_amplify_drop_counts() {
    let settings = TelemetrySettings {
        metrics: OtlpSignalConfig {
            headers: Some([("x-otlp-token".into(), "invalid\nvalue".into())].into()),
            ..OtlpSignalConfig::default()
        },
        ..TelemetrySettings::default()
    };
    let exporter = OtlpExporter::from_settings_with_env(&settings, |_| None).unwrap();
    exporter.note_dropped(OtlpSignal::Traces, DropReason::ExportFailed, 2);
    assert!(exporter.try_enqueue_metric(common::metric()));
    for _ in 0..3 {
        let outcome = exporter.flush().await;
        assert_eq!(outcome.attempted_requests, 1);
        assert_eq!(outcome.failures.len(), 1);
        assert!(outcome.failures[0].contains("invalid OTLP request header value"));
        assert_eq!(
            exporter.dropped_count(OtlpSignal::Metrics, DropReason::ExportFailed),
            1
        );
        assert_eq!(
            exporter.dropped_count(OtlpSignal::Traces, DropReason::ExportFailed),
            2
        );
    }
}
