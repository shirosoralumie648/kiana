//! Bounded OTLP export over HTTP/JSON, HTTP/protobuf, and gRPC.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::ContentCapture;
use crate::index::StoredSpan;
use crate::memory::RecordedTelemetryMeasurement;
use crate::metrics::{DropReason, dropped_measurement};

pub use super::convert::log_record;
use super::convert::{
    logs_request, metrics_request_with_resource, resource, trace_request_with_resource,
};
use super::proto::{encode_logs_request, encode_metrics_request, encode_trace_request, grpc_frame};
pub use super::settings::OtlpProtocol;
use super::settings::{
    OtlpSignal, OtlpSignalConfig, ResolvedSignalConfig, TelemetrySettings, parse_headers,
    resolve_signal,
};
use super::types::{
    ExportLogsServiceRequest, ExportMetricsServiceRequest, ExportTraceServiceRequest, LogRecord,
    Resource,
};

/// 导出器配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OtlpConfig {
    /// collector 地址（HTTP 是 base URL；gRPC 是 host:port）。
    pub endpoint: String,
    /// 传输协议。
    pub protocol: OtlpProtocol,
    /// 请求超时（毫秒）。
    pub timeout_ms: u64,
    /// 额外请求头（鉴权等）。
    #[serde(default)]
    pub headers: IndexMap<String, String>,
    /// `service.name` 资源属性。
    pub service_name: String,
}

impl Default for OtlpConfig {
    fn default() -> Self {
        OtlpConfig {
            endpoint: "http://localhost:4318".to_string(),
            protocol: OtlpProtocol::HttpProtobuf,
            timeout_ms: 5_000,
            headers: IndexMap::new(),
            service_name: "kiana".to_string(),
        }
    }
}

impl OtlpConfig {
    /// 用 endpoint 构造默认配置。
    pub fn new(endpoint: impl Into<String>) -> Self {
        OtlpConfig {
            endpoint: endpoint.into(),
            ..Self::default()
        }
    }

    /// 设置协议。
    pub fn with_protocol(mut self, protocol: OtlpProtocol) -> Self {
        self.protocol = protocol;
        self
    }

    /// 设置超时。
    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    /// 设置 service.name。
    pub fn with_service_name(mut self, service_name: impl Into<String>) -> Self {
        self.service_name = service_name.into();
        self
    }

    /// 追加一个请求头。
    pub fn with_header(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.insert(key.into(), value.into());
        self
    }

    /// 从标准 OTel 环境变量构造；没有 endpoint 时返回 `None`。
    ///
    /// `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` 优先于通用 endpoint。需要分别为 logs/metrics
    /// 配置不同地址时，请直接构造配置（本类型只保留一个 endpoint）。
    pub fn from_env() -> Option<Self> {
        legacy_env_config(&|key| std::env::var(key).ok())
    }

    /// 某个 signal 的 HTTP URL（补 `/v1/{signal}`，已带则不重复）。
    pub fn signal_url(&self, signal: &str) -> String {
        let base = self.endpoint.trim_end_matches('/');
        if base.ends_with(&format!("/v1/{signal}")) {
            return base.to_string();
        }
        format!("{base}/v1/{signal}")
    }

    /// 某个 signal 的 gRPC URL。
    pub fn grpc_url(&self, signal: &str) -> String {
        let base = self.endpoint.trim_end_matches('/');
        if base.contains("opentelemetry.proto.collector") {
            return base.to_string();
        }
        let service = match signal {
            "traces" => "trace.v1.TraceService",
            "logs" => "logs.v1.LogsService",
            "metrics" => "metrics.v1.MetricsService",
            _ => "trace.v1.TraceService",
        };
        format!("{base}/opentelemetry.proto.collector.{service}/Export")
    }
}

/// 导出错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtlpError {
    /// 错误文本。
    pub message: String,
    /// HTTP 状态（传输层失败时为 `None`）。
    pub status: Option<u16>,
}

