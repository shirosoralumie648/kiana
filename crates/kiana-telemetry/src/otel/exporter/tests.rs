use super::*;

#[test]
fn legacy_env_config_respects_export_switches() {
    for (switch, value, enabled) in [
        ("KIANA_TELEMETRY", "false", false),
        ("KIANA_TELEMETRY", " oN ", true),
        ("KIANA_OFFLINE", "0", true),
        ("KIANA_OFFLINE", "yes", false),
        ("OTEL_SDK_DISABLED", "0", true),
        ("OTEL_SDK_DISABLED", "1", false),
    ] {
        let config = legacy_env_config(&|name| {
            if name == switch {
                Some(value.into())
            } else if name == "OTEL_EXPORTER_OTLP_ENDPOINT" {
                Some("http://collector:4318".into())
            } else {
                None
            }
        });
        assert_eq!(config.is_some(), enabled, "{switch}={value:?}");
    }
}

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
fn debug_omits_endpoint_and_headers() {
    let mut config = OtlpConfig::new("http://user:credential@localhost");
    config
        .headers
        .insert("authorization".into(), "Bearer credential".into());
    assert!(!format!("{config:?}").contains("credential"));
}

#[test]
fn configured_ca_must_be_loadable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("invalid.pem");
    std::fs::write(&path, "not a certificate").unwrap();
    let result = OtlpExporter::from_settings_with_env(&TelemetrySettings::default(), |key| {
        (key == "OTEL_EXPORTER_OTLP_CERTIFICATE").then(|| path.to_string_lossy().into_owned())
    });
    let error = result.unwrap_err().to_string();
    assert!(error.contains("OTEL_EXPORTER_OTLP_CERTIFICATE"));
    assert!(error.contains("Expected a PEM CA bundle"));
    assert!(!error.contains(&*path.to_string_lossy()));
}

#[tokio::test]
async fn invalid_header_error_reports_source_and_name_without_the_value() {
    let exporter = OtlpExporter::from_settings_with_env(&TelemetrySettings::default(), |key| {
        (key == "OTEL_EXPORTER_OTLP_TRACES_HEADERS")
            .then(|| "Authorization=Bearer opaque-credential\ninvalid".into())
    })
    .unwrap();
    let error = exporter
        .export_spans(&[StoredSpan::default()])
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("OTEL_EXPORTER_OTLP_TRACES_HEADERS"));
    assert!(error.contains("authorization"));
    assert!(error.contains("Remove line breaks and control characters"));
    assert!(!error.contains("opaque-credential"));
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
    let _runtime = runtime.enter();
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let endpoint = format!("http://{}", socket.local_addr().unwrap());
    let mut settings = TelemetrySettings::default();
    settings.traces.endpoint = Some(endpoint);
    let exporter = OtlpExporter::from_settings_with_client_builder(
        &settings,
        |_| None,
        reqwest::ClientBuilder::no_proxy,
    )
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
    assert_eq!(outcome.attempted_requests, 3);
    assert!(!outcome.failures.is_empty());
}
