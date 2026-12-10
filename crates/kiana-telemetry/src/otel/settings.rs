//! Independent OTLP settings and standard environment variable resolution.

use indexmap::IndexMap;
use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::ContentCapture;
use crate::capture::{CAPTURE_MESSAGE_CONTENT_ENV, DEFAULT_CONTENT_CAPTURE_MAX_CHARS};
use crate::env::parse_env_bool;
use crate::privacy_pipelines::{REDACTED, scrub_text};

pub const DEFAULT_TIMEOUT_MS: u64 = 5_000;
pub const DEFAULT_MAX_QUEUED_PER_SIGNAL: usize = 2_048;
pub const DEFAULT_EXPORT_INTERVAL_MS: u64 = 30_000;
const DEFAULT_ENDPOINT: &str = "http://localhost:4318";

/// An OTLP signal and its configuration namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtlpSignal {
    Traces,
    Metrics,
    Logs,
}

impl OtlpSignal {
    pub const ALL: [Self; 3] = [Self::Traces, Self::Metrics, Self::Logs];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Traces => "traces",
            Self::Metrics => "metrics",
            Self::Logs => "logs",
        }
    }

    pub(super) const fn env_name(self) -> &'static str {
        match self {
            Self::Traces => "TRACES",
            Self::Metrics => "METRICS",
            Self::Logs => "LOGS",
        }
    }

    const fn grpc_path(self) -> &'static str {
        match self {
            Self::Traces => "/opentelemetry.proto.collector.trace.v1.TraceService/Export",
            Self::Metrics => "/opentelemetry.proto.collector.metrics.v1.MetricsService/Export",
            Self::Logs => "/opentelemetry.proto.collector.logs.v1.LogsService/Export",
        }
    }
}

/// OTLP transport protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OtlpProtocol {
    #[serde(rename = "grpc")]
    Grpc,
    #[serde(rename = "http/json")]
    HttpJson,
    #[serde(rename = "http/protobuf")]
    HttpProtobuf,
}

impl OtlpProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Grpc => "grpc",
            Self::HttpJson => "http/json",
            Self::HttpProtobuf => "http/protobuf",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "grpc" => Some(Self::Grpc),
            "http/json" | "http_json" | "json" => Some(Self::HttpJson),
            "http/protobuf" | "http_protobuf" | "protobuf" => Some(Self::HttpProtobuf),
            _ => None,
        }
    }

    pub fn from_str_or_default(value: &str) -> Self {
        Self::parse(value).unwrap_or(Self::HttpProtobuf)
    }
}

impl std::fmt::Display for OtlpProtocol {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Optional settings for a signal. Protocol text is validated independently per signal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OtlpSignalConfig {
    pub endpoint: Option<String>,
    pub protocol: Option<String>,
    pub headers: Option<IndexMap<String, String>>,
    pub timeout_ms: Option<u64>,
    pub max_queued_per_signal: Option<usize>,
}

/// Export and capture settings owned by the telemetry crate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TelemetrySettings {
    pub enabled: bool,
    pub offline: bool,
    pub traces: OtlpSignalConfig,
    pub metrics: OtlpSignalConfig,
    pub logs: OtlpSignalConfig,
    pub service_name: String,
    pub environment: Option<String>,
    pub include_hostname: bool,
    pub content_capture: bool,
    pub content_capture_max_chars: usize,
    pub max_queued_per_signal: usize,
    pub export_interval_ms: u64,
}

impl Default for TelemetrySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            offline: false,
            traces: OtlpSignalConfig::default(),
            metrics: OtlpSignalConfig::default(),
            logs: OtlpSignalConfig::default(),
            service_name: "kiana".into(),
            environment: None,
            include_hostname: false,
            content_capture: false,
            content_capture_max_chars: DEFAULT_CONTENT_CAPTURE_MAX_CHARS,
            max_queued_per_signal: DEFAULT_MAX_QUEUED_PER_SIGNAL,
            export_interval_ms: DEFAULT_EXPORT_INTERVAL_MS,
        }
    }
}

impl TelemetrySettings {
    pub fn content_capture(&self) -> ContentCapture {
        self.capture_with_env(|key| std::env::var(key).ok())
    }

