//! Translate merged application settings into OTLP settings.

use kiana_config::settings::schema::Settings;
use kiana_telemetry::otel::{OtlpSignalConfig, TelemetrySettings};
use serde_json::Value;

/// Map the merged settings and the in-process offline override. The exporter resolves environment
/// overrides separately.
pub fn from_settings(settings: &Settings) -> TelemetrySettings {
    let mut resolved = TelemetrySettings {
        offline: kiana_core::config::offline_override_enabled(),
        ..TelemetrySettings::default()
    };
    let Some(input) = &settings.telemetry else {
        return resolved;
    };

    // These three keys are preserved by the config schema in the merged raw fields.
    resolved.offline |= input
        .extra
        .get("offline")
        .and_then(Value::as_bool)
        .unwrap_or_default();
    if let Some(name) = input.extra.get("serviceName").and_then(Value::as_str) {
        resolved.service_name = name.to_owned();
    }
    if let Some(limit) = input
        .extra
        .get("maxQueuedPerSignal")
        .and_then(Value::as_u64)
        && let Ok(limit) = usize::try_from(limit)
    {
        resolved.max_queued_per_signal = limit;
    }

    resolved.enabled = input.enabled.unwrap_or(resolved.enabled);
    resolved.environment = input.environment.clone();
    resolved.include_hostname = input.include_hostname.unwrap_or(resolved.include_hostname);
    resolved.content_capture = input.content_capture.unwrap_or(resolved.content_capture);
    resolved.content_capture_max_chars = input
        .content_capture_max_chars
        .unwrap_or(resolved.content_capture_max_chars);
    resolved.export_interval_ms = input
        .export_interval_ms
        .unwrap_or(resolved.export_interval_ms);

    if let Some(traces) = &input.traces {
        resolved.traces = OtlpSignalConfig {
            endpoint: traces.endpoint.clone(),
            protocol: traces.protocol.clone(),
            headers: traces.headers.clone(),
            timeout_ms: traces.timeout_ms,
            max_queued_per_signal: traces.max_queued_per_signal,
        };
    }
    if let Some(metrics) = &input.metrics {
        resolved.metrics = OtlpSignalConfig {
            endpoint: metrics.endpoint.clone(),
            protocol: metrics.protocol.clone(),
            headers: metrics.headers.clone(),
            timeout_ms: metrics.timeout_ms,
            max_queued_per_signal: metrics.max_queued_per_signal,
        };
    }
    if let Some(logs) = &input.logs {
        resolved.logs = OtlpSignalConfig {
            endpoint: logs.endpoint.clone(),
            protocol: logs.protocol.clone(),
            headers: logs.headers.clone(),
            timeout_ms: logs.timeout_ms,
            max_queued_per_signal: logs.max_queued_per_signal,
        };
    }
    resolved
}

/// Whether the merged configuration opts in to forwarding rolling logger records.
pub fn log_bridge_enabled(settings: &Settings) -> bool {
    settings
        .telemetry
        .as_ref()
        .and_then(|telemetry| telemetry.logs.as_ref())
        .and_then(|logs| logs.bridge)
        .unwrap_or_default()
}