impl OtlpError {
    /// 传输层错误。
    pub fn transport(message: impl Into<String>) -> Self {
        OtlpError {
            message: message.into(),
            status: None,
        }
    }

    /// HTTP 状态错误。
    pub fn http(status: u16, message: impl Into<String>) -> Self {
        OtlpError {
            message: message.into(),
            status: Some(status),
        }
    }
}

impl std::fmt::Display for OtlpError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.status {
            Some(status) => write!(
                formatter,
                "OTLP export failed (HTTP {status}): {}",
                self.message
            ),
            None => write!(formatter, "OTLP export failed: {}", self.message),
        }
    }
}

impl std::error::Error for OtlpError {}

/// 一次 flush / 导出的结果汇总。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportOutcome {
    /// 尝试发送的请求数。
    pub attempted_requests: usize,
    /// 成功导出的 span 数。
    pub exported_spans: usize,
    /// 成功导出的日志数。
    pub exported_logs: usize,
    /// 成功导出的指标测量数。
    pub exported_metrics: usize,
    /// 失败描述；空表示全部成功。
    pub failures: Vec<String>,
}

impl ExportOutcome {
    /// 是否没有失败。
    pub fn is_success(&self) -> bool {
        self.failures.is_empty()
    }

    /// 合并另一次导出的计数与失败。
    pub fn merge(&mut self, other: ExportOutcome) {
        self.attempted_requests += other.attempted_requests;
        self.exported_spans += other.exported_spans;
        self.exported_logs += other.exported_logs;
        self.exported_metrics += other.exported_metrics;
        self.failures.extend(other.failures);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct Pending<T> {
    sender: mpsc::Sender<T>,
    receiver: Mutex<mpsc::Receiver<T>>,
}

impl<T> Pending<T> {
    fn new(capacity: usize) -> Self {
        let (sender, receiver) = mpsc::channel(capacity);
        Self {
            sender,
            receiver: Mutex::new(receiver),
        }
    }

    fn len(&self) -> usize {
        self.sender.max_capacity() - self.sender.capacity()
    }

    fn take(&self) -> Vec<T> {
        let mut receiver = lock(&self.receiver);
        // Read a fixed batch. Concurrent producers can continue filling the next batch.
        (0..receiver.len())
            .map_while(|_| receiver.try_recv().ok())
            .collect()
    }

    fn close(&self) {
        lock(&self.receiver).close();
    }
}

#[derive(Default)]
struct DropCounter {
    total: AtomicU64,
    pending: AtomicU64,
}

#[derive(Debug)]
struct Transport {
    config: ResolvedSignalConfig,
    resource: Resource,
}

struct Shared {
    transports: [Transport; 3],
    client: reqwest::Client,
    h2c: Option<reqwest::Client>,
    spans: Pending<StoredSpan>,
    metrics: Pending<RecordedTelemetryMeasurement>,
    logs: Pending<LogRecord>,
    drops: [[DropCounter; 2]; 3],
    last_export_error: Mutex<Option<String>>,
    flush_lock: tokio::sync::Mutex<()>,
    closed: AtomicBool,
    capture: ContentCapture,
    export_interval: Duration,
}

/// A cloneable exporter with independent signal settings and shared bounded queues.
#[derive(Clone)]
pub struct OtlpExporter {
    config: OtlpConfig,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for OtlpExporter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OtlpExporter")
            .field("transports", &self.shared.transports)
            .finish_non_exhaustive()
    }
}

fn legacy_env_config(env: &impl Fn(&str) -> Option<String>) -> Option<OtlpConfig> {
    let signal = OtlpSignal::ALL.into_iter().find(|signal| {
        env(&format!(
            "OTEL_EXPORTER_OTLP_{}_ENDPOINT",
            signal.env_name()
        ))
        .is_some()
    });
    let specific = |field| {
        signal.and_then(|signal| env(&format!("OTEL_EXPORTER_OTLP_{}_{field}", signal.env_name())))
    };
    let endpoint = specific("ENDPOINT").or_else(|| env("OTEL_EXPORTER_OTLP_ENDPOINT"))?;
    let field = |name| specific(name).or_else(|| env(&format!("OTEL_EXPORTER_OTLP_{name}")));
    let default = OtlpConfig::default();
    Some(OtlpConfig {
        endpoint,
        protocol: field("PROTOCOL")
            .as_deref()
            .map(OtlpProtocol::from_str_or_default)
            .unwrap_or(default.protocol),
        timeout_ms: field("TIMEOUT")
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(default.timeout_ms),
        headers: field("HEADERS")
            .map(|raw| parse_headers(&raw))
            .unwrap_or_default(),
        service_name: env("OTEL_SERVICE_NAME")
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(default.service_name),
    })
}

impl OtlpExporter {
    /// Construct an exporter using one explicit configuration for all signals.
    pub fn new(config: OtlpConfig) -> Result<Self, OtlpError> {
        let signal = OtlpSignalConfig {
            endpoint: Some(config.endpoint.clone()),
            protocol: Some(config.protocol.as_str().to_owned()),
            headers: Some(config.headers.clone()),
            timeout_ms: Some(config.timeout_ms.max(1)),
            ..OtlpSignalConfig::default()
        };
        let settings = TelemetrySettings {
            traces: signal.clone(),
            metrics: signal.clone(),
            logs: signal,
            service_name: config.service_name.clone(),
            ..TelemetrySettings::default()
        };
        Self::build(config, &settings, |key| {
            if key.starts_with("OTEL_EXPORTER_OTLP_") || key == "OTEL_SERVICE_NAME" {
                return None;
            }
            std::env::var(key).ok()
        })
    }