    pub(super) fn capture_with_env(&self, env: impl Fn(&str) -> Option<String>) -> ContentCapture {
        ContentCapture::from_settings(
            self.content_capture,
            self.content_capture_max_chars,
            env(CAPTURE_MESSAGE_CONTENT_ENV).as_deref(),
        )
    }
}

/// Effective transport configuration for one signal.
#[derive(Clone, PartialEq, Eq)]
pub struct ResolvedSignalConfig {
    pub enabled: bool,
    pub endpoint: String,
    pub protocol: OtlpProtocol,
    pub headers: IndexMap<String, String>,
    pub timeout_ms: u64,
    pub max_queued_per_signal: usize,
    pub error: Option<String>,
}

impl std::fmt::Debug for ResolvedSignalConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ResolvedSignalConfig")
            .field("enabled", &self.enabled)
            .field("protocol", &self.protocol)
            .field("timeout_ms", &self.timeout_ms)
            .field("max_queued_per_signal", &self.max_queued_per_signal)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

pub(super) fn parse_headers(raw: &str) -> IndexMap<String, String> {
    raw.split(',')
        .filter_map(|entry| {
            let (key, value) = entry.split_once('=')?;
            let (key, value) = (key.trim(), value.trim());
            (!key.is_empty() && !value.is_empty()).then(|| (key.to_owned(), value.to_owned()))
        })
        .collect()
}

fn signal_endpoint(
    endpoint: &str,
    signal: OtlpSignal,
    protocol: OtlpProtocol,
    specific: bool,
) -> Option<String> {
    let mut url = Url::parse(endpoint).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return None;
    }
    if specific {
        return Some(endpoint.to_owned());
    }

    let http_path = format!("/v1/{}", signal.as_str());
    let suffix = match protocol {
        OtlpProtocol::Grpc => signal.grpc_path(),
        OtlpProtocol::HttpJson | OtlpProtocol::HttpProtobuf => &http_path,
    };
    let base = url.path().trim_end_matches('/');
    let path = if base.ends_with(suffix) {
        base.to_owned()
    } else {
        format!("{base}{suffix}")
    };
    url.set_path(&path);
    Some(url.into())
}

/// Reports whether settings and process overrides allow OTLP exports.
pub fn export_enabled(settings: &TelemetrySettings, env: &impl Fn(&str) -> Option<String>) -> bool {
    recording_enabled(settings, env)
        && !settings.offline
        && !env("KIANA_OFFLINE").is_some_and(|value| parse_env_bool(&value) == Some(true))
}

/// Reports whether the session may record telemetry, including local logs in offline mode.
pub fn recording_enabled(
    settings: &TelemetrySettings,
    env: &impl Fn(&str) -> Option<String>,
) -> bool {
    settings.enabled
        && !env("OTEL_SDK_DISABLED").is_some_and(|value| parse_env_bool(&value) == Some(true))
        // Treat every explicit value outside the true set as an opt-out.
        && env("KIANA_TELEMETRY").is_none_or(|value| parse_env_bool(&value) == Some(true))
}

/// Resolves a signal field by field. The environment lookup can be supplied by the caller.
pub fn resolve_signal(
    settings: &TelemetrySettings,
    signal: OtlpSignal,
    env: impl Fn(&str) -> Option<String>,
) -> ResolvedSignalConfig {
    resolve_signal_with_headers_source(settings, signal, &env).0
}

