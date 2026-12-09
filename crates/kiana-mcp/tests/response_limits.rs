use std::sync::Arc;

use http::{HeaderMap, HeaderValue};
use kiana_mcp::auth_provider::{FetchInit, FetchResponse, McpFetch, McpTransportError};
use kiana_mcp::oauth::discovery::{
    DiscoverProtectedResourceOptions, discover_protected_resource_metadata,
};
use kiana_mcp::oauth::flow::{
    RegisterClientOptions, StartAuthorizationOptions, register_client, start_authorization,
};
use kiana_mcp::transports::streamable_http::{
    StreamableHttpTransport, StreamableHttpTransportOptions,
};
use kiana_mcp::transports::{McpTransport, McpTransportSendOptions};
use serde_json::json;
use url::Url;

#[tokio::test]
async fn bounded_reads_count_all_chunks_and_drop_the_stream_at_the_limit() {
    let mut response = FetchResponse::new(
        200,
        HeaderMap::new(),
        Box::pin(futures::stream::iter([
            Ok(b"abc".to_vec()),
            Ok(b"de".to_vec()),
        ])),
    );
    assert_eq!(response.read_bounded_bytes(5).await.unwrap(), b"abcde");

    let limited_body = |second_chunk: &[u8]| {
        let mut chunks = [b"abc".to_vec(), second_chunk.to_vec()].into_iter();
        FetchResponse::new(
            200,
            HeaderMap::new(),
            Box::pin(futures::stream::poll_fn(move |_| {
                std::task::Poll::Ready(Some(Ok(chunks.next().expect("read beyond the limit"))))
            })),
        )
    };
    let mut response = limited_body(b"def");
    assert!(
        response
            .read_bounded_bytes(5)
            .await
            .unwrap_err()
            .to_string()
            .contains("5-byte limit")
    );
    assert!(!response.has_body());

    let mut response = limited_body(b"def");
    assert_eq!(response.read_truncated_text(5).await.unwrap(), "abcde");
    assert!(!response.has_body());

    let mut response = limited_body(b"de");
    assert_eq!(response.read_truncated_text(5).await.unwrap(), "abcde");
    assert!(!response.has_body());
}

struct JsonResponse(Vec<u8>);

#[async_trait::async_trait]
impl McpFetch for JsonResponse {
    async fn fetch(&self, _: &Url, _: FetchInit) -> Result<FetchResponse, McpTransportError> {
        let mut headers = HeaderMap::new();
        headers.insert("content-type", HeaderValue::from_static("application/json"));
        Ok(FetchResponse::from_bytes(200, headers, self.0.clone()))
    }
}

#[tokio::test]
async fn streamable_http_applies_the_configured_limit_to_json_responses() {
    let transport = StreamableHttpTransport::new(StreamableHttpTransportOptions {
        url: "https://service.example/mcp".to_owned(),
        max_message_bytes: Some(16),
        fetch: Some(Arc::new(JsonResponse(
            br#"{"jsonrpc":"2.0","id":1,"result":{}}"#.to_vec(),
        ))),
        ..StreamableHttpTransportOptions::default()
    })
    .unwrap();
    transport.start().await.unwrap();
    let error = transport
        .send(
            json!({"jsonrpc":"2.0","id":1,"method":"ping"}),
            McpTransportSendOptions::default(),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("16-byte limit"), "{error}");
}

#[tokio::test]
async fn protected_resource_metadata_is_limited_to_one_mebibyte() {
    let error = discover_protected_resource_metadata(
        "https://service.example/mcp",
        &DiscoverProtectedResourceOptions {
            fetch: Some(Arc::new(JsonResponse(vec![b' '; 1024 * 1024 + 1]))),
            ..DiscoverProtectedResourceOptions::default()
        },
    )
    .await
    .unwrap_err();
    assert!(error.message().contains("1048576-byte limit"), "{error}");
}

#[tokio::test]
async fn protected_resource_metadata_requires_https_except_on_http_loopback() {
    let mut options = DiscoverProtectedResourceOptions {
        fetch: Some(Arc::new(JsonResponse(
            br#"{"resource":"http://127.0.0.17"}"#.to_vec(),
        ))),
        resource_metadata_url: Some(Url::parse("http://idp.example/metadata").unwrap()),
        ..DiscoverProtectedResourceOptions::default()
    };
    assert!(
        discover_protected_resource_metadata("https://service.example/mcp", &options)
            .await
            .unwrap_err()
            .as_insecure_endpoint()
            .is_some()
    );
    options.resource_metadata_url = None;
    assert!(
        discover_protected_resource_metadata("http://127.0.0.17/mcp", &options)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn registration_and_authorization_require_secure_endpoints() {
    let server = "http://service.example";
    assert!(
        register_client(server, RegisterClientOptions::default())
            .await
            .unwrap_err()
            .as_insecure_endpoint()
            .is_some()
    );
    assert!(
        start_authorization(server, StartAuthorizationOptions::default())
            .await
            .unwrap_err()
            .as_insecure_endpoint()
            .is_some()
    );
}
