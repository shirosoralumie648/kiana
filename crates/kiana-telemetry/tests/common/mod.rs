#![allow(dead_code)]

pub mod collector;

use kiana_telemetry::index::MetricKind;
use kiana_telemetry::otel::{LogRecord, log_record};
use kiana_telemetry::{RecordedTelemetryMeasurement, StoredSpan};

pub fn span(name: &str) -> StoredSpan {
    StoredSpan {
        id: "0123456789abcdef".into(),
        trace_id: "0123456789abcdef0123456789abcdef".into(),
        name: name.into(),
        started_ms: 1_700_000_000_000.0,
        ended_ms: 1_700_000_000_001.0,
        ..StoredSpan::default()
    }
}

pub fn metric() -> RecordedTelemetryMeasurement {
    RecordedTelemetryMeasurement {
        kind: MetricKind::Counter,
        name: "kiana.test".into(),
        description: None,
        unit: None,
        boundaries: None,
        value: 1.0,
        attributes: Default::default(),
        context: None,
    }
}

pub fn log() -> LogRecord {
    log_record("explicit test log", Vec::new(), None, None)
}