pub(super) fn resolve_signal_with_headers_source(
    settings: &TelemetrySettings,
    signal: OtlpSignal,
    env: &impl Fn(&str) -> Option<String>,
) -> (ResolvedSignalConfig, String) {
    let config = match signal {
        OtlpSignal::Traces => &settings.traces,
        OtlpSignal::Metrics => &settings.metrics,
        OtlpSignal::Logs => &settings.logs,
    };
    let specific_key = |field| format!("OTEL_EXPORTER_OTLP_{}_{field}", signal.env_name());
    let field = |name| {
        let specific = specific_key(name);
        env(&specific).map(|value| (value, specific)).or_else(|| {
            let generic = format!("OTEL_EXPORTER_OTLP_{name}");
            env(&generic).map(|value| (value, generic))
        })
    };
    let setting = |field| format!("telemetry.{}.{field}", signal.as_str());

    let (endpoint, endpoint_source) = field("ENDPOINT").unwrap_or_else(|| {
        (
            config
                .endpoint
                .as_deref()
                .unwrap_or(DEFAULT_ENDPOINT)
                .to_owned(),
            setting("endpoint"),
        )
    });
    let (protocol_value, protocol_source) = field("PROTOCOL").unwrap_or_else(|| {
        (
            config
                .protocol
                .as_deref()
                .unwrap_or("http/protobuf")
                .to_owned(),
            setting("protocol"),
        )
    });
    let protocol = OtlpProtocol::parse(&protocol_value);
    let (timeout_value, timeout_source) = field("TIMEOUT").unwrap_or_else(|| {
        (
            config.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS).to_string(),
            setting("timeoutMs"),
        )
    });
    let timeout_ms = timeout_value.trim().parse().ok().filter(|&value| {
        value > 0
            && std::time::Instant::now()
                .checked_add(std::time::Duration::from_millis(value))
                .is_some()
    });
    let (headers, headers_source) = field("HEADERS").map_or_else(
        || {
            (
                config.headers.clone().unwrap_or_default(),
                setting("headers"),
            )
        },
        |(raw, source)| (parse_headers(&raw), source),
    );
    let resolved_endpoint = signal_endpoint(
        &endpoint,
        signal,
        protocol.unwrap_or(OtlpProtocol::HttpProtobuf),
        endpoint_source == specific_key("ENDPOINT"),
    );
    let invalid_field = if resolved_endpoint.is_none() {
        Some((
            "endpoint",
            &endpoint,
            &endpoint_source,
            "Expected an http:// or https:// URL (for example, http://localhost:4318).",
        ))
    } else if protocol.is_none() {
        Some((
            "protocol",
            &protocol_value,
            &protocol_source,
            "Valid values: http/protobuf, http/json, grpc (aliases: http_protobuf, protobuf, http_json, json).",
        ))
    } else if timeout_ms.is_none() {
        Some((
            "timeout",
            &timeout_value,
            &timeout_source,
            "Expected a positive integer in milliseconds within the supported range (for example, 5000).",
        ))
    } else {
        None
    };
    let error = invalid_field.map(|(field, value, source, hint)| {
        let value = diagnostic_value(value);
        format!(
            "{}: invalid OTLP {field} {value:?} (from {source}). {hint}",
            signal.as_str()
        )
    });
    let enabled = error.is_none()
        && export_enabled(settings, env)
        && !env(&format!("OTEL_{}_EXPORTER", signal.env_name()))
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("none"));

    (
        ResolvedSignalConfig {
            enabled,
            endpoint: resolved_endpoint.unwrap_or(endpoint),
            protocol: protocol.unwrap_or(OtlpProtocol::HttpProtobuf),
            headers,
            timeout_ms: timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS),
            max_queued_per_signal: config
                .max_queued_per_signal
                .unwrap_or(settings.max_queued_per_signal)
                .clamp(64, 65_536),
            error,
        },
        headers_source,
    )
}

