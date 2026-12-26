use crate::common;

use std::sync::Arc;
use std::time::Duration;

use common::telemetry::{
    CapturedRequest, Collector, INVALID_HEADER, session_runtime, spawn_collector,
};
use common::{Harness, HarnessOptions, create_harness, run};
use kiana_agent_core::SessionTelemetry;
use kiana_telemetry::SpanAttributes;
use kiana_telemetry::metrics::DropReason;
use kiana_telemetry::otel::{
    OtlpExporter, OtlpSignal, OtlpSignalConfig, SeverityNumber, TelemetrySettings,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

const PERIOD: Duration = Duration::from_secs(1);

fn exporter(collector: Option<&Collector>) -> Arc<OtlpExporter> {
    let signal = OtlpSignalConfig {
        endpoint: collector.map(|collector| collector.endpoint.clone()),
        protocol: Some("http/json".into()),
        headers: collector
            .is_none()
            .then(|| [(INVALID_HEADER.into(), "invalid".into())].into()),
        ..Default::default()
    };
    Arc::new(
        OtlpExporter::from_settings_with_env(
            &TelemetrySettings {
                traces: signal.clone(),
                metrics: signal.clone(),
                logs: signal,
                export_interval_ms: 1000,
                ..Default::default()
            },
            |_| None,
        )
        .expect("exporter"),
    )
}

async fn harness(exporter: &Arc<OtlpExporter>) -> (Harness, Arc<SessionTelemetry>) {
    let telemetry = Arc::new(SessionTelemetry::new().with_exporter(Arc::clone(exporter)));
    let harness = create_harness(HarnessOptions {
        telemetry: Some(Arc::clone(&telemetry)),
        ..Default::default()
    })
    .await;
    // 启动阶段在后台写三条 span 和指标；这里只数测试自己记的，先等它们写完再清掉。
    let memory = telemetry.memory().expect("in-memory telemetry");
    while memory.get_metrics().len() < 3 {
        tokio::task::yield_now().await;
    }
    tokio::task::yield_now().await;
    assert_eq!(memory.drain_spans().len(), 3);
    assert_eq!(memory.drain_metrics().len(), 3);
    (harness, telemetry)
}

async fn record_span(telemetry: &SessionTelemetry) {
    telemetry
        .begin_agent_run("export test")
        .await
        .expect("start test span")
        .finish()
        .await;
    telemetry.end_agent_run();
}

fn record_metric(telemetry: &SessionTelemetry) {
    telemetry
        .context()
        .metrics()
        .expect("metrics context")
        .counter("session.test.measurement", None)
        .add(1.0, None);
}

fn record_log(telemetry: &SessionTelemetry) {
    telemetry.record_log(
        SeverityNumber::Warn,
        "WARN",
        "test log",
        SpanAttributes::new(),
    );
}

fn record_counts(requests: &[CapturedRequest]) -> [usize; 3] {
    let mut counts = [0; 3];
    for request in requests {
        let payload: Value = serde_json::from_slice(&request.body).expect("OTLP JSON");
        match request.path.as_str() {
            "/v1/traces" => {
                counts[0] += payload
                    .pointer("/resourceSpans/0/scopeSpans/0/spans")
                    .and_then(Value::as_array)
                    .expect("spans")
                    .len();
            }
            "/v1/metrics" => {
                for metric in payload
                    .pointer("/resourceMetrics/0/scopeMetrics/0/metrics")
                    .and_then(Value::as_array)
                    .expect("metrics")
                {
                    counts[1] += metric
                        .pointer("/sum/dataPoints")
                        .and_then(Value::as_array)
                        .expect("metric points")
                        .len();
                }
            }
            "/v1/logs" => {
                counts[2] += payload
                    .pointer("/resourceLogs/0/scopeLogs/0/logRecords")
                    .and_then(Value::as_array)
                    .expect("logs")
                    .len();
            }
            path => panic!("unexpected request {path}"),
        }
    }
    counts
}

fn failed_record_counts(exporter: &OtlpExporter) -> [u64; 3] {
    [OtlpSignal::Traces, OtlpSignal::Metrics, OtlpSignal::Logs]
        .map(|signal| exporter.dropped_count(signal, DropReason::ExportFailed))
}

async fn assert_no_duplicate_records(
    telemetry: &SessionTelemetry,
    exporter: &OtlpExporter,
    collector: Option<&Collector>,
) {
    let before = failed_record_counts(exporter);
    let next = telemetry.flush().await;
    if collector.is_some() {
        assert_eq!(next.attempted_requests, 0);
    } else {
        // The failed export leaves a drop-counter metric pending. It can retry without
        // re-enqueueing any trace, application metric, or log records.
        assert_eq!(next.attempted_requests, 1, "{next:?}");
        assert_eq!(next.failures.len(), 1, "{next:?}");
        assert!(next.failures[0].contains("metrics:"), "{next:?}");
        assert_eq!(failed_record_counts(exporter), before);
    }
}

#[tokio::test]
async fn periodic_export_counts() {
    run(async {
        let mut collector = spawn_collector().await;
        let exporter = exporter(collector.as_ref());
        let (harness, telemetry) = harness(&exporter).await;

        record_span(&telemetry).await;
        record_metric(&telemetry);
        telemetry.export_tick().await;

        record_span(&telemetry).await;
        record_log(&telemetry);
        telemetry.export_tick().await;

        record_span(&telemetry).await;
        telemetry.export_tick().await;

        let mut requests = Vec::new();
        if let Some(collector) = &mut collector {
            requests.extend(collector.take_requests());
            assert_eq!(requests.len(), 5);
            assert_eq!(record_counts(&requests), [3, 1, 1]);
        } else {
            assert_eq!(failed_record_counts(&exporter), [3, 1, 1]);
        }
        telemetry.export_tick().await;
        if let Some(collector) = &mut collector {
            assert!(
                collector.take_requests().is_empty(),
                "fourth tick must be empty"
            );
        } else {
            assert_eq!(failed_record_counts(&exporter), [3, 1, 1]);
        }

        record_metric(&telemetry);
        session_runtime(&harness).dispose().await;
        if let Some(collector) = &mut collector {
            requests.extend(collector.take_requests());
            assert_eq!(requests.len(), 6);
            assert_eq!(record_counts(&requests), [3, 2, 1]);
        } else {
            assert_eq!(failed_record_counts(&exporter), [3, 2, 1]);
        }
        assert_no_duplicate_records(&telemetry, &exporter, collector.as_ref()).await;
        for signal in OtlpSignal::ALL {
            assert_eq!(exporter.dropped_count(signal, DropReason::Cancelled), 0);
        }
    })
    .await;
}

#[tokio::test]
async fn flush_does_not_duplicate() {
    run(async {
        let mut collector = spawn_collector().await;
        let exporter = exporter(collector.as_ref());
        let (harness, telemetry) = harness(&exporter).await;
        record_span(&telemetry).await;
        telemetry.export_tick().await;

        if let Some(collector) = &mut collector {
            let requests = collector.take_requests();
            assert_eq!(requests.len(), 1);
            assert_eq!(record_counts(&requests), [1, 0, 0]);
        } else {
            assert_eq!(failed_record_counts(&exporter), [1, 0, 0]);
        }
        session_runtime(&harness).dispose().await;
        if let Some(collector) = &mut collector {
            assert!(collector.take_requests().is_empty());
        } else {
            assert_eq!(failed_record_counts(&exporter), [1, 0, 0]);
        }
        assert_no_duplicate_records(&telemetry, &exporter, collector.as_ref()).await;
        assert_eq!(
            exporter.dropped_count(OtlpSignal::Traces, DropReason::Cancelled),
            0
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn interval_fires_at_configured_period() {
    run(async {
        let exporter = exporter(None);
        let (harness, telemetry) = harness(&exporter).await;
        let runtime = session_runtime(&harness);
        record_metric(&telemetry);
        tokio::task::yield_now().await;

        tokio::time::advance(PERIOD - Duration::from_millis(1)).await;
        assert!(exporter.last_export_error().is_none());
        assert_eq!(telemetry.memory().unwrap().get_metrics().len(), 1);

        tokio::time::advance(Duration::from_millis(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(failed_record_counts(&exporter), [0, 1, 0]);
        assert!(telemetry.memory().unwrap().get_metrics().is_empty());

        record_span(&telemetry).await;
        runtime.dispose().await;
        assert_eq!(failed_record_counts(&exporter), [1, 1, 0]);
        assert_eq!(
            exporter.dropped_count(OtlpSignal::Traces, DropReason::Cancelled),
            0
        );
    })
    .await;
}

#[tokio::test]
async fn cancel_stops_exporter() {
    run(async {
        let mut collector = spawn_collector().await;
        let exporter = exporter(collector.as_ref());
        let telemetry = Arc::new(SessionTelemetry::new().with_exporter(Arc::clone(&exporter)));
        record_span(&telemetry).await;
        record_metric(&telemetry);
        record_log(&telemetry);

        let cancellation = CancellationToken::new();
        let task = tokio::task::spawn_local({
            let cancellation = cancellation.clone();
            let telemetry = Arc::clone(&telemetry);
            async move { telemetry.run_export_loop(&cancellation).await }
        });
        tokio::task::yield_now().await;
        cancellation.cancel();
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("export loop stopped")
            .expect("export task finished cleanly");
        if let Some(collector) = &mut collector {
            assert!(collector.take_requests().is_empty());
        }
        assert_eq!(exporter.last_export_error(), None);
        assert_eq!(exporter.buffered(), (0, 0, 0));
        for signal in OtlpSignal::ALL {
            assert_eq!(exporter.dropped_count(signal, DropReason::Cancelled), 1);
        }
    })
    .await;
}
