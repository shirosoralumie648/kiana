use indexmap::IndexMap;
use kiana_telemetry::otel::{
    OtlpExporter, OtlpProtocol, OtlpSignal, OtlpSignalConfig, TelemetrySettings, resolve_signal,
};

#[test]
fn per_signal_precedence_matrix() {
    let setting = OtlpSignalConfig {
        endpoint: Some("https://settings.example/base".into()),
        protocol: Some("http/protobuf".into()),
        headers: Some(IndexMap::from([("x-layer".into(), "settings".into())])),
        timeout_ms: Some(300),
        ..OtlpSignalConfig::default()
    };
    let configured = TelemetrySettings {
        traces: setting.clone(),
        metrics: setting.clone(),
        logs: setting,
        ..TelemetrySettings::default()
    };
    let defaults = TelemetrySettings::default();
    let mut snapshot = Vec::new();
    for (signal, env_prefix) in OtlpSignal::ALL
        .into_iter()
        .zip(["TRACES", "METRICS", "LOGS"])
    {
        for layer in ["specific", "generic", "settings", "default"] {
            let settings = if layer == "default" {
                &defaults
            } else {
                &configured
            };
            let result = resolve_signal(settings, signal, |key| {
                let signal_prefix = format!("OTEL_EXPORTER_OTLP_{env_prefix}_");
                let (field, is_specific) = if let Some(field) = key.strip_prefix(&signal_prefix) {
                    (field, true)
                } else {
                    (key.strip_prefix("OTEL_EXPORTER_OTLP_")?, false)
                };
                match (layer, is_specific, field) {
                    ("specific", true, "ENDPOINT") => Some("https://specific.example/custom"),
                    ("specific", true, "PROTOCOL") => Some("http/json"),
                    ("specific", true, "HEADERS") => Some("x-layer=specific,x-other=1"),
                    ("specific", true, "TIMEOUT") => Some("100"),
                    ("generic" | "specific", false, "ENDPOINT") => {
                        Some("https://generic.example/base")
                    }
                    ("generic" | "specific", false, "PROTOCOL") => Some("http/protobuf"),
                    ("generic" | "specific", false, "HEADERS") => Some("x-layer=generic"),
                    ("generic" | "specific", false, "TIMEOUT") => Some("200"),
                    _ => None,
                }
                .map(str::to_owned)
            });
            let path = format!("/v1/{}", signal.as_str());
            let (endpoint, protocol, timeout, headers) = match layer {
                "specific" => (
                    "https://specific.example/custom".into(),
                    OtlpProtocol::HttpJson,
                    100,
                    2,
                ),
                "generic" => (
                    format!("https://generic.example/base{path}"),
                    OtlpProtocol::HttpProtobuf,
                    200,
                    1,
                ),
                "settings" => (
                    format!("https://settings.example/base{path}"),
                    OtlpProtocol::HttpProtobuf,
                    300,
                    1,
                ),
                _ => (
                    format!("http://localhost:4318{path}"),
                    OtlpProtocol::HttpProtobuf,
                    5000,
                    0,
                ),
            };
            assert!(result.enabled);
            assert_eq!(
                (
                    result.endpoint.as_str(),
                    result.protocol,
                    result.timeout_ms,
                    result.headers.len()
                ),
                (endpoint.as_str(), protocol, timeout, headers)
            );
            assert_eq!(
                result.headers.get("x-layer").map(String::as_str),
                (layer != "default").then_some(layer)
            );
            snapshot.push(format!(
                "{} {layer} {} {} {} {:?}",
                signal.as_str(),
                result.endpoint,
                result.protocol,
                result.timeout_ms,
                result.headers
            ));
        }
    }
    insta::assert_snapshot!("matrix", snapshot.join("\n"));
}

#[test]
fn invalid_endpoint_disables_only_that_signal() {
    let settings = TelemetrySettings::default();
    for (field, invalid) in [
        ("ENDPOINT", "file:///private"),
        ("PROTOCOL", "udp"),
        ("TIMEOUT", "0"),
        ("TIMEOUT", "bad"),
    ] {
        let key = format!("OTEL_EXPORTER_OTLP_TRACES_{field}");
        let exporter = OtlpExporter::from_settings_with_env(&settings, |name| {
            (name == key).then(|| invalid.into())
        })
        .unwrap();
        let traces = exporter.signal_config(OtlpSignal::Traces);
        assert!(!traces.enabled);
        assert!(
            traces
                .error
                .as_deref()
                .unwrap()
                .contains(&field.to_ascii_lowercase())
        );
        assert!(exporter.signal_config(OtlpSignal::Metrics).enabled);
        assert!(exporter.signal_config(OtlpSignal::Logs).enabled);
    }
}

#[test]
fn signal_endpoint_used_verbatim() {
    let settings = TelemetrySettings::default();
    let env = |key: &str| match key {
        "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT" => Some("http://HOST:4318/custom/%2F/?x=1".into()),
        "OTEL_EXPORTER_OTLP_ENDPOINT" => Some("http://host:4318/prefix/v1/metrics/?x=1".into()),
        "OTEL_EXPORTER_OTLP_HEADERS" => Some("x-generic=value".into()),
        _ => None,
    };
    let traces = resolve_signal(&settings, OtlpSignal::Traces, env);
    assert_eq!(traces.endpoint, "http://HOST:4318/custom/%2F/?x=1");
    assert_eq!(traces.headers["x-generic"], "value");
    assert_eq!(
        resolve_signal(&settings, OtlpSignal::Metrics, env).endpoint,
        "http://host:4318/prefix/v1/metrics?x=1"
    );
    assert_eq!(
        resolve_signal(&settings, OtlpSignal::Logs, |key| {
            (key == "OTEL_EXPORTER_OTLP_ENDPOINT")
                .then(|| "http://host:4318/prefix%20space/?x=1".into())
        })
        .endpoint,
        "http://host:4318/prefix%20space/v1/logs?x=1"
    );
}

#[test]
fn sdk_disabled_and_per_signal_none() {
    let settings = TelemetrySettings::default();
    for (key, value) in [
        ("OTEL_SDK_DISABLED", "true"),
        ("KIANA_TELEMETRY", "0"),
        ("OTEL_METRICS_EXPORTER", "none"),
    ] {
        for signal in OtlpSignal::ALL {
            let resolved = resolve_signal(&settings, signal, |name| {
                (name == key).then(|| value.into())
            });
            assert_eq!(
                resolved.enabled,
                key == "OTEL_METRICS_EXPORTER" && signal != OtlpSignal::Metrics
            );
            assert_eq!(resolved.error, None);
        }
    }
}
