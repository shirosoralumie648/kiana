use crate::common;

use kiana_telemetry::otel::{
    ExportLogsServiceRequest, OtlpSignal, ResourceLogs, ScopeLogs, SeverityNumber,
    encode_logs_body, encode_metrics_body, encode_trace_body, log_record_with_severity,
    metrics_request, resource, trace_request,
};

fn bodies() -> [Vec<u8>; 3] {
    let traces = trace_request("wp19-test", &[common::span("turn \"one\"")]);
    let mut metrics = metrics_request("wp19-test", &[common::metric()]);
    let point = &mut metrics.resource_metrics[0].scope_metrics[0].metrics[0]
        .sum
        .as_mut()
        .unwrap()
        .data_points[0];
    point.start_time_unix_nano = "1700000000000000000".into();
    point.time_unix_nano = "1700000000000001000".into();
    let ids = common::span("root");
    let mut log = log_record_with_severity(
        SeverityNumber::Warn,
        "WARN",
        Some("line 1\nline 2".into()),
        Vec::new(),
        Some(ids.trace_id),
        Some(ids.id),
    );
    log.time_unix_nano = "1700000000000001000".into();
    log.observed_time_unix_nano = "1700000000000001000".into();
    let logs = ExportLogsServiceRequest {
        resource_logs: vec![ResourceLogs {
            resource: Some(resource(
                "wp19-test",
                env!("CARGO_PKG_VERSION"),
                None,
                OtlpSignal::Logs,
                false,
            )),
            scope_logs: vec![ScopeLogs {
                scope: traces.resource_spans[0].scope_spans[0].scope.clone(),
                log_records: vec![log],
            }],
        }],
    };
    [
        encode_trace_body(&traces),
        encode_metrics_body(&metrics),
        encode_logs_body(&logs),
    ]
}

#[test]
fn body_byte_identical() {
    let first = bodies();
    assert_eq!(first, bodies());
    let metrics = std::str::from_utf8(&first[1]).unwrap();
    assert!(metrics.contains("\"asDouble\":1}"), "{metrics}");
}

#[test]
fn golden_bodies() {
    // Validate the live version before masking just that attribute. Every other
    // byte, including the key order and any unrelated version, stays in the golden.
    let attribute = r#""service.version","value":{"stringValue":""#;
    let version = format!("{attribute}{}\"", env!("CARGO_PKG_VERSION"));
    let [traces, metrics, logs] = bodies().map(|bytes| {
        let text = String::from_utf8(bytes).unwrap();
        assert_eq!(text.matches(&version).count(), 1);
        text.replace(&version, &format!("{attribute}[VERSION]\""))
    });
    insta::assert_snapshot!("traces", traces);
    insta::assert_snapshot!("metrics", metrics);
    insta::assert_snapshot!("logs", logs);
}
