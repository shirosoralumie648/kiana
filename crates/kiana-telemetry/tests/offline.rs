mod common;

use kiana_telemetry::otel::{
    OtlpConfig, OtlpExporter, OtlpSignal, TelemetrySettings, resolve_signal,
};

#[tokio::test]
async fn no_requests_when_offline() {
    for offline_setting in [true, false] {
        let settings = TelemetrySettings {
            offline: offline_setting,
            ..TelemetrySettings::default()
        };
        let exporter = OtlpExporter::from_settings_with_env(&settings, |key| match key {
            "OTEL_EXPORTER_OTLP_ENDPOINT" => Some("http://127.0.0.1:1".into()),
            "KIANA_OFFLINE" if !offline_setting => Some("0".into()),
            _ => None,
        })
        .unwrap();
        let span = common::span("offline");
        let log = common::log();
        let metric = common::metric();
        assert!(!exporter.try_enqueue_span(span.clone()));
        assert!(!exporter.try_enqueue_log(log.clone()));
        assert!(!exporter.try_enqueue_metric(metric.clone()));
        for outcome in [
            exporter.export_spans(&[span]).await.unwrap(),
            exporter.export_logs(&[log]).await.unwrap(),
            exporter.export_metrics(&[metric]).await.unwrap(),
            exporter.flush().await,
            exporter.shutdown().await,
        ] {
            assert_eq!(outcome, Default::default());
        }
        assert_eq!(exporter.last_export_error(), None);
    }
}

#[test]
fn default_endpoint_when_unconfigured() {
    let defaults = OtlpConfig::default();
    for signal in OtlpSignal::ALL {
        let resolved = resolve_signal(&TelemetrySettings::default(), signal, |_| None);
        assert!(resolved.enabled);
        assert_eq!(resolved.endpoint, defaults.signal_url(signal.as_str()));
        assert_eq!(resolved.protocol, defaults.protocol);
        assert_eq!(resolved.timeout_ms, defaults.timeout_ms);
        assert_eq!(resolved.headers, defaults.headers);
    }
}
