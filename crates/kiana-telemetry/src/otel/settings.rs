//! Independent OTLP settings and standard environment variable resolution.

use indexmap::IndexMap;
use reqwest::Url;
use serde::{Deserialize, Serialize};

use crate::ContentCapture;
use crate::capture::{CAPTURE_MESSAGE_CONTENT_ENV, DEFAULT_CONTENT_CAPTURE_MAX_CHARS};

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

pub(super) fn offline(settings: &TelemetrySettings, env: &impl Fn(&str) -> Option<String>) -> bool {
    settings.offline || env("KIANA_OFFLINE").is_some_and(|value| !value.is_empty())
}

/// Resolves a signal field by field. The environment lookup can be supplied by the caller.
pub fn resolve_signal(
    settings: &TelemetrySettings,
    signal: OtlpSignal,
    env: impl Fn(&str) -> Option<String>,
) -> ResolvedSignalConfig {
    let config = match signal {
        OtlpSignal::Traces => &settings.traces,
        OtlpSignal::Metrics => &settings.metrics,
        OtlpSignal::Logs => &settings.logs,
    };
    let specific = |field| env(&format!("OTEL_EXPORTER_OTLP_{}_{field}", signal.env_name()));
    let generic = |field| env(&format!("OTEL_EXPORTER_OTLP_{field}"));
    let field = |name| specific(name).or_else(|| generic(name));

    let specific_endpoint = specific("ENDPOINT");
    let endpoint = specific_endpoint
        .clone()
        .or_else(|| generic("ENDPOINT"))
        .or_else(|| config.endpoint.clone())
        .unwrap_or_else(|| DEFAULT_ENDPOINT.to_owned());
    let protocol = field("PROTOCOL")
        .or_else(|| config.protocol.clone())
        .as_deref()
        .map_or(Some(OtlpProtocol::HttpProtobuf), OtlpProtocol::parse);
    let timeout_ms = field("TIMEOUT")
        .map_or(config.timeout_ms.or(Some(DEFAULT_TIMEOUT_MS)), |value| {
            value.trim().parse().ok()
        })
        .filter(|&value| {
            value > 0
                && std::time::Instant::now()
                    .checked_add(std::time::Duration::from_millis(value))
                    .is_some()
        });
    let headers = field("HEADERS")
        .map(|raw| parse_headers(&raw))
        .or_else(|| config.headers.clone())
        .unwrap_or_default();
    let resolved_endpoint = signal_endpoint(
        &endpoint,
        signal,
        protocol.unwrap_or(OtlpProtocol::HttpProtobuf),
        specific_endpoint.is_some(),
    );
    let invalid_field = if resolved_endpoint.is_none() {
        Some("endpoint")
    } else if protocol.is_none() {
        Some("protocol")
    } else if timeout_ms.is_none() {
        Some("timeout")
    } else {
        None
    };
    let error = invalid_field.map(|field| format!("{}: invalid OTLP {field}", signal.as_str()));
    let enabled = error.is_none()
        && settings.enabled
        && !offline(settings, &env)
        && !env("OTEL_SDK_DISABLED").is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
        && !env("KIANA_TELEMETRY").is_some_and(|value| value.trim() == "0")
        && !env(&format!("OTEL_{}_EXPORTER", signal.env_name()))
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("none"));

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
    }
}