    /// Construct an exporter when an OTLP endpoint was explicitly set in the environment.
    pub fn from_env() -> Result<Option<Self>, OtlpError> {
        let env = |key: &str| std::env::var(key).ok();
        legacy_env_config(&env)
            .map(|config| Self::build(config, &TelemetrySettings::default(), env))
            .transpose()
    }

    /// Construct an exporter using settings and the process environment.
    pub fn from_settings(settings: &TelemetrySettings) -> Result<Self, OtlpError> {
        Self::from_settings_with_env(settings, |key| std::env::var(key).ok())
    }

    /// Construct an exporter with a caller-provided environment lookup.
    pub fn from_settings_with_env(
        settings: &TelemetrySettings,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, OtlpError> {
        let config = OtlpConfig {
            service_name: settings.service_name.clone(),
            ..OtlpConfig::default()
        };
        Self::build(config, settings, env)
    }

    fn build(
        config: OtlpConfig,
        settings: &TelemetrySettings,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, OtlpError> {
        let service_name = env("OTEL_SERVICE_NAME")
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| settings.service_name.clone());
        let transports = OtlpSignal::ALL.map(|signal| Transport {
            config: resolve_signal(settings, signal, &env),
            resource: resource(
                &service_name,
                env!("CARGO_PKG_VERSION"),
                settings.environment.as_deref(),
                signal,
                settings.include_hostname,
            ),
        });
        let build_client = |h2c| {
            let mut builder = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never());
            if h2c {
                builder = builder.http2_prior_knowledge();
            }
            builder
                .build()
                .map_err(|error| OtlpError::transport(format!("build HTTP client: {error}")))
        };
        let h2c = transports
            .iter()
            .any(|transport| {
                transport.config.enabled
                    && transport.config.protocol == OtlpProtocol::Grpc
                    && is_cleartext(&transport.config.endpoint)
            })
            .then(|| build_client(true))
            .transpose()?;

        Ok(Self {
            config,
            shared: Arc::new(Shared {
                spans: Pending::new(
                    transports[OtlpSignal::Traces as usize]
                        .config
                        .max_queued_per_signal,
                ),
                metrics: Pending::new(
                    transports[OtlpSignal::Metrics as usize]
                        .config
                        .max_queued_per_signal,
                ),
                logs: Pending::new(
                    transports[OtlpSignal::Logs as usize]
                        .config
                        .max_queued_per_signal,
                ),
                transports,
                client: build_client(false)?,
                h2c,
                drops: Default::default(),
                last_export_error: Mutex::new(None),
                flush_lock: tokio::sync::Mutex::new(()),
                closed: AtomicBool::new(false),
                capture: settings.capture_with_env(&env),
                export_interval: Duration::from_millis(
                    settings.export_interval_ms.clamp(1_000, 600_000),
                ),
            }),
        })
    }

