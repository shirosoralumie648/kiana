//! 从 reqwest 错误链提取超时、解析与连接失败等信息，转换为客户端无关的传输错误。

use std::error::Error;
use std::io;

use super::{HttpError, TransportErrorKind};

pub(super) fn map_reqwest_error(error: reqwest::Error, url: Option<&url::Url>) -> HttpError {
    use TransportErrorKind as Kind;

    let status = error.status().map(|status| status.as_u16());
    let kind = if status == Some(407) {
        Kind::ProxyAuthentication
    } else if error.is_timeout() {
        Kind::Timeout
    } else if error.is_redirect() {
        Kind::Redirect
    } else {
        classify_transport_source(error.source()).unwrap_or_else(|| {
            if error.is_builder() {
                Kind::InvalidRequest
            } else {
                Kind::Network
            }
        })
    };
    HttpError::at_url(kind, error.url().or(url)).with_response_status(status)
}

pub(super) fn classify_transport_source(
    mut source: Option<&(dyn Error + 'static)>,
) -> Option<TransportErrorKind> {
    use TransportErrorKind as Kind;

    // reqwest exposes its timeout and redirect kinds, but its TLS and proxy sources are
    // opaque here. Inspect their descriptions for classification only. Never display them.
    while let Some(error) = source {
        let description = error.to_string().to_ascii_lowercase();
        let kind = if [
            "proxy authorization required",
            "proxy authentication required",
        ]
        .iter()
        .any(|marker| description.contains(marker))
        {
            Some(Kind::ProxyAuthentication)
        } else if ["certificate", "unknownissuer", "notvalidforname"]
            .iter()
            .any(|marker| description.contains(marker))
        {
            Some(Kind::TlsCertificate)
        } else if [
            "tunnel error:",
            "proxy connect",
            "socks error:",
            "proxy scheme",
        ]
        .iter()
        .any(|marker| description.contains(marker))
        {
            Some(Kind::ProxyFailed)
        } else if [
            "dns error",
            "dns lookup",
            "failed to lookup address information",
            "name or service not known",
            "no such host is known",
            "getaddrinfo",
        ]
        .iter()
        .any(|marker| description.contains(marker))
        {
            Some(Kind::DnsFailed)
        } else if [
            "tls handshake",
            "tls alert",
            "received fatal alert",
            "invalid peer message",
            "invalid server name",
        ]
        .iter()
        .any(|marker| description.contains(marker))
        {
            Some(Kind::TlsHandshake)
        } else {
            error
                .downcast_ref::<io::Error>()
                .and_then(|io| match io.kind() {
                    io::ErrorKind::ConnectionRefused => Some(Kind::ConnectionRefused),
                    io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::BrokenPipe => Some(Kind::ConnectionReset),
                    _ => None,
                })
        };
        if kind.is_some() {
            return kind;
        }
        source = error.source();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::reqwest_client::ReqwestHttpClient;
    use crate::http::{HttpClient, HttpRequest};

    struct RejectDns;

    impl reqwest::dns::Resolve for RejectDns {
        fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
            Box::pin(async { Err(io::Error::other("private-resolver-details").into()) })
        }
    }

    #[tokio::test]
    async fn connection_refusal_identifies_local_service_without_disclosing_credentials() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback");
        let address = listener.local_addr().expect("loopback address");
        drop(listener);
        let raw = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("client builds");
        let error = ReqwestHttpClient::from_client(raw)
            .execute(
                HttpRequest {
                    method: "GET".into(),
                    url: format!("http://secret-user:secret-password@{address}/v1/secret-path?api_key=secret-query"),
                    timeout_ms: Some(1_000),
                    ..HttpRequest::default()
                },
                None,
            )
            .await;
        let error = error.err().expect("connection failure");
        assert_eq!(error.kind(), Some(TransportErrorKind::ConnectionRefused));
        assert_eq!(error.endpoint(), Some(format!("http://{address}").as_str()));
        assert_eq!(error.status, None);
        assert!(error.message.contains("ollama serve"));
        assert!(!format!("{error:?}").contains("secret-"));
    }

    #[tokio::test]
    async fn dns_diagnosis_keeps_only_endpoint_origin() {
        let client = ReqwestHttpClient::from_client(
            reqwest::Client::builder()
                .no_proxy()
                .dns_resolver(std::sync::Arc::new(RejectDns))
                .build()
                .expect("client"),
        );
        let result = client
            .execute(
                HttpRequest {
                    method: "GET".into(),
                    url:
                        "https://private-user:private-pass@example.invalid:8443/v1?key=private-key"
                            .into(),
                    ..HttpRequest::default()
                },
                None,
            )
            .await;
        let error = result.err().expect("DNS failure");
        assert_eq!(error.kind(), Some(TransportErrorKind::DnsFailed));
        assert_eq!(error.endpoint(), Some("https://example.invalid:8443"));
        assert!(error.message.contains("HTTP_PROXY"));
        assert!(!format!("{error:?}").contains("private-"));
    }

    #[tokio::test]
    async fn invalid_authorization_value_is_never_echoed() {
        let error = ReqwestHttpClient::default()
            .execute(
                HttpRequest {
                    method: "GET".into(),
                    url: "https://example.invalid/v1?key=private-query".into(),
                    headers: vec![("authorization".into(), "Bearer private-key\n".into())],
                    ..HttpRequest::default()
                },
                None,
            )
            .await
            .err()
            .expect("request rejected before connecting");
        assert_eq!(error.kind(), Some(TransportErrorKind::InvalidRequest));
        assert_eq!(error.endpoint(), Some("https://example.invalid"));
        assert!(!format!("{error:?}").contains("private-"));
    }

    #[test]
    fn opaque_transport_causes_keep_distinct_classifications() {
        for (description, expected) in [
            ("dns error", TransportErrorKind::DnsFailed),
            (
                "invalid peer certificate: UnknownIssuer",
                TransportErrorKind::TlsCertificate,
            ),
            (
                "tunnel error: proxy authorization required",
                TransportErrorKind::ProxyAuthentication,
            ),
            (
                "tunnel error: failed to create underlying connection",
                TransportErrorKind::ProxyFailed,
            ),
        ] {
            assert_eq!(
                classify_transport_source(Some(&io::Error::other(description))),
                Some(expected)
            );
        }
    }
}
