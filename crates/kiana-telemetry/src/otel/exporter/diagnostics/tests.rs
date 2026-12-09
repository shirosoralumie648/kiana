use super::*;

#[tokio::test]
async fn http_body_preview_redacts_credentials_and_truncates_unicode() {
    let body = format!(
        "Cannot export /help from /home/alice/project password=abc secret access-value. {}",
        "🦀".repeat(MAX_DETAIL_BYTES)
    );
    let headers = [("x-api-key".into(), "access-value".into())].into();
    let detail = http_body_detail(body.into(), &headers).await.unwrap();
    assert!(
        detail.starts_with(
            "Cannot export /help from <local-path> password=[REDACTED] secret [REDACTED]."
        ),
        "{detail}"
    );
    assert_eq!(detail.chars().count(), MAX_DETAIL_CHARS);
    assert!(detail.ends_with('…'));
    assert!(detail.contains('🦀'));
    assert!(!detail.contains('�'));
}

#[tokio::test]
async fn http_body_preview_redacts_a_header_value_cut_off_by_the_read_limit() {
    for component in ["opaque", "密"] {
        let credential = component.repeat(MAX_DETAIL_BYTES);
        let body = format!("Denied: {credential}");
        let headers = [("authorization".into(), format!("Bearer {credential}"))].into();
        let detail = http_body_detail(body.into(), &headers).await.unwrap();
        assert_eq!(detail, "Denied: [REDACTED]…");
    }
}

#[tokio::test]
async fn http_body_preview_redacts_escaped_json_credentials() {
    let body = r#"{"password":"secret\" with spaces","message":"Denied"}"#;
    let detail = http_body_detail(body.into(), &IndexMap::new())
        .await
        .unwrap();
    assert!(detail.contains(r#""password":[REDACTED],"message":"Denied""#));
    assert!(!detail.contains("with spaces"));
}

#[tokio::test]
async fn http_body_preview_redacts_an_unterminated_quoted_credential() {
    let secret = "private value ".repeat(MAX_DETAIL_BYTES);
    let body = format!("Rejected: password=\"{secret}\"");
    let detail = http_body_detail(body.into(), &IndexMap::new())
        .await
        .unwrap();
    assert_eq!(detail, "Rejected: password=[REDACTED]…");
}

#[test]
fn collector_target_keeps_host_and_path_without_url_credentials_or_query() {
    let url =
        Url::parse("https://secret-user:secret-pass@host:4318/v1/traces?secret=query#fragment")
            .unwrap();
    assert_eq!(
        collector_target(&url, &IndexMap::new()).as_deref(),
        Some("host:4318/v1/traces")
    );
}

#[test]
fn http_not_found_hint_matches_the_protocol_and_signal() {
    for (signal, protocol, expected) in [
        (OtlpSignal::Traces, OtlpProtocol::HttpJson, "/v1/traces"),
        (OtlpSignal::Logs, OtlpProtocol::HttpProtobuf, "/v1/logs"),
        (OtlpSignal::Traces, OtlpProtocol::Grpc, "OTLP/gRPC port"),
    ] {
        let hint = http_hint(404, signal, protocol).unwrap();
        assert!(hint.contains(expected), "{hint}");
    }
}

#[test]
fn export_errors_clear_only_the_recovered_signal() {
    let mut errors = ExportErrors::default();
    errors.record(OtlpSignal::Metrics, Some("metrics failed"));
    errors.record(OtlpSignal::Traces, Some("traces failed"));
    errors.record(OtlpSignal::Logs, None);
    assert_eq!(errors.latest().as_deref(), Some("traces failed"));
    errors.record(OtlpSignal::Traces, None);
    assert_eq!(errors.latest().as_deref(), Some("metrics failed"));
    errors.record(OtlpSignal::Metrics, None);
    assert_eq!(errors.latest(), None);
}