    /// Legacy shared configuration supplied at construction.
    pub fn config(&self) -> &OtlpConfig {
        &self.config
    }

    pub fn signal_config(&self, signal: OtlpSignal) -> &ResolvedSignalConfig {
        &self.shared.transports[signal as usize].config
    }

    pub fn content_capture(&self) -> ContentCapture {
        self.shared.capture
    }

    pub fn export_interval(&self) -> Duration {
        self.shared.export_interval
    }

    /// Most recent failed export, including the affected signal.
    pub fn last_export_error(&self) -> Option<String> {
        lock(&self.shared.last_export_error).clone()
    }

    /// Current buffered counts in (spans, logs, metrics) order.
    pub fn buffered(&self) -> (usize, usize, usize) {
        (
            self.shared.spans.len(),
            self.shared.logs.len(),
            self.shared.metrics.len(),
        )
    }

    pub fn try_enqueue_span(&self, span: StoredSpan) -> bool {
        self.try_enqueue(OtlpSignal::Traces, &self.shared.spans, span)
    }

    pub fn try_enqueue_metric(&self, measurement: RecordedTelemetryMeasurement) -> bool {
        self.try_enqueue(OtlpSignal::Metrics, &self.shared.metrics, measurement)
    }

    pub fn try_enqueue_log(&self, log: LogRecord) -> bool {
        self.try_enqueue(OtlpSignal::Logs, &self.shared.logs, log)
    }

