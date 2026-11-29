//! Opt-in bridge from the rolling logger to session telemetry.

use std::sync::{Arc, Weak};

use kiana_agent_core::SessionTelemetry;
use kiana_config::logging::{LogLevel, LogSink, LogSinkRecord};
use kiana_telemetry::otel::SeverityNumber;
use kiana_telemetry::{AttributeValue, SpanAttributes};

/// Forwards accepted process log records to the session while its telemetry is alive.
pub struct SessionLogBridge {
    telemetry: Weak<SessionTelemetry>,
}

impl SessionLogBridge {
    pub fn new(telemetry: &Arc<SessionTelemetry>) -> Self {
        Self {
            telemetry: Arc::downgrade(telemetry),
        }
    }
}

impl LogSink for SessionLogBridge {
    fn on_record(&self, record: &LogSinkRecord<'_>) {
        let (severity, text) = match record.level {
            LogLevel::Off => return,
            LogLevel::Error => (SeverityNumber::Error, "ERROR"),
            LogLevel::Warn => (SeverityNumber::Warn, "WARN"),
            LogLevel::Info => (SeverityNumber::Info, "INFO"),
            LogLevel::Debug => (SeverityNumber::Debug, "DEBUG"),
            LogLevel::Trace => (SeverityNumber::Trace, "TRACE"),
        };
        if let Some(telemetry) = self.telemetry.upgrade() {
            let mut attributes = SpanAttributes::new();
            attributes.insert(
                "log.target".into(),
                AttributeValue::String(record.target.to_owned()),
            );
            telemetry.record_log(severity, text, record.message, attributes);
        }
    }
}
