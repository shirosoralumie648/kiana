use crate::common;

use kiana_telemetry::otel::{
    OtlpConfig, OtlpExporter, OtlpSignal, TelemetrySettings, resolve_signal,
};

#[tokio::test]
async fn no_requests_when_export_is_disabled() {
    for (offline_setting, switch, value) in [
        (true, "KIANA_OFFLINE", "0"),
        (false, "KIANA_OFFLINE", "oN"),
        (false, "KIANA_TELEMETRY", "false"),
        (false, "OTEL_SDK_DISABLED", "1"),
    ] {
        let settings = TelemetrySettings {
            offline: offline_setting,
            ..TelemetrySettings::default()
        };
        let exporter = OtlpExporter::from_settings_with_env(&settings, |key| match key {
            "OTEL_EXPORTER_OTLP_ENDPOINT" => Some("http://127.0.0.1:1".into()),
            key if key == switch => Some(value.into()),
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
fn boolean_environment_switches_apply_to_all_signals() {
    let settings = TelemetrySettings::default();
    for (key, expected_when_true, expected_when_false, expected_when_invalid) in [
        ("KIANA_TELEMETRY", true, false, false),
        ("KIANA_OFFLINE", false, true, true),
        ("OTEL_SDK_DISABLED", false, true, true),
    ] {
        for (value, enabled) in [
            ("1", expected_when_true),
            (" TrUe ", expected_when_true),
            ("YES", expected_when_true),
            ("on", expected_when_true),
            ("0", expected_when_false),
            ("false", expected_when_false),
            ("NO", expected_when_false),
            ("OfF", expected_when_false),
            ("", expected_when_false),
            ("maybe", expected_when_invalid),
        ] {
            for signal in OtlpSignal::ALL {
                let resolved = resolve_signal(&settings, signal, |name| {
                    (name == key).then(|| value.into())
                });
                assert_eq!(resolved.enabled, enabled, "{signal:?}: {key}={value:?}");
                assert_eq!(resolved.error, None);
            }
        }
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