    fn try_enqueue<T>(&self, signal: OtlpSignal, queue: &Pending<T>, item: T) -> bool {
        if self.shared.closed.load(Ordering::Acquire) || !self.signal_config(signal).enabled {
            return false;
        }
        match queue.sender.try_send(item) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.note_dropped(signal, DropReason::QueueFull, 1);
                false
            }
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        }
    }

    pub fn enqueue_spans(&self, spans: impl IntoIterator<Item = StoredSpan>) -> usize {
        spans
            .into_iter()
            .map(|span| usize::from(self.try_enqueue_span(span)))
            .sum()
    }

    pub fn enqueue_logs(&self, logs: impl IntoIterator<Item = LogRecord>) -> usize {
        logs.into_iter()
            .map(|log| usize::from(self.try_enqueue_log(log)))
            .sum()
    }

    pub fn enqueue_metrics(
        &self,
        measurements: impl IntoIterator<Item = RecordedTelemetryMeasurement>,
    ) -> usize {
        measurements
            .into_iter()
            .map(|metric| usize::from(self.try_enqueue_metric(metric)))
            .sum()
    }

    pub fn dropped_count(&self, signal: OtlpSignal, reason: DropReason) -> u64 {
        self.shared.drops[signal as usize][reason as usize]
            .total
            .load(Ordering::Relaxed)
    }

    #[doc(hidden)]
    pub fn note_dropped(&self, signal: OtlpSignal, reason: DropReason, count: usize) {
        let counter = &self.shared.drops[signal as usize][reason as usize];
        counter.total.fetch_add(count as u64, Ordering::Relaxed);
        counter.pending.fetch_add(count as u64, Ordering::Relaxed);
    }

    fn drain_drop_measurements(&self) -> impl Iterator<Item = RecordedTelemetryMeasurement> {
        OtlpSignal::ALL.into_iter().flat_map(move |signal| {
            DropReason::ALL.into_iter().filter_map(move |reason| {
                let count = self.shared.drops[signal as usize][reason as usize]
                    .pending
                    .swap(0, Ordering::Relaxed);
                (count > 0).then(|| dropped_measurement(signal.as_str(), reason, count))
            })
        })
    }

    /// Discard queued records and count them as cancelled.
    pub fn discard_pending(&self) {
        for (signal, count) in [
            (OtlpSignal::Traces, self.shared.spans.take().len()),
            (OtlpSignal::Metrics, self.shared.metrics.take().len()),
            (OtlpSignal::Logs, self.shared.logs.take().len()),
        ] {
            self.note_dropped(signal, DropReason::Cancelled, count);
        }
    }

    pub async fn export_spans(&self, spans: &[StoredSpan]) -> Result<ExportOutcome, OtlpError> {
        self.send_spans(spans).await.into_result()
    }

    pub async fn export_logs(&self, logs: &[LogRecord]) -> Result<ExportOutcome, OtlpError> {
        self.send_logs(logs).await.into_result()
    }

    pub async fn export_metrics(
        &self,
        measurements: &[RecordedTelemetryMeasurement],
    ) -> Result<ExportOutcome, OtlpError> {
        self.send_metrics(measurements).await.into_result()
    }

    pub async fn export_spans_best_effort(&self, spans: &[StoredSpan]) -> ExportOutcome {
        self.send_spans(spans).await.outcome
    }

    async fn send_spans(&self, spans: &[StoredSpan]) -> BatchResult {
        self.export_batch(OtlpSignal::Traces, spans.len(), |transport| {
            let request = trace_request_with_resource(transport.resource.clone(), spans);
            encode(
                transport.config.protocol,
                || encode_trace_body(&request),
                || encode_trace_request(&request),
            )
        })
        .await
    }

    async fn send_logs(&self, logs: &[LogRecord]) -> BatchResult {
        self.export_batch(OtlpSignal::Logs, logs.len(), |transport| {
            let request = logs_request(transport.resource.clone(), logs);
            encode(
                transport.config.protocol,
                || encode_logs_body(&request),
                || encode_logs_request(&request),
            )
        })
        .await
    }

    async fn send_metrics(&self, measurements: &[RecordedTelemetryMeasurement]) -> BatchResult {
        self.export_batch(OtlpSignal::Metrics, measurements.len(), |transport| {
            let request = metrics_request_with_resource(transport.resource.clone(), measurements);
            encode(
                transport.config.protocol,
                || encode_metrics_body(&request),
                || encode_metrics_request(&request),
            )
        })
        .await
    }

    /// Drain a batch from each queue and send the signals concurrently.
    pub async fn flush(&self) -> ExportOutcome {
        let _flush = self.shared.flush_lock.lock().await;
        let spans = self.shared.spans.take();
        let logs = self.shared.logs.take();
        let mut metrics = self.shared.metrics.take();
        metrics.extend(self.drain_drop_measurements());

        let (traces, metrics, logs) = tokio::join!(
            self.send_spans(&spans),
            self.send_metrics(&metrics),
            self.send_logs(&logs),
        );
        let mut outcome = traces.outcome;
        outcome.merge(metrics.outcome);
        outcome.merge(logs.outcome);
        outcome
    }

    /// Stop taking new queue entries and flush pending records.
    pub async fn shutdown(&self) -> ExportOutcome {
        if self.shared.closed.swap(true, Ordering::AcqRel) {
            return ExportOutcome::default();
        }
        self.shared.spans.close();
        self.shared.metrics.close();
        self.shared.logs.close();
        self.flush().await
    }

    async fn export_batch(
        &self,
        signal: OtlpSignal,
        count: usize,
        body: impl FnOnce(&Transport) -> Vec<u8>,
    ) -> BatchResult {
        let transport = &self.shared.transports[signal as usize];
        let mut result = BatchResult::default();
        if count == 0 || !transport.config.enabled {
            return result;
        }

        let mut pending = InFlight {
            exporter: self,
            signal,
            count,
        };
        let body = body(transport);
        let mut failure = None;
        if body.is_empty() && transport.config.protocol == OtlpProtocol::HttpJson {
            failure = Some(OtlpError::transport("encode OTLP JSON"));
        } else {
            for attempt in 0..2 {
                result.outcome.attempted_requests += 1;
                match self.post(&transport.config, &body).await {
                    Ok(()) => {
                        failure = None;
                        break;
                    }
                    Err(error) => {
                        let retry = error.retryable && attempt == 0;
                        failure = Some(error.error);
                        if !retry {
                            break;
                        }
                    }
                }
            }
        }
        pending.count = 0;
        if let Some(mut error) = failure {
            error.message = format!("{}: {}", signal.as_str(), error.message);
            let description = error.to_string();
            *lock(&self.shared.last_export_error) = Some(description.clone());
            result.outcome.failures.push(description);
            result.error = Some(error);
        } else {
            match signal {
                OtlpSignal::Traces => result.outcome.exported_spans = count,
                OtlpSignal::Metrics => result.outcome.exported_metrics = count,
                OtlpSignal::Logs => result.outcome.exported_logs = count,
            }
        }
        result
    }

    async fn post(&self, config: &ResolvedSignalConfig, body: &[u8]) -> Result<(), AttemptError> {
        let content_type = match config.protocol {
            OtlpProtocol::HttpJson => "application/json",
            OtlpProtocol::HttpProtobuf => "application/x-protobuf",
            OtlpProtocol::Grpc => "application/grpc+proto",
        };
        let grpc = config.protocol == OtlpProtocol::Grpc;
        let client = match &self.shared.h2c {
            Some(client) if grpc && is_cleartext(&config.endpoint) => client,
            _ => &self.shared.client,
        };
        let mut request = client
            .post(&config.endpoint)
            .timeout(Duration::from_millis(config.timeout_ms))
            .header("content-type", content_type)
            .header("user-agent", "kiana-telemetry")
            .body(body.to_vec());
        if grpc {
            request = request.header("te", "trailers");
        }
        for (key, value) in &config.headers {
            request = request.header(key.as_str(), value.as_str());
        }
        let response = request.send().await.map_err(|error| {
            let retryable = error.is_timeout();
            let message = if retryable {
                "request timeout".to_owned()
            } else {
                error.without_url().to_string()
            };
            AttemptError {
                retryable,
                error: OtlpError::transport(message),
            }
        })?;
        let status = response.status();
        if !status.is_success() {
            return Err(AttemptError {
                retryable: status.as_u16() == 500,
                error: OtlpError::http(
                    status.as_u16(),
                    status.canonical_reason().unwrap_or("collector error"),
                ),
            });
        }
        if grpc
            && let Some(grpc_status) = response.headers().get("grpc-status")
            && grpc_status.to_str().ok() != Some("0")
        {
            return Err(AttemptError {
                retryable: false,
                error: OtlpError::transport(format!(
                    "gRPC status {}",
                    grpc_status.to_str().unwrap_or("<invalid>")
                )),
            });
        }
        Ok(())
    }
}

