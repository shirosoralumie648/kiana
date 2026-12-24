use crate::common;

use std::sync::Arc;

use common::telemetry::session_runtime;
use common::{HarnessOptions, create_harness, run, settings_from_json};
use kiana_agent_core::SessionTelemetry;
use kiana_config::logging::{self, LogLevel};
use kiana_telemetry::ContentCapture;
use kiana_telemetry::otel::convert::{derive_span_id, derive_trace_id};
use serde_json::{Value, json};

const TARGET: &str = "kiana::telemetry_test";

#[tokio::test]
async fn bridge_emits_records_with_trace_context() {
    run(async {
        let log_dir = tempfile::tempdir().expect("temporary logger directory");
        let logger = logging::init_with_level(log_dir.path(), LogLevel::Trace);
        assert!(logger.enabled);

        let telemetry = Arc::new(
            SessionTelemetry::new().with_capture(ContentCapture::from_settings(true, 4096, None)),
        );
        let defaults = create_harness(HarnessOptions {
            telemetry: Some(Arc::clone(&telemetry)),
            ..Default::default()
        })
        .await;
        logging::log(LogLevel::Info, TARGET, "bridge off\nfile only");
        assert!(telemetry.recorded_logs().is_empty());
        let file = std::fs::read_to_string(&logger.path).expect("rolling log");
        assert!(file.ends_with(" INFO  kiana::telemetry_test: bridge off\\nfile only\n"));
        defaults.cleanup();
        drop(defaults);

        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "telemetry": {"offline": true, "logs": {"bridge": true}}
            }))),
            telemetry: Some(Arc::clone(&telemetry)),
            ..Default::default()
        })
        .await;
        let runtime = session_runtime(&harness);
        let root = telemetry
            .begin_agent_run("bridge test")
            .await
            .expect("root");
        let turn = telemetry.begin_turn(1, "test").await.expect("turn");
        let turn_id = turn.span().span_context_id();
        let trace_id = derive_trace_id(&turn_id.trace_id);
        let span_id = derive_span_id(&turn_id.span_id);

        for (level, message) in [
            (LogLevel::Error, "error message"),
            (LogLevel::Warn, "warn message"),
            (LogLevel::Info, "info\nmessage"),
            (LogLevel::Debug, "debug message"),
        ] {
            logging::log(level, TARGET, message);
        }

        let records = telemetry.recorded_logs();
        let mut snapshot = Vec::new();
        for (record, severity) in records.iter().zip([17, 13, 9, 5]) {
            assert_eq!(record.severity_number.as_i32(), severity);
            assert_eq!(record.trace_id.as_deref(), Some(trace_id.as_str()));
            assert_eq!(record.span_id.as_deref(), Some(span_id.as_str()));
            assert!(record.time_unix_nano.parse::<u64>().unwrap() > 0);
            assert_eq!(record.observed_time_unix_nano, record.time_unix_nano);

            let mut record = serde_json::to_value(record).expect("log record");
            record["timeUnixNano"] = json!("<unix nanos>");
            record["observedTimeUnixNano"] = json!("<unix nanos>");
            record["traceId"] = json!("<active trace>");
            record["spanId"] = json!("<active turn>");
            snapshot.push(record);
        }
        assert_eq!(records.len(), 4);
        insta::assert_snapshot!(kiana_json::js_object::stringify_pretty(
            &Value::Array(snapshot),
            2
        ));
        let file = std::fs::read_to_string(&logger.path).expect("rolling log");
        assert!(file.contains(" INFO  kiana::telemetry_test: info\\nmessage\n"));

        turn.finish().await;
        telemetry.end_turn();
        root.finish().await;
        telemetry.end_agent_run();

        runtime.dispose().await;
        let count = telemetry.recorded_logs().len();
        logging::log(LogLevel::Info, TARGET, "after runtime teardown");
        assert_eq!(telemetry.recorded_logs().len(), count);
        logging::init_with_level(log_dir.path(), LogLevel::Off);
    })
    .await;
}
