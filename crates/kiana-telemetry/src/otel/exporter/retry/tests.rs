use reqwest::StatusCode;
use reqwest::header::HeaderValue;

use super::*;

#[test]
fn http_retries_only_the_otlp_statuses() {
    let mut headers = HeaderMap::new();
    headers.insert(RETRY_AFTER, HeaderValue::from_static("3"));
    for status in [429, 502, 503, 504] {
        let error = AttemptError::http(StatusCode::from_u16(status).unwrap(), &headers);
        assert_eq!(
            error.retry_delay(1, &mut Duration::default()),
            Some(Duration::from_secs(3))
        );
        assert_eq!(error.retry_delay(3, &mut Duration::default()), None);
    }
    for status in [400, 401, 408, 500, 501] {
        let error = AttemptError::http(StatusCode::from_u16(status).unwrap(), &headers);
        assert_eq!(error.retry_delay(1, &mut Duration::default()), None);
    }
    headers.insert(RETRY_AFTER, HeaderValue::from_static("61"));
    assert_eq!(
        AttemptError::http(StatusCode::TOO_MANY_REQUESTS, &headers)
            .retry_delay(1, &mut Duration::default()),
        None
    );
}

#[test]
fn retry_after_supports_http_date_and_numeric_delay() {
    let now = UNIX_EPOCH + Duration::from_secs(784_111_777);
    for date in [
        "Sun, 06 Nov 1994 08:49:40 GMT",
        "Sunday, 06-Nov-94 08:49:40 GMT",
        "Sun Nov  6 08:49:40 1994",
    ] {
        assert_eq!(retry_after(date, now), Some(Duration::from_secs(3)));
    }
    assert_eq!(retry_after("3", now), Some(Duration::from_secs(3)));
    assert_eq!(
        retry_after("Sun, 06 Nov 1994 08:49:36 GMT", now),
        Some(Duration::ZERO)
    );
    assert_eq!(retry_after("Mon, 29 Feb 2100 00:00:00 GMT", now), None);
    assert_eq!(retry_after("tomorrow", now), None);
}

#[test]
fn grpc_classifies_status_and_requires_retry_info_for_resource_exhaustion() {
    let mut headers = HeaderMap::new();
    let request_headers = IndexMap::new();
    for (status, retryable) in [
        ("14", true),
        ("4", true),
        ("10", true),
        ("8", false),
        ("3", false),
        ("13", false),
    ] {
        headers.insert("grpc-status", HeaderValue::from_static(status));
        let error = grpc_status(&headers, &request_headers)
            .unwrap()
            .unwrap_err();
        assert_eq!(
            error.retry_delay(1, &mut Duration::default()).is_some(),
            retryable,
            "status {status}"
        );
    }
    headers.insert("grpc-status", HeaderValue::from_static("8"));
    headers.insert(
        "grpc-status-details-bin",
        HeaderValue::from_static("invalid%"),
    );
    assert_eq!(
        grpc_status(&headers, &request_headers)
            .unwrap()
            .unwrap_err()
            .retry_delay(1, &mut Duration::default()),
        None
    );

    // google.rpc.Status containing an Any<RetryInfo> with a Duration of 2.5s.
    let retry_info =
        "CAgaNgoodHlwZS5nb29nbGVhcGlzLmNvbS9nb29nbGUucnBjLlJldHJ5SW5mbxIKCggIAhCAyrXuAQ";
    for encoded in [retry_info.to_owned(), format!("{retry_info}==")] {
        headers.insert(
            "grpc-status-details-bin",
            HeaderValue::from_str(&encoded).unwrap(),
        );
        let error = grpc_status(&headers, &request_headers)
            .unwrap()
            .unwrap_err();
        assert_eq!(
            error.retry_delay(1, &mut Duration::default()),
            Some(Duration::from_millis(2500))
        );
    }
    let inconsistent = retry_info.replacen("CAga", "CAca", 1);
    headers.insert(
        "grpc-status-details-bin",
        HeaderValue::from_str(&inconsistent).unwrap(),
    );
    assert_eq!(
        grpc_status(&headers, &request_headers)
            .unwrap()
            .unwrap_err()
            .retry_delay(1, &mut Duration::default()),
        None
    );
    headers.insert(
        "grpc-status-details-bin",
        HeaderValue::from_static(
            "CAgaKgoodHlwZS5nb29nbGVhcGlzLmNvbS9nb29nbGUucnBjLlJldHJ5SW5mbw==",
        ),
    );
    assert!(
        grpc_status(&headers, &request_headers)
            .unwrap()
            .unwrap_err()
            .retry_delay(1, &mut Duration::default())
            .is_some()
    );
}

#[test]
fn repeated_grpc_throttling_increases_the_server_delay() {
    let error = AttemptError {
        error: OtlpError::transport("backpressure"),
        retry: Retry::Throttled(Duration::from_secs(2)),
    };
    let mut throttle = Duration::ZERO;
    assert_eq!(
        error.retry_delay(1, &mut throttle),
        Some(Duration::from_secs(2))
    );
    assert_eq!(
        error.retry_delay(2, &mut throttle),
        Some(Duration::from_secs(4))
    );
    assert_eq!(error.retry_delay(3, &mut throttle), None);
}

#[tokio::test]
async fn grpc_status_is_read_from_initial_headers_or_trailers() {
    let request_headers = [("x-custom-auth".into(), "opaque-value".into())].into();
    for (status, success, retryable) in [
        ("0", true, false),
        ("14", false, true),
        ("16", false, false),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert("grpc-status", HeaderValue::from_static(status));
        headers.insert(
            "grpc-message",
            HeaderValue::from_static("Denied%20%E4%B8%AD%E6%96%87+%20opaque-value%20%2Fhelp%0A%1B"),
        );
        let initial_result = check_grpc_body(
            grpc_status(&headers, &request_headers),
            reqwest::Body::from(""),
            &request_headers,
        )
        .await;
        let body = reqwest::Body::from("data").with_trailers(std::future::ready(Some(Ok(headers))));
        let trailer_result =
            check_grpc_body(None, reqwest::Body::wrap(body), &request_headers).await;
        for result in [initial_result, trailer_result] {
            assert_eq!(result.is_ok(), success);
            if let Err(error) = result {
                let message = &error.error.message;
                assert!(
                    message.contains("Denied 中文+ [REDACTED] /help"),
                    "{message}"
                );
                assert!(!message.contains(char::is_control), "{message:?}");
                if status == "16" {
                    assert!(message.contains("gRPC status 16 (UNAUTHENTICATED)"));
                    assert!(message.contains("OTEL_EXPORTER_OTLP_HEADERS"));
                }
                assert_eq!(
                    error.retry_delay(1, &mut Duration::default()).is_some(),
                    retryable
                );
            }
        }
    }
}