fn is_cleartext(endpoint: &str) -> bool {
    endpoint
        .get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("http://"))
}

#[derive(Default)]
struct BatchResult {
    outcome: ExportOutcome,
    error: Option<OtlpError>,
}

impl BatchResult {
    fn into_result(self) -> Result<ExportOutcome, OtlpError> {
        self.error.map_or(Ok(self.outcome), Err)
    }
}

struct AttemptError {
    error: OtlpError,
    retryable: bool,
}

struct InFlight<'a> {
    exporter: &'a OtlpExporter,
    signal: OtlpSignal,
    count: usize,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if self.count > 0 {
            self.exporter
                .note_dropped(self.signal, DropReason::Cancelled, self.count);
        }
    }
}

fn encode(
    protocol: OtlpProtocol,
    json: impl FnOnce() -> Vec<u8>,
    protobuf: impl FnOnce() -> Vec<u8>,
) -> Vec<u8> {
    match protocol {
        OtlpProtocol::HttpJson => json(),
        OtlpProtocol::HttpProtobuf => protobuf(),
        OtlpProtocol::Grpc => grpc_frame(&protobuf()),
    }
}

fn encode_json(request: &impl Serialize) -> Vec<u8> {
    serde_json::to_value(request)
        .map(|value| kiana_json::js_object::stringify(&value).into_bytes())
        .unwrap_or_default()
}

