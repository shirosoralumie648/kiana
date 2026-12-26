//! 根据设置和 OTLP 环境准备会话遥测，将是否启用采集与是否配置导出端区分开。

use super::*;
use crate::logging_bridge::SessionLogBridge;
use kiana_config::settings::schema::Settings;
use kiana_telemetry::otel::{OtlpExporter, OtlpSignal};

fn otlp_environment_configured() -> bool {
    ["", "TRACES_", "METRICS_", "LOGS_"]
        .into_iter()
        .any(|signal| {
            ["ENDPOINT", "PROTOCOL", "HEADERS", "TIMEOUT"]
                .into_iter()
                .any(|field| {
                    std::env::var_os(format!("OTEL_EXPORTER_OTLP_{signal}{field}")).is_some()
                })
        })
}

pub(super) fn create(
    settings: &Settings,
    telemetry_override: Option<Arc<SessionTelemetry>>,
    session_id: &str,
) -> (Arc<SessionTelemetry>, bool, Option<LogSinkGuard>) {
    let otlp_settings = telemetry_settings::from_settings(settings);
    let lookup_env = |key: &str| std::env::var(key).ok();
    let telemetry_enabled =
        kiana_telemetry::otel::settings::export_enabled(&otlp_settings, &lookup_env);
    let (telemetry, export_enabled) = if let Some(telemetry) = telemetry_override {
        (telemetry, telemetry_enabled)
    } else {
        let exporter = (telemetry_enabled
            && (settings.telemetry.is_some() || otlp_environment_configured()))
        .then(|| {
            match OtlpExporter::from_settings_with_client_builder(
                &otlp_settings,
                lookup_env,
                kiana_core::http_dispatcher::with_shared_tls,
            ) {
                Ok(exporter) => Some(exporter),
                Err(error) => {
                    kiana_config::logging::log(
                        kiana_config::logging::LogLevel::Warn,
                        "kiana::otel",
                        &format!("Could not initialize the OTLP exporter: {error}"),
                    );
                    None
                }
            }
        })
        .flatten()
        .filter(|exporter| {
            OtlpSignal::ALL
                .into_iter()
                .any(|signal| exporter.signal_config(signal).enabled)
        });
        match exporter {
            Some(exporter) => (
                Arc::new(SessionTelemetry::new().with_exporter(Arc::new(exporter))),
                true,
            ),
            None => (
                Arc::new(SessionTelemetry::new().with_capture(otlp_settings.content_capture())),
                false,
            ),
        }
    };
    if !session_id.is_empty() {
        // 会话编号写进每个 span 的 `gen_ai.conversation.id`，用来在 OTLP 后端按会话分组。
        telemetry.set_conversation_id(session_id);
    }
    let log_sink = (telemetry_settings::log_bridge_enabled(settings)
        && kiana_telemetry::otel::settings::recording_enabled(&otlp_settings, &lookup_env))
    .then(|| LogSinkGuard::install(Arc::new(SessionLogBridge::new(&telemetry))));
    (telemetry, export_enabled, log_sink)
}

/// 记录会话初始化各阶段（config / hooks / session）的耗时。
pub(super) struct StartupTimer {
    last: std::time::Instant,
    telemetry: Arc<SessionTelemetry>,
}

impl StartupTimer {
    pub(super) fn start_at(started: std::time::Instant, telemetry: Arc<SessionTelemetry>) -> Self {
        Self {
            last: started,
            telemetry,
        }
    }

    /// 记录从上一阶段结束到现在的耗时。
    pub(super) async fn phase(&mut self, name: &str) {
        let now = std::time::Instant::now();
        let duration_ms = now.duration_since(self.last).as_secs_f64() * 1_000.0;
        self.last = now;
        let _ = self.telemetry.record_startup_phase(name, duration_ms).await;
    }
}
