use crate::common;

use common::settings_from_json;
use kiana_config::settings::{SettingsManager, schema::Settings};
use kiana_session::agent_session::telemetry_settings::{from_settings, log_bridge_enabled};
use kiana_telemetry::otel::{OtlpConfig, OtlpExporter, OtlpProtocol, OtlpSignal, resolve_signal};
use serde_json::json;

#[test]
fn legacy_settings_unchanged() {
    let manager = SettingsManager::in_memory(Settings::default());
    let merged = manager.get_settings();
    assert!(merged.telemetry.is_none());
    assert!(!log_bridge_enabled(&merged));

    let settings = from_settings(&merged);
    let defaults = OtlpConfig::default();
    assert_eq!(settings.service_name, "kiana");
    assert_eq!(settings.service_name, defaults.service_name);
    for signal in OtlpSignal::ALL {
        let resolved = resolve_signal(&settings, signal, |_| None);
        assert!(resolved.enabled);
        assert_eq!(resolved.endpoint, defaults.signal_url(signal.as_str()));
        assert_eq!(resolved.protocol, defaults.protocol);
        assert_eq!(resolved.timeout_ms, defaults.timeout_ms);
        assert_eq!(resolved.headers, defaults.headers);
    }
    let value = serde_json::to_value(settings).expect("serialize mapped settings");
    insta::assert_snapshot!(kiana_json::js_object::stringify_pretty(&value, 2));
}

#[test]
fn settings_values_apply() {
    let manager = SettingsManager::in_memory(settings_from_json(json!({
        "telemetry": {
            "enabled": true,
            "offline": true,
            "serviceName": "session-tests",
            "environment": "staging",
            "includeHostname": true,
            "contentCapture": true,
            "contentCaptureMaxChars": 123,
            "maxQueuedPerSignal": 300,
            "exportIntervalMs": 1200,
            "traces": {
                "endpoint": "http://localhost:5551/tracing",
                "protocol": "http/json",
                "headers": {"x-signal": "traces"},
                "timeoutMs": 351,
                "maxQueuedPerSignal": 100
            },
            "metrics": {
                "endpoint": "http://localhost:5552",
                "protocol": "http/protobuf",
                "headers": {"x-signal": "metrics"},
                "timeoutMs": 352
            },
            "logs": {
                "endpoint": "http://localhost:5553",
                "protocol": "grpc",
                "headers": {"x-signal": "logs"},
                "timeoutMs": 353,
                "maxQueuedPerSignal": 200,
                "bridge": true
            }
        }
    })));
    let merged = manager.get_settings();
    let settings = from_settings(&merged);

    assert!(settings.enabled);
    assert!(settings.offline);
    assert_eq!(settings.service_name, "session-tests");
    assert_eq!(settings.environment.as_deref(), Some("staging"));
    assert!(settings.include_hostname);
    assert!(settings.content_capture);
    assert_eq!(settings.content_capture_max_chars, 123);
    assert_eq!(settings.max_queued_per_signal, 300);
    assert_eq!(settings.export_interval_ms, 1200);
    assert!(log_bridge_enabled(&merged));

    for (signal, endpoint, protocol, timeout, limit) in [
        (
            OtlpSignal::Traces,
            "http://localhost:5551/tracing/v1/traces",
            OtlpProtocol::HttpJson,
            351,
            100,
        ),
        (
            OtlpSignal::Metrics,
            "http://localhost:5552/v1/metrics",
            OtlpProtocol::HttpProtobuf,
            352,
            300,
        ),
        (
            OtlpSignal::Logs,
            "http://localhost:5553/opentelemetry.proto.collector.logs.v1.LogsService/Export",
            OtlpProtocol::Grpc,
            353,
            200,
        ),
    ] {
        let resolved = resolve_signal(&settings, signal, |_| None);
        assert!(!resolved.enabled, "offline must disable {signal:?}");
        assert_eq!(resolved.error, None);
        assert_eq!(resolved.endpoint, endpoint);
        assert_eq!(resolved.protocol, protocol);
        assert_eq!(resolved.timeout_ms, timeout);
        assert_eq!(resolved.max_queued_per_signal, limit);
        assert_eq!(
            resolved.headers.get("x-signal").map(String::as_str),
            Some(signal.as_str())
        );
    }

    let disabled = settings_from_json(json!({"telemetry": {"enabled": false}}));
    assert!(!from_settings(&disabled).enabled);
}

#[test]
fn kiana_telemetry_env_override() {
    let manager = SettingsManager::in_memory(settings_from_json(json!({
        "telemetry": {"enabled": true}
    })));
    let settings = from_settings(&manager.get_settings());
    let exporter = OtlpExporter::from_settings_with_env(&settings, |key| match key {
        "KIANA_TELEMETRY" => Some("0".into()),
        "OTEL_EXPORTER_OTLP_ENDPOINT" => Some("http://localhost:5555".into()),
        _ => None,
    })
    .expect("disabled exporter");

    assert!(settings.enabled);
    for signal in OtlpSignal::ALL {
        let resolved = exporter.signal_config(signal);
        assert!(!resolved.enabled);
        assert_eq!(resolved.error, None);
        assert_eq!(
            resolved.endpoint,
            format!("http://localhost:5555/v1/{}", signal.as_str())
        );
    }
}