#[doc(hidden)]
pub fn encode_trace_body(request: &ExportTraceServiceRequest) -> Vec<u8> {
    encode_json(request)
}

#[doc(hidden)]
pub fn encode_metrics_body(request: &ExportMetricsServiceRequest) -> Vec<u8> {
    encode_json(request)
}

#[doc(hidden)]
pub fn encode_logs_body(request: &ExportLogsServiceRequest) -> Vec<u8> {
    encode_json(request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_urls_follow_the_otel_http_convention() {
        let config = OtlpConfig::new("http://collector:4318/");
        assert_eq!(
            config.signal_url("traces"),
            "http://collector:4318/v1/traces"
        );
        let explicit = OtlpConfig::new("http://collector:4318/v1/traces");
        assert_eq!(
            explicit.signal_url("traces"),
            "http://collector:4318/v1/traces"
        );
    }

    #[test]
    fn grpc_urls_use_the_collector_service_paths() {
        let config = OtlpConfig::new("http://collector:4317").with_protocol(OtlpProtocol::Grpc);
        assert_eq!(
            config.grpc_url("traces"),
            "http://collector:4317/opentelemetry.proto.collector.trace.v1.TraceService/Export"
        );
        assert_eq!(
            config.grpc_url("logs"),
            "http://collector:4317/opentelemetry.proto.collector.logs.v1.LogsService/Export"
        );
        assert_eq!(
            config.grpc_url("metrics"),
            "http://collector:4317/opentelemetry.proto.collector.metrics.v1.MetricsService/Export"
        );
    }

    #[test]
    fn protocol_parsing_is_forgiving_and_defaults_to_protobuf() {
        assert_eq!(
            OtlpProtocol::from_str_or_default("grpc"),
            OtlpProtocol::Grpc
        );
        assert_eq!(
            OtlpProtocol::from_str_or_default("HTTP/JSON"),
            OtlpProtocol::HttpJson
        );
        assert_eq!(
            OtlpProtocol::from_str_or_default("unknown"),
            OtlpProtocol::HttpProtobuf
        );
    }

    #[test]
    fn enqueue_and_flush_keep_counts() {
        let exporter = OtlpExporter::new(OtlpConfig::new("http://127.0.0.1:1")).expect("exporter");
        assert_eq!(exporter.buffered(), (0, 0, 0));
        let measurement = RecordedTelemetryMeasurement {
            kind: crate::index::MetricKind::Counter,
            name: "kiana.test".into(),
            description: None,
            unit: None,
            boundaries: None,
            value: 1.0,
            attributes: IndexMap::new(),
            context: None,
        };
        assert_eq!(exporter.enqueue_metrics([measurement]), 1);
        assert_eq!(exporter.buffered(), (0, 0, 1));
    }

    #[test]
    fn unreachable_exporter_returns_an_error_without_panicking() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let exporter =
            OtlpExporter::new(OtlpConfig::new("http://127.0.0.1:9").with_timeout_ms(200))
                .expect("exporter");
        let span = crate::index::StoredSpan {
            id: "scope:1".into(),
            trace_id: "scope:trace".into(),
            name: "root".into(),
            started_ms: 1.0,
            ended_ms: 2.0,
            ..crate::index::StoredSpan::default()
        };
        let outcome = runtime.block_on(exporter.export_spans_best_effort(&[span]));
        assert!(!outcome.is_success());
        assert_eq!(outcome.attempted_requests, 1);
        assert!(!outcome.failures.is_empty());
    }
}