pub(super) fn diagnostic_value(value: &str) -> String {
    // Drop URL query/fragment contents and userinfo even for a malformed URL.
    let value = value.split(['?', '#']).next().unwrap_or_default();
    let mut value = match value.rsplit_once('@') {
        Some((prefix, target)) => {
            let scheme = prefix.split_once("://").map_or("", |(scheme, _)| scheme);
            if scheme.starts_with(|ch: char| ch.is_ascii_alphabetic())
                && scheme
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"+.-".contains(&byte))
            {
                format!("{scheme}://{REDACTED}@{target}")
            } else {
                format!("{REDACTED}@{target}")
            }
        }
        None => value.to_owned(),
    };
    scrub_text(&mut value, true);
    if let Some((end, _)) = value.char_indices().nth(120) {
        value.truncate(end);
        value.push('…');
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_recording_honors_telemetry_opt_outs() {
        let mut settings = TelemetrySettings {
            offline: true,
            ..Default::default()
        };
        assert!(recording_enabled(&settings, &|_| None));
        assert!(!export_enabled(&settings, &|_| None));
        settings.offline = false;
        let offline = |name: &str| (name == "KIANA_OFFLINE").then(|| "1".to_owned());
        assert!(recording_enabled(&settings, &offline));
        assert!(!export_enabled(&settings, &offline));

        for (name, value) in [("OTEL_SDK_DISABLED", "1"), ("KIANA_TELEMETRY", "0")] {
            assert!(!recording_enabled(&settings, &|key| {
                (key == name).then(|| value.to_owned())
            }));
        }
        settings.enabled = false;
        assert!(!recording_enabled(&settings, &|_| None));
    }

    #[test]
    fn protocol_error_reports_the_invalid_value_source_and_supported_protocols() {
        let settings = TelemetrySettings {
            traces: OtlpSignalConfig {
                protocol: Some("http".into()),
                ..OtlpSignalConfig::default()
            },
            ..TelemetrySettings::default()
        };
        let signal = OtlpSignal::Traces;
        let from_settings = resolve_signal(&settings, signal, |_| None);
        assert!(!from_settings.enabled);
        let from_settings = from_settings.error.unwrap();
        assert!(from_settings.contains("invalid OTLP protocol \"http\""));
        assert!(from_settings.contains("from telemetry.traces.protocol"));

        let env = |key: &str| (key == "OTEL_EXPORTER_OTLP_PROTOCOL").then(|| "http".into());
        let generic = resolve_signal(&settings, signal, env).error.unwrap();
        assert!(generic.contains("invalid OTLP protocol \"http\""));
        assert!(generic.contains("from OTEL_EXPORTER_OTLP_PROTOCOL"));
        assert!(generic.contains("Valid values: http/protobuf, http/json, grpc"));
        assert!(generic.contains("http_protobuf, protobuf, http_json, json"));

        let signal_override = |key: &str| match key {
            "OTEL_EXPORTER_OTLP_TRACES_PROTOCOL" => Some("other".into()),
            "OTEL_EXPORTER_OTLP_PROTOCOL" => Some(" GrPC ".into()),
            _ => None,
        };
        let specific = resolve_signal(&settings, signal, signal_override)
            .error
            .unwrap();
        assert!(specific.contains("invalid OTLP protocol \"other\""));
        assert!(specific.contains("from OTEL_EXPORTER_OTLP_TRACES_PROTOCOL"));
        let metrics = resolve_signal(&settings, OtlpSignal::Metrics, signal_override);
        assert!(metrics.enabled);
        assert_eq!(metrics.protocol, OtlpProtocol::Grpc);
    }

    #[test]
    fn invalid_configuration_diagnostics_redact_credentials_and_show_expected_formats() {
        let settings = TelemetrySettings::default();
        let traces = resolve_signal(&settings, OtlpSignal::Traces, |key| {
            (key == "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT")
                .then(|| "ftp://collector-user:collector-pass@collector?opaque=hidden-query".into())
        });
        let endpoint_error = traces.error.unwrap();
        assert!(endpoint_error.contains("from OTEL_EXPORTER_OTLP_TRACES_ENDPOINT"));
        assert!(endpoint_error.contains("Expected an http:// or https:// URL"));
        assert!(endpoint_error.contains("ftp://[REDACTED]@collector"));
        for secret in ["collector-user", "collector-pass", "hidden-query"] {
            assert!(!endpoint_error.contains(secret));
        }

        let protocol_error = resolve_signal(&settings, OtlpSignal::Logs, |key| {
            (key == "OTEL_EXPORTER_OTLP_PROTOCOL")
                .then(|| "Authorization=Bearer sensitive-credential\ninvalid".into())
        })
        .error
        .unwrap();
        assert!(protocol_error.contains(REDACTED));
        assert!(!protocol_error.contains("sensitive-credential"));
        assert!(!protocol_error.contains('\n'));

        let timeout_error = resolve_signal(&settings, OtlpSignal::Metrics, |key| {
            (key == "OTEL_EXPORTER_OTLP_TIMEOUT").then(|| "0".into())
        })
        .error
        .unwrap();
        assert!(
            timeout_error.contains("invalid OTLP timeout \"0\" (from OTEL_EXPORTER_OTLP_TIMEOUT)")
        );
        assert!(timeout_error.contains("Expected a positive integer in milliseconds"));
    }
}
