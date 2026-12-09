//! Stage 2 regression tests covering MCP-PM-01/02/03/07/08/09/10 over real loopback TCP,
//! in-memory transport pairs, and real stdio child processes.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use http::{HeaderMap, HeaderValue};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use url::Url;

use kiana_mcp::auth_provider::{
    AuthProvider, FetchBody, FetchInit, FetchResponse, McpFetch, McpTransportError, ReqwestFetch,
    UnauthorizedContext,
};
use kiana_mcp::client::{
    ConnectionState, ElicitationCapabilities, McpClient, McpClientOptions, McpRequestOptions,
    Roots, SamplingCapabilities,
};
use kiana_mcp::oauth::callback::{
    OAuthCallbackServer, OAuthCallbackServerOptions, parse_pasted_callback_url,
};
use kiana_mcp::oauth::errors::OAuthFailure;
use kiana_mcp::oauth::flow::{
    OAuthFlowOptions, OAuthFlowResult, RevokeServerTokensOptions, RevokeTokenOptions,
    TokenRequestOptions, TokenTypeHint, adapt_oauth_provider, authorize_mcp, revoke_server_tokens,
    revoke_token,
};
use kiana_mcp::oauth::provider::{
    McpOAuthProvider, McpOAuthProviderOptions, McpOAuthState, McpOAuthStateStore,
};
use kiana_mcp::oauth::types::{
    AuthorizationServerMetadata, OAuthClientInformationMixed, OAuthClientMetadata,
    OAuthDiscoveryState, OAuthTokens,
};
use kiana_mcp::protocol_types::{
    Audience, AudioContent, BlobResourceContents, CallToolResult, CompleteParams,
    CompletionArgument, CompletionReference, ContentAnnotations, ContentBlock,
    CreateSamplingMessageResult, ElicitationAction, ElicitationCreateParams,
    ElicitationCreateResult, EmbeddedResourceContent, EmbeddedResourceKind,
    LATEST_PROTOCOL_VERSION, LlmContent, LoggingLevel, PromptRole, RelatedTask, ResourceContents,
    ResourceLinkContent, Root, SamplingContent, SamplingContentBlock, TaskParams, TaskStatus,
    TaskSupport, TextContent, ToLlmContentOptions, Tool, ToolExecution, to_annotated_llm_content,
    to_llm_content, to_llm_content_with_options,
};
use kiana_mcp::testing::{InMemoryTransport, create_in_memory_transport_pair};
use kiana_mcp::transports::McpTransport;
use kiana_mcp::transports::stdio::{StdioTransport, StdioTransportOptions};
use kiana_mcp::transports::streamable_http::{
    StreamableHttpTransport, StreamableHttpTransportOptions,
};

// ---------------------------------------------------------------------------
// Minimal loopback HTTP test server helpers
// ---------------------------------------------------------------------------

struct RawHttpRequest {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl RawHttpRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

async fn read_http_request<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> Option<RawHttpRequest> {
    let mut first = String::new();
    if reader.read_line(&mut first).await.ok()? == 0 {
        return None;
    }
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let mut headers = Vec::new();
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await.ok()? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            let name = name.trim().to_owned();
            let value = value.trim().to_owned();
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.parse().unwrap_or(0);
            }
            headers.push((name, value));
        }
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body).await.ok()?;
    }
    Some(RawHttpRequest {
        method,
        target,
        headers,
        body,
    })
}

async fn write_http_response<W: tokio::io::AsyncWrite + Unpin>(
    writer: &mut W,
    status: u16,
    reason: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) {
    let mut head = format!("HTTP/1.1 {status} {reason}\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!(
        "content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    ));
    let _ = writer.write_all(head.as_bytes()).await;
    let _ = writer.write_all(body).await;
    let _ = writer.flush().await;
}

// ---------------------------------------------------------------------------
// MCP-PM-01: Legacy 2024-11-05 HTTP+SSE & Auto Fallback (Loopback TCP)
// ---------------------------------------------------------------------------

async fn spawn_legacy_sse_server(
    post_sse_status: Option<(u16, &'static str, &'static str)>,
    endpoint_event_data: String,
    required_bearer: Option<String>,
) -> (String, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let url = format!("http://{addr}/sse");
    let seen_versions = Arc::new(Mutex::new(Vec::<String>::new()));
    let versions_clone = Arc::clone(&seen_versions);

    let handle = tokio::spawn(async move {
        let (sse_tx, sse_rx) = mpsc::unbounded_channel::<String>();
        let sse_tx = Arc::new(sse_tx);
        let sse_rx = Arc::new(tokio::sync::Mutex::new(Some(sse_rx)));
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            let sse_tx = Arc::clone(&sse_tx);
            let sse_rx = Arc::clone(&sse_rx);
            let endpoint_data = endpoint_event_data.clone();
            let required_bearer = required_bearer.clone();
            let versions_clone = Arc::clone(&versions_clone);
            tokio::spawn(async move {
                let (read_half, mut write_half) = socket.into_split();
                let mut reader = BufReader::new(read_half);
                let Some(request) = read_http_request(&mut reader).await else {
                    return;
                };
                if let Some(expected_token) = &required_bearer {
                    let expected_header = format!("Bearer {expected_token}");
                    if request.header("authorization") != Some(expected_header.as_str()) {
                        write_http_response(
                            &mut write_half,
                            401,
                            "Unauthorized",
                            &[("www-authenticate", "Bearer realm=\"legacy\"")],
                            b"unauthorized",
                        )
                        .await;
                        return;
                    }
                }
                if request.method == "POST" && request.target == "/sse" {
                    let (status, content_type, body) =
                        post_sse_status.unwrap_or((405, "text/plain", "Method Not Allowed"));
                    write_http_response(
                        &mut write_half,
                        status,
                        "Rejected",
                        &[("content-type", content_type)],
                        body.as_bytes(),
                    )
                    .await;
                    return;
                }
                if request.method == "GET" && request.target == "/sse" {
                    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n";
                    if write_half.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }
                    let event = format!("event: endpoint\ndata: {endpoint_data}\n\n");
                    if write_half.write_all(event.as_bytes()).await.is_err() {
                        return;
                    }
                    let _ = write_half.flush().await;
                    let rx = sse_rx.lock().await.take();
                    if let Some(mut rx) = rx {
                        while let Some(payload) = rx.recv().await {
                            let frame = format!("event: message\ndata: {payload}\n\n");
                            if write_half.write_all(frame.as_bytes()).await.is_err() {
                                break;
                            }
                            let _ = write_half.flush().await;
                        }
                    }
                    return;
                }
                if request.method == "POST" && request.target.starts_with("/messages") {
                    let message: Value =
                        serde_json::from_slice(&request.body).unwrap_or(Value::Null);
                    let method = message.get("method").and_then(Value::as_str);
                    write_http_response(&mut write_half, 202, "Accepted", &[], b"Accepted").await;
                    match method {
                        Some("initialize") => {
                            if let Some(v) = message
                                .get("params")
                                .and_then(|p| p.get("protocolVersion"))
                                .and_then(Value::as_str)
                            {
                                versions_clone.lock().unwrap().push(v.to_owned());
                            }
                            let reply = json!({
                                "jsonrpc": "2.0",
                                "id": message["id"],
                                "result": {
                                    "protocolVersion": "2024-11-05",
                                    "capabilities": {"tools": {}},
                                    "serverInfo": {"name": "legacy-sse-server", "version": "1.0"}
                                }
                            });
                            let _ = sse_tx.send(reply.to_string());
                        }
                        Some("tools/list") => {
                            let reply = json!({
                                "jsonrpc": "2.0",
                                "id": message["id"],
                                "result": {
                                    "tools": [{
                                        "name": "legacy_echo",
                                        "description": "Legacy SSE echo tool",
                                        "inputSchema": {"type": "object"}
                                    }]
                                }
                            });
                            let _ = sse_tx.send(reply.to_string());
                        }
                        _ => {}
                    }
                }
            });
        }
    });
    (url, seen_versions, handle)
}

#[tokio::test]
async fn legacy_sse_direct_connects_over_loopback_tcp() {
    let (url, seen_versions, server) =
        spawn_legacy_sse_server(None, "/messages?session=legacy-1".to_owned(), None).await;
    let transport = Arc::new(
        StreamableHttpTransport::new_legacy_sse(StreamableHttpTransportOptions {
            url,
            ..StreamableHttpTransportOptions::default()
        })
        .expect("legacy transport"),
    );
    let client = McpClient::new(McpClientOptions::default());
    let init = client.connect(transport).await.expect("connect");
    assert_eq!(init.protocol_version, "2024-11-05");
    assert_eq!(*seen_versions.lock().unwrap(), vec!["2024-11-05"]);

    let tools = client
        .list_tools(&McpRequestOptions::new())
        .await
        .expect("list tools");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "legacy_echo");

    let diag = client.diagnostics();
    assert_eq!(diag.transport.as_ref().map(|t| t.mode), Some("legacy-sse"));
    client.close().await.expect("close");
    server.abort();
}

#[tokio::test]
async fn auto_http_falls_back_when_streamable_http_is_unsupported_over_loopback_tcp() {
    for status_case in [
        (405, "text/plain", "Method Not Allowed"),
        (404, "text/plain", "Not Found"),
        (400, "text/plain", "Bad Request"),
        (501, "text/plain", "Not Implemented"),
        (200, "text/html", "<html>legacy</html>"),
    ] {
        let (url, seen_versions, server) = spawn_legacy_sse_server(
            Some(status_case),
            "/messages?session=fallback".to_owned(),
            None,
        )
        .await;
        let transport = Arc::new(
            StreamableHttpTransport::new(StreamableHttpTransportOptions {
                url,
                ..StreamableHttpTransportOptions::default()
            })
            .expect("auto transport"),
        );
        let client = McpClient::new(McpClientOptions::default());
        let init = client.connect(transport).await.expect("fallback connect");
        assert_eq!(init.protocol_version, "2024-11-05");
        assert_eq!(*seen_versions.lock().unwrap(), vec!["2024-11-05"]);

        let tools = client
            .list_tools(&McpRequestOptions::new())
            .await
            .expect("list tools via fallback");
        assert_eq!(tools[0].name, "legacy_echo");
        assert_eq!(
            client.diagnostics().transport.as_ref().map(|t| t.mode),
            Some("legacy-sse (fallback)")
        );
        client.close().await.expect("close");
        server.abort();
    }
}

#[tokio::test]
async fn streamable_only_reports_legacy_sse_hint_on_405_over_loopback_tcp() {
    let (url, _, server) = spawn_legacy_sse_server(None, "/messages".to_owned(), None).await;
    let transport = Arc::new(
        StreamableHttpTransport::new_streamable_only(StreamableHttpTransportOptions {
            url,
            ..StreamableHttpTransportOptions::default()
        })
        .expect("streamable only"),
    );
    let client = McpClient::new(McpClientOptions::default());
    let error = client.connect(transport).await.expect_err("405 rejected");
    assert_eq!(error.status(), Some(405));
    assert!(
        error.message().contains("2024-11-05") && error.message().contains("legacy fallback"),
        "expected legacy fallback hint, got: {error}"
    );
    server.abort();
}

#[tokio::test]
async fn legacy_sse_rejects_cross_origin_endpoint_over_loopback_tcp() {
    let (url, _, server) =
        spawn_legacy_sse_server(None, "https://attacker.example/messages".to_owned(), None).await;
    let transport = Arc::new(
        StreamableHttpTransport::new_legacy_sse(StreamableHttpTransportOptions {
            url,
            ..StreamableHttpTransportOptions::default()
        })
        .expect("legacy transport"),
    );
    let error = transport
        .start()
        .await
        .expect_err("cross-origin endpoint must be rejected");
    assert!(
        error.message().contains("cross-origin"),
        "unexpected error: {error}"
    );
    server.abort();
}

struct RefreshingBearerAuth {
    token: Mutex<Option<String>>,
    refreshes: AtomicUsize,
}

#[async_trait]
impl AuthProvider for RefreshingBearerAuth {
    async fn token(&self) -> Option<String> {
        self.token.lock().unwrap().clone()
    }

    async fn on_unauthorized(
        &self,
        _context: UnauthorizedContext,
    ) -> Result<(), McpTransportError> {
        self.refreshes.fetch_add(1, Ordering::SeqCst);
        *self.token.lock().unwrap() = Some("fresh-token".to_owned());
        Ok(())
    }

    fn has_on_unauthorized(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn legacy_sse_refreshes_oauth_token_on_401_over_loopback_tcp() {
    let (url, _, server) = spawn_legacy_sse_server(
        None,
        "/messages?session=auth".to_owned(),
        Some("fresh-token".to_owned()),
    )
    .await;
    let auth = Arc::new(RefreshingBearerAuth {
        token: Mutex::new(Some("expired-token".to_owned())),
        refreshes: AtomicUsize::new(0),
    });
    let transport = Arc::new(
        StreamableHttpTransport::new_legacy_sse(StreamableHttpTransportOptions {
            url,
            auth_provider: Some(auth.clone()),
            ..StreamableHttpTransportOptions::default()
        })
        .expect("legacy transport"),
    );
    let client = McpClient::new(McpClientOptions::default());
    client
        .connect(transport)
        .await
        .expect("connect after 401 refresh");
    assert_eq!(auth.refreshes.load(Ordering::SeqCst), 1);
    let tools = client
        .list_tools(&McpRequestOptions::new())
        .await
        .expect("tools");
    assert_eq!(tools[0].name, "legacy_echo");
    client.close().await.expect("close");
    server.abort();
}

#[derive(Default)]
struct FailingRefreshAuth {
    refreshes: AtomicUsize,
}

#[async_trait]
impl AuthProvider for FailingRefreshAuth {
    async fn token(&self) -> Option<String> {
        Some("expired-token".to_owned())
    }

    async fn on_unauthorized(
        &self,
        _context: UnauthorizedContext,
    ) -> Result<(), McpTransportError> {
        self.refreshes.fetch_add(1, Ordering::SeqCst);
        Err(McpTransportError::http(400, "OAuth refresh rejected", ""))
    }

    fn has_on_unauthorized(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn auto_http_preserves_oauth_refresh_errors_without_probing_legacy_over_loopback_tcp() {
    let (url, _, server) =
        spawn_legacy_sse_server(None, "/messages".to_owned(), Some("fresh-token".to_owned())).await;
    let auth = Arc::new(FailingRefreshAuth::default());
    let transport = Arc::new(
        StreamableHttpTransport::new(StreamableHttpTransportOptions {
            url,
            auth_provider: Some(auth.clone()),
            ..StreamableHttpTransportOptions::default()
        })
        .expect("auto transport"),
    );
    let client = McpClient::new(McpClientOptions::default());
    let error = client
        .connect(transport)
        .await
        .expect_err("OAuth refresh failed");
    assert_eq!(error.status(), Some(400));
    assert_eq!(error.message(), "OAuth refresh rejected");
    assert_eq!(auth.refreshes.load(Ordering::SeqCst), 1);
    server.abort();
}

// ---------------------------------------------------------------------------
// MCP-PM-02: Modern MCP Primitives (Elicitation, Sampling, Tasks, Subscriptions, Logging, Completion)
// ---------------------------------------------------------------------------

async fn connect_in_memory_with_responder<F>(
    client: &McpClient,
    capabilities: Value,
    responder: F,
) -> (Arc<InMemoryTransport>, Arc<Mutex<Vec<Value>>>)
where
    F: Fn(&Value) -> Option<Value> + Send + Sync + 'static,
{
    let (client_transport, server_transport) = create_in_memory_transport_pair().into_parts();
    let client_transport = Arc::new(client_transport);
    let server_transport = Arc::new(server_transport);
    let recorded = Arc::new(Mutex::new(Vec::<Value>::new()));
    let sink = Arc::clone(&recorded);
    let peer = Arc::clone(&server_transport);
    let responder = Arc::new(responder);
    let _sub = server_transport.on_message(move |message: &Value| {
        sink.lock().unwrap().push(message.clone());
        let reply = if message.get("method").and_then(Value::as_str) == Some("initialize") {
            Some(json!({
                "jsonrpc": "2.0",
                "id": message["id"],
                "result": {
                    "protocolVersion": LATEST_PROTOCOL_VERSION,
                    "capabilities": capabilities,
                    "serverInfo": {"name": "modern-server", "version": "2.0"}
                }
            }))
        } else {
            responder(message)
        };
        if let Some(reply) = reply {
            let peer = Arc::clone(&peer);
            tokio::spawn(async move {
                let _ = peer.send(reply).await;
            });
        }
        Ok(())
    });
    server_transport.start().await.expect("server start");
    client
        .connect(client_transport as Arc<dyn McpTransport>)
        .await
        .expect("client connect");
    (server_transport, recorded)
}

#[tokio::test]
async fn modern_elicitation_form_url_validation_and_complete_notification() {
    let client = McpClient::new(McpClientOptions::default());
    let _elicit_sub = client.set_elicitation_handler(Arc::new(|params, _ctx| {
        Box::pin(async move {
            match params {
                ElicitationCreateParams::Form(form) => {
                    let related = RelatedTask::from_meta(form.meta.as_ref());
                    assert_eq!(related.map(|t| t.task_id), Some("task-42".to_owned()));
                    if form.message == "return-invalid" {
                        // Missing required field "confirm"
                        return Ok(ElicitationCreateResult::new(
                            ElicitationAction::Accept,
                            Some(Map::new()),
                        ));
                    }
                    let mut content = Map::new();
                    content.insert("confirm".to_owned(), Value::Bool(true));
                    content.insert(
                        "email".to_owned(),
                        Value::String("dev@kiana.dev".to_owned()),
                    );
                    Ok(ElicitationCreateResult::new(
                        ElicitationAction::Accept,
                        Some(content),
                    ))
                }
                ElicitationCreateParams::Url(url_params) => {
                    assert_eq!(url_params.elicitation_id, "e-1");
                    Ok(ElicitationCreateResult::new(
                        ElicitationAction::Accept,
                        None,
                    ))
                }
            }
        })
    }));
    let completed = Arc::new(Mutex::new(Vec::<String>::new()));
    let completed_sink = Arc::clone(&completed);
    let _complete_sub = client.on_elicitation_complete(Arc::new(move |notif| {
        completed_sink
            .lock()
            .unwrap()
            .push(notif.elicitation_id.clone());
        Ok(())
    }));

    let (server, recorded) = connect_in_memory_with_responder(&client, json!({}), |_| None).await;
    let init_msg = recorded
        .lock()
        .unwrap()
        .iter()
        .find(|m| m.get("method") == Some(&json!("initialize")))
        .cloned()
        .expect("initialize");
    assert_eq!(
        init_msg["params"]["capabilities"]["elicitation"],
        json!({"form": {}, "url": {}})
    );

    // 1. Valid form elicitation with related-task metadata
    let mut meta = Map::new();
    RelatedTask {
        task_id: "task-42".to_owned(),
    }
    .insert_into_meta(&mut meta);
    server
        .send(json!({
            "jsonrpc": "2.0",
            "id": "el-form",
            "method": "elicitation/create",
            "params": {
                "mode": "form",
                "message": "Confirm deployment",
                "requestedSchema": {
                    "type": "object",
                    "properties": {
                        "confirm": {"type": "boolean"},
                        "email": {"type": "string", "format": "email"}
                    },
                    "required": ["confirm"]
                },
                "_meta": meta
            }
        }))
        .await
        .expect("send form elicitation");

    // 2. Handler returning invalid form content is rejected with -32603
    server
        .send(json!({
            "jsonrpc": "2.0",
            "id": "el-bad-result",
            "method": "elicitation/create",
            "params": {
                "message": "return-invalid",
                "requestedSchema": {
                    "type": "object",
                    "properties": {"confirm": {"type": "boolean"}},
                    "required": ["confirm"]
                },
                "_meta": {"io.modelcontextprotocol/related-task": {"taskId": "task-42"}}
            }
        }))
        .await
        .expect("send invalid result elicitation");

    // 3. Valid URL elicitation + unsafe javascript: URL rejected with -32602
    server
        .send(json!({
            "jsonrpc": "2.0",
            "id": "el-url",
            "method": "elicitation/create",
            "params": {
                "mode": "url",
                "message": "Authorize external tool",
                "elicitationId": "e-1",
                "url": "https://auth.example/consent"
            }
        }))
        .await
        .expect("send url elicitation");
    server
        .send(json!({
            "jsonrpc": "2.0",
            "id": "el-bad-url",
            "method": "elicitation/create",
            "params": {
                "mode": "url",
                "message": "Bad scheme",
                "elicitationId": "e-2",
                "url": "javascript:alert(1)"
            }
        }))
        .await
        .expect("send bad url elicitation");

    // 4. notifications/elicitation/complete
    server
        .send(json!({
            "jsonrpc": "2.0",
            "method": "notifications/elicitation/complete",
            "params": {"elicitationId": "e-1"}
        }))
        .await
        .expect("send complete notification");

    tokio::time::sleep(Duration::from_millis(50)).await;
    let replies = recorded.lock().unwrap().clone();
    let find_reply = |id: &str| {
        replies
            .iter()
            .find(|m| m.get("id").and_then(Value::as_str) == Some(id))
            .cloned()
            .unwrap_or_else(|| panic!("missing reply for {id}: {replies:?}"))
    };
    assert_eq!(find_reply("el-form")["result"]["action"], json!("accept"));
    assert_eq!(
        find_reply("el-form")["result"]["_meta"][RelatedTask::META_KEY],
        json!({"taskId": "task-42"})
    );
    assert_eq!(
        find_reply("el-form")["result"]["content"]["email"],
        json!("dev@kiana.dev")
    );
    assert_eq!(find_reply("el-bad-result")["error"]["code"], json!(-32603));
    assert_eq!(find_reply("el-url")["result"]["action"], json!("accept"));
    assert_eq!(find_reply("el-bad-url")["error"]["code"], json!(-32602));
    assert_eq!(*completed.lock().unwrap(), vec!["e-1"]);
    client.close().await.expect("close");
}

#[tokio::test]
async fn modern_sampling_capability_gating_and_tool_content() {
    // Base sampling handler (no context/tools capability)
    let client = McpClient::new(McpClientOptions::default());
    let _sub = client.set_sampling_handler(Arc::new(|params, _ctx| {
        Box::pin(async move {
            assert_eq!(params.max_tokens, 64);
            Ok(CreateSamplingMessageResult {
                role: PromptRole::Assistant,
                content: SamplingContent::text("sampled reply"),
                model: "test-model".to_owned(),
                stop_reason: Some("endTurn".to_owned()),
                meta: None,
                extra: Map::new(),
            })
        })
    }));
    let (server, recorded) = connect_in_memory_with_responder(&client, json!({}), |_| None).await;
    let init_msg = recorded
        .lock()
        .unwrap()
        .iter()
        .find(|m| m.get("method") == Some(&json!("initialize")))
        .cloned()
        .expect("initialize");
    assert_eq!(init_msg["params"]["capabilities"]["sampling"], json!({}));

    server
        .send(json!({
            "jsonrpc": "2.0",
            "id": "s-ok",
            "method": "sampling/createMessage",
            "params": {
                "messages": [{"role": "user", "content": {"type": "text", "text": "hi"}}],
                "maxTokens": 64
            }
        }))
        .await
        .expect("send text sampling");
    server
        .send(json!({
            "jsonrpc": "2.0",
            "id": "s-tools-denied",
            "method": "sampling/createMessage",
            "params": {
                "messages": [{"role": "user", "content": {"type": "text", "text": "hi"}}],
                "maxTokens": 64,
                "tools": [{"name": "calc", "inputSchema": {"type": "object"}}]
            }
        }))
        .await
        .expect("send tools sampling without capability");

    tokio::time::sleep(Duration::from_millis(50)).await;
    let replies = recorded.lock().unwrap().clone();
    let ok_reply = replies
        .iter()
        .find(|m| m.get("id") == Some(&json!("s-ok")))
        .expect("s-ok");
    assert_eq!(
        ok_reply["result"]["content"]["text"],
        json!("sampled reply")
    );
    let denied_reply = replies
        .iter()
        .find(|m| m.get("id") == Some(&json!("s-tools-denied")))
        .expect("s-tools-denied");
    assert_eq!(denied_reply["error"]["code"], json!(-32602));
    client.close().await.expect("close");

    // Tool-enabled sampling handler
    let client_tools = McpClient::new(McpClientOptions::default());
    let _sub2 = client_tools.set_sampling_handler_with_capabilities(
        SamplingCapabilities {
            context: true,
            tools: true,
        },
        Arc::new(|_params, _ctx| {
            Box::pin(async move {
                Ok(CreateSamplingMessageResult {
                    role: PromptRole::Assistant,
                    content: SamplingContent::Single(SamplingContentBlock::ToolUse {
                        id: "call-1".to_owned(),
                        name: "calc".to_owned(),
                        input: Map::new(),
                        extra: Map::new(),
                    }),
                    model: "test-model".to_owned(),
                    stop_reason: Some("toolUse".to_owned()),
                    meta: None,
                    extra: Map::new(),
                })
            })
        }),
    );
    let (server2, recorded2) =
        connect_in_memory_with_responder(&client_tools, json!({}), |_| None).await;
    let init2 = recorded2
        .lock()
        .unwrap()
        .iter()
        .find(|m| m.get("method") == Some(&json!("initialize")))
        .cloned()
        .expect("init2");
    assert_eq!(
        init2["params"]["capabilities"]["sampling"],
        json!({"context": {}, "tools": {}})
    );
    server2
        .send(json!({
            "jsonrpc": "2.0",
            "id": "s-tools-ok",
            "method": "sampling/createMessage",
            "params": {
                "messages": [{"role": "user", "content": {"type": "text", "text": "compute"}}],
                "includeContext": "thisServer",
                "maxTokens": 64,
                "tools": [{"name": "calc", "inputSchema": {"type": "object"}}]
            }
        }))
        .await
        .expect("send tool sampling");
    tokio::time::sleep(Duration::from_millis(50)).await;
    let reply2 = recorded2
        .lock()
        .unwrap()
        .iter()
        .find(|m| m.get("id") == Some(&json!("s-tools-ok")))
        .cloned()
        .expect("s-tools-ok");
    assert_eq!(reply2["result"]["content"]["type"], json!("tool_use"));
    client_tools.close().await.expect("close");
}

#[tokio::test]
async fn modern_tasks_subscriptions_logging_and_completion_end_to_end() {
    let client = McpClient::new(McpClientOptions::default());
    let updated_uris = Arc::new(Mutex::new(Vec::<String>::new()));
    let uri_sink = Arc::clone(&updated_uris);
    let _res_sub = client.on_resource_updated(Arc::new(move |notif| {
        uri_sink.lock().unwrap().push(notif.uri.clone());
        Ok(())
    }));
    let log_levels = Arc::new(Mutex::new(Vec::<LoggingLevel>::new()));
    let log_sink = Arc::clone(&log_levels);
    let _log_sub = client.on_logging_message(Arc::new(move |notif| {
        log_sink.lock().unwrap().push(notif.level);
        Ok(())
    }));
    let task_statuses = Arc::new(Mutex::new(Vec::<TaskStatus>::new()));
    let task_sink = Arc::clone(&task_statuses);
    let _task_sub = client.on_task_status(Arc::new(move |task| {
        task_sink.lock().unwrap().push(task.status);
        Ok(())
    }));

    let caps = json!({
        "logging": {},
        "completions": {},
        "resources": {"subscribe": true},
        "tasks": {"list": {}, "cancel": {}, "requests": {"tools": {"call": {}}}}
    });
    let (server, _recorded) = connect_in_memory_with_responder(&client, caps, |msg| {
        let id = msg.get("id")?.clone();
        let method = msg.get("method")?.as_str()?;
        let result = match method {
            "resources/subscribe" | "resources/unsubscribe" | "logging/setLevel" => json!({}),
            "completion/complete" => json!({
                "completion": {"values": ["alpha", "alpine"], "total": 2, "hasMore": false}
            }),
            "tools/call" => json!({
                "task": {
                    "taskId": "t-1",
                    "status": "working",
                    "createdAt": "2026-01-01T00:00:00Z",
                    "lastUpdatedAt": "2026-01-01T00:00:00Z",
                    "ttl": 60000
                }
            }),
            "tasks/get" => json!({
                "taskId": "t-1",
                "status": "completed",
                "createdAt": "2026-01-01T00:00:00Z",
                "lastUpdatedAt": "2026-01-01T00:00:01Z",
                "ttl": 60000
            }),
            "tasks/result" => json!({
                "content": [{"type": "text", "text": "task output"}]
            }),
            "tasks/list" => json!({
                "tasks": [{
                    "taskId": "t-1",
                    "status": "completed",
                    "createdAt": "2026-01-01T00:00:00Z",
                    "lastUpdatedAt": "2026-01-01T00:00:01Z",
                    "ttl": null
                }],
                "nextCursor": ""
            }),
            "tasks/cancel" => json!({
                "taskId": "t-1",
                "status": "cancelled",
                "createdAt": "2026-01-01T00:00:00Z",
                "lastUpdatedAt": "2026-01-01T00:00:02Z",
                "ttl": 60000
            }),
            _ => return None,
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    })
    .await;

    let opts = McpRequestOptions::new();
    client
        .subscribe_resource("file:///doc.md", &opts)
        .await
        .expect("subscribe");
    client
        .unsubscribe_resource("file:///doc.md", &opts)
        .await
        .expect("unsubscribe");
    client
        .set_logging_level(LoggingLevel::Warning, &opts)
        .await
        .expect("set level");
    let completion = client
        .complete(
            &CompleteParams {
                reference: CompletionReference::Prompt {
                    name: "review".to_owned(),
                    title: None,
                },
                argument: CompletionArgument {
                    name: "branch".to_owned(),
                    value: "al".to_owned(),
                },
                context: None,
                meta: None,
                extra: Map::new(),
            },
            &opts,
        )
        .await
        .expect("complete");
    assert_eq!(completion.completion.values, vec!["alpha", "alpine"]);

    let mut tool = Tool::new("long_job", Map::new());
    tool.execution = Some(ToolExecution {
        task_support: Some(TaskSupport::Optional),
        extra: Map::new(),
    });
    let created = client
        .call_tool_as_task(&tool, None, TaskParams { ttl: Some(60_000) }, &opts)
        .await
        .expect("create task");
    assert_eq!(created.task.task_id, "t-1");
    assert_eq!(created.task.status, TaskStatus::Working);

    let polled = client.get_task("t-1", &opts).await.expect("get task");
    assert!(polled.status.is_terminal());

    let tool_res = client
        .get_tool_task_result("t-1", &opts)
        .await
        .expect("task tool result");
    assert_eq!(
        to_llm_content(&tool_res),
        vec![LlmContent::text("task output")]
    );

    let listed = client.list_tasks(None, &opts).await.expect("list tasks");
    assert_eq!(listed.tasks.len(), 1);
    assert_eq!(listed.next_cursor, None);

    let cancelled = client.cancel_task("t-1", &opts).await.expect("cancel task");
    assert_eq!(cancelled.status, TaskStatus::Cancelled);

    // Server notifications
    for notification in [
        json!({"jsonrpc": "2.0", "method": "notifications/resources/updated", "params": {"uri": "file:///doc.md"}}),
        json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {"level": "error", "logger": "db", "data": "reconnecting"}}),
        json!({"jsonrpc": "2.0", "method": "notifications/tasks/status", "params": {
            "taskId": "t-1", "status": "input_required",
            "createdAt": "2026-01-01T00:00:00Z", "lastUpdatedAt": "2026-01-01T00:00:01Z", "ttl": null
        }}),
    ] {
        server.send(notification).await.expect("notif");
    }
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(*updated_uris.lock().unwrap(), vec!["file:///doc.md"]);
    assert_eq!(*log_levels.lock().unwrap(), vec![LoggingLevel::Error]);
    assert_eq!(
        *task_statuses.lock().unwrap(),
        vec![TaskStatus::InputRequired]
    );
    client.close().await.expect("close");
}

// ---------------------------------------------------------------------------
// MCP-PM-03: Real-World OAuth Hardening (Nonstandard Errors, RFC 7009, Store Recovery, Redirects)
// ---------------------------------------------------------------------------

type ScriptedOAuthHandler =
    dyn Fn(&Url, &FetchInit) -> (u16, Vec<(&'static str, &'static str)>, String) + Send + Sync;

struct ScriptedOAuthFetch {
    handler: Arc<ScriptedOAuthHandler>,
    requests: Mutex<Vec<(String, String)>>,
}

#[async_trait]
impl McpFetch for ScriptedOAuthFetch {
    async fn fetch(&self, url: &Url, init: FetchInit) -> Result<FetchResponse, McpTransportError> {
        let body_text = match &init.body {
            Some(FetchBody::Form(pairs)) => url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(pairs)
                .finish(),
            Some(FetchBody::Text(text)) => text.clone(),
            _ => String::new(),
        };
        self.requests
            .lock()
            .unwrap()
            .push((url.as_str().to_owned(), body_text));
        let (status, raw_headers, response_body) = (self.handler)(url, &init);
        let mut headers = HeaderMap::new();
        for (name, value) in raw_headers {
            headers.insert(
                http::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        Ok(FetchResponse::from_bytes(
            status,
            headers,
            response_body.into_bytes(),
        ))
    }
}

#[tokio::test]
async fn oauth_nonstandard_refresh_errors_self_heal_via_authorize_mcp() {
    for (status, body, extra_header) in [
        (
            400,
            r#"{"error":"invalid_refresh_token","error_description":"revoked"}"#,
            None,
        ),
        (400, "error=expired_refresh_token", None),
        (400, r#"{"error":{"code":"token_expired"}}"#, None),
        (
            401,
            "unauthorized",
            Some(("www-authenticate", "Bearer error=\"invalid_token\"")),
        ),
    ] {
        let redirected = Arc::new(Mutex::new(Vec::<String>::new()));
        let redirected_sink = Arc::clone(&redirected);
        let provider = McpOAuthProvider::new(
            McpOAuthProviderOptions::new(
                "https://mcp.example/mcp",
                "http://127.0.0.1:4100/callback",
                OAuthClientMetadata::default(),
                Arc::new(move |url| {
                    let sink = Arc::clone(&redirected_sink);
                    Box::pin(async move {
                        sink.lock().unwrap().push(url.to_string());
                        Ok(())
                    })
                }),
            )
            .with_client("client-1", None),
        )
        .expect("provider");

        let mut meta_fields = Map::new();
        meta_fields.insert("issuer".to_owned(), json!("https://auth.example"));
        meta_fields.insert(
            "authorization_endpoint".to_owned(),
            json!("https://auth.example/authorize"),
        );
        meta_fields.insert(
            "token_endpoint".to_owned(),
            json!("https://auth.example/token"),
        );
        meta_fields.insert("response_types_supported".to_owned(), json!(["code"]));
        meta_fields.insert(
            "code_challenge_methods_supported".to_owned(),
            json!(["S256"]),
        );
        provider
            .save_discovery_state(&OAuthDiscoveryState {
                authorization_server_url: "https://auth.example".to_owned(),
                authorization_server_metadata: Some(AuthorizationServerMetadata::from_fields(
                    meta_fields,
                )),
                resource_metadata: None,
                resource_metadata_url: None,
            })
            .await
            .expect("save discovery");
        let mut token_fields = Map::new();
        token_fields.insert("access_token".to_owned(), json!("old-access"));
        token_fields.insert("refresh_token".to_owned(), json!("old-refresh"));
        token_fields.insert("token_type".to_owned(), json!("Bearer"));
        provider
            .save_tokens(&OAuthTokens::from_fields(token_fields))
            .await
            .expect("save tokens");

        let fetch = Arc::new(ScriptedOAuthFetch {
            handler: Arc::new(move |_, _| {
                let headers = extra_header.into_iter().collect();
                (status, headers, body.to_owned())
            }),
            requests: Mutex::new(Vec::new()),
        });
        let outcome = authorize_mcp(
            &provider,
            &OAuthFlowOptions {
                server_url: "https://mcp.example/mcp".to_owned(),
                fetch: Some(fetch),
                ..OAuthFlowOptions::default()
            },
        )
        .await
        .expect("nonstandard refresh error self-heals to redirect");
        assert_eq!(outcome, OAuthFlowResult::Redirect);
        assert_eq!(redirected.lock().unwrap().len(), 1);
        assert!(provider.tokens().await.expect("tokens").is_none());
    }
}

#[tokio::test]
async fn oauth_rfc7009_revoke_token_and_server_logout_order_and_best_effort() {
    let provider = McpOAuthProvider::new(
        McpOAuthProviderOptions::new(
            "https://mcp.example/mcp",
            "http://127.0.0.1:4100/callback",
            OAuthClientMetadata::default(),
            Arc::new(|_| Box::pin(async { Ok(()) })),
        )
        .with_client("cid", Some("csec".to_owned())),
    )
    .expect("provider");

    let mut meta_fields = Map::new();
    meta_fields.insert("issuer".to_owned(), json!("https://auth.example"));
    meta_fields.insert(
        "authorization_endpoint".to_owned(),
        json!("https://auth.example/authorize"),
    );
    meta_fields.insert(
        "token_endpoint".to_owned(),
        json!("https://auth.example/token"),
    );
    meta_fields.insert(
        "revocation_endpoint".to_owned(),
        json!("https://auth.example/revoke"),
    );
    meta_fields.insert(
        "revocation_endpoint_auth_methods_supported".to_owned(),
        json!(["client_secret_post"]),
    );
    let metadata = AuthorizationServerMetadata::from_fields(meta_fields);
    assert_eq!(
        metadata.revocation_endpoint(),
        Some("https://auth.example/revoke")
    );
    provider
        .save_discovery_state(&OAuthDiscoveryState {
            authorization_server_url: "https://auth.example".to_owned(),
            authorization_server_metadata: Some(metadata.clone()),
            resource_metadata: None,
            resource_metadata_url: None,
        })
        .await
        .expect("discovery");
    let mut token_fields = Map::new();
    token_fields.insert("access_token".to_owned(), json!("acc-secret"));
    token_fields.insert("refresh_token".to_owned(), json!("ref-secret"));
    token_fields.insert("token_type".to_owned(), json!("Bearer"));
    provider
        .save_tokens(&OAuthTokens::from_fields(token_fields))
        .await
        .expect("tokens");

    let fetch = Arc::new(ScriptedOAuthFetch {
        handler: Arc::new(|_, _| (200, vec![], String::new())),
        requests: Mutex::new(Vec::new()),
    });
    let report = revoke_server_tokens(
        &provider,
        &RevokeServerTokensOptions {
            server_url: "https://mcp.example/mcp".to_owned(),
            fetch: Some(fetch.clone()),
            ..RevokeServerTokensOptions::default()
        },
    )
    .await
    .expect("revoke_server_tokens");
    assert_eq!(
        report.revocation_endpoint.as_deref(),
        Some("https://auth.example/revoke")
    );
    assert!(report.refresh_token_revoked);
    assert!(report.access_token_revoked);
    assert!(report.errors.is_empty());
    assert!(provider.tokens().await.expect("tokens cleared").is_none());

    // Must revoke refresh token first, then access token.
    let calls = fetch.requests.lock().unwrap().clone();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].1.contains("token=ref-secret"));
    assert!(calls[0].1.contains("token_type_hint=refresh_token"));
    assert!(calls[1].1.contains("token=acc-secret"));
    assert!(calls[1].1.contains("token_type_hint=access_token"));

    // Direct revoke_token surfaces server error cleanly
    let failing_fetch = Arc::new(ScriptedOAuthFetch {
        handler: Arc::new(|_, _| (503, vec![], "unavailable".to_owned())),
        requests: Mutex::new(Vec::new()),
    });
    let err = revoke_token(
        "https://auth.example",
        RevokeTokenOptions {
            token: TokenRequestOptions {
                metadata: Some(metadata),
                client_information: OAuthClientInformationMixed::from_fields(Map::from_iter([(
                    "client_id".to_owned(),
                    json!("cid"),
                )])),
                fetch: Some(failing_fetch),
                ..TokenRequestOptions::default()
            },
            token_value: "tok".to_owned(),
            token_type_hint: Some(TokenTypeHint::AccessToken),
            revocation_endpoint: None,
        },
    )
    .await
    .expect_err("503 should fail");
    assert!(err.message().contains("503"));
}

struct FlakyLoadStore {
    fail_reads: AtomicBool,
}

#[async_trait]
impl McpOAuthStateStore for FlakyLoadStore {
    async fn load(&self) -> Result<Option<McpOAuthState>, OAuthFailure> {
        if self.fail_reads.load(Ordering::SeqCst) {
            return Err(OAuthFailure::error("keychain locked"));
        }
        Ok(None)
    }

    async fn save(&self, _state: McpOAuthState) -> Result<(), OAuthFailure> {
        Ok(())
    }
}

#[tokio::test]
async fn adapted_oauth_provider_try_token_surfaces_storage_errors_and_recovers() {
    let store = Arc::new(FlakyLoadStore {
        fail_reads: AtomicBool::new(true),
    });
    let provider = Arc::new(
        McpOAuthProvider::new(
            McpOAuthProviderOptions::new(
                "https://mcp.example/mcp",
                "http://127.0.0.1:4100/callback",
                OAuthClientMetadata::default(),
                Arc::new(|_| Box::pin(async { Ok(()) })),
            )
            .with_store(store.clone()),
        )
        .expect("provider"),
    );
    let auth = adapt_oauth_provider(provider);
    let err = auth
        .try_token()
        .await
        .expect_err("storage failure must surface via try_token");
    assert!(err.message().contains("keychain locked"));

    store.fail_reads.store(false, Ordering::SeqCst);
    assert_eq!(auth.try_token().await.expect("recovered"), None);
}

#[test]
fn reqwest_fetch_validates_oauth_metadata_redirect_origin_allowlist() {
    let valid =
        ReqwestFetch::with_oauth_metadata_redirects([
            Url::parse("https://auth.corp.example").unwrap()
        ]);
    assert!(valid.is_ok());
    let private_rejected =
        ReqwestFetch::with_oauth_metadata_redirects([Url::parse("https://10.0.0.5").unwrap()]);
    assert!(private_rejected.is_err());
    let http_rejected =
        ReqwestFetch::with_oauth_metadata_redirects([
            Url::parse("http://auth.corp.example").unwrap()
        ]);
    assert!(http_rejected.is_err());
}

#[tokio::test]
async fn oauth_accept_unadvertised_iss_allows_trailing_slash_compatibility() {
    let provider = McpOAuthProvider::new(
        McpOAuthProviderOptions::new(
            "https://mcp.example/mcp",
            "http://127.0.0.1:4100/callback",
            OAuthClientMetadata::default(),
            Arc::new(|_| Box::pin(async { Ok(()) })),
        )
        .with_client("cid", None),
    )
    .expect("provider");
    let mut meta_fields = Map::new();
    meta_fields.insert("issuer".to_owned(), json!("https://auth.example"));
    meta_fields.insert(
        "authorization_endpoint".to_owned(),
        json!("https://auth.example/authorize"),
    );
    meta_fields.insert(
        "token_endpoint".to_owned(),
        json!("https://auth.example/token"),
    );
    provider
        .save_discovery_state(&OAuthDiscoveryState {
            authorization_server_url: "https://auth.example".to_owned(),
            authorization_server_metadata: Some(AuthorizationServerMetadata::from_fields(
                meta_fields,
            )),
            resource_metadata: None,
            resource_metadata_url: None,
        })
        .await
        .expect("discovery");
    provider
        .save_code_verifier("verifier-123")
        .await
        .expect("verifier");

    let fetch = Arc::new(ScriptedOAuthFetch {
        handler: Arc::new(|_, _| {
            (
                200,
                vec![("content-type", "application/json")],
                r#"{"access_token":"tok-1","token_type":"Bearer"}"#.to_owned(),
            )
        }),
        requests: Mutex::new(Vec::new()),
    });
    // Strict mode rejects unadvertised iss with trailing slash mismatch.
    let strict_err = authorize_mcp(
        &provider,
        &OAuthFlowOptions {
            server_url: "https://mcp.example/mcp".to_owned(),
            authorization_code: Some("code-1".to_owned()),
            iss: Some("https://auth.example/".to_owned()),
            fetch: Some(fetch.clone()),
            accept_unadvertised_iss: false,
            ..OAuthFlowOptions::default()
        },
    )
    .await
    .expect_err("strict mode rejects trailing slash iss mismatch");
    assert!(strict_err.as_issuer_mismatch().is_some());

    // Compatible mode normalizes single trailing slash when server did not advertise RFC 9207.
    let ok = authorize_mcp(
        &provider,
        &OAuthFlowOptions {
            server_url: "https://mcp.example/mcp".to_owned(),
            authorization_code: Some("code-1".to_owned()),
            iss: Some("https://auth.example/".to_owned()),
            fetch: Some(fetch),
            accept_unadvertised_iss: true,
            ..OAuthFlowOptions::default()
        },
    )
    .await
    .expect("compatible mode accepts matching issuer with trailing slash");
    assert_eq!(ok, OAuthFlowResult::Authorized);
}

// ---------------------------------------------------------------------------
// MCP-PM-07 & MCP-PM-09: Stdio Crash Diagnostics, CJK Stderr, Oversized Immediate Settlement & Multimodal LLM Content
// ---------------------------------------------------------------------------

#[tokio::test]
async fn stdio_crash_preserves_exit_code_and_utf8_cjk_stderr_in_client_diagnostics() {
    let script = r#"
const rl = require("node:readline").createInterface({ input: process.stdin });
rl.on("line", (line) => {
  const msg = JSON.parse(line);
  if (msg.method === "initialize") {
    process.stdout.write(JSON.stringify({
      jsonrpc: "2.0",
      id: msg.id,
      result: {
        protocolVersion: "2025-11-25",
        capabilities: {},
        serverInfo: { name: "crashy-stdio", version: "1.0" }
      }
    }) + "\n");
  } else if (msg.method === "tools/call") {
    process.stderr.write("前缀日志会被截断：数据库连接失败，请检查中文报错详情");
    process.exit(42);
  }
});
"#;
    let mut options = StdioTransportOptions::new("node");
    options.args = Some(vec!["-e".to_owned(), script.to_owned()]);
    // Force truncation inside multi-byte UTF-8 Chinese characters.
    options.max_stderr_bytes = Some(37);
    let transport = Arc::new(StdioTransport::new(options));
    let client = McpClient::new(McpClientOptions::default());
    client
        .connect(transport.clone() as Arc<dyn McpTransport>)
        .await
        .expect("connect");

    let err = client
        .call_tool("boom", None, &McpRequestOptions::new())
        .await
        .expect_err("crash must fail pending call");
    assert_eq!(err.name(), "McpConnectionClosedError");
    assert!(err.message().contains("code 42"), "message: {err}");
    assert!(
        err.message().contains("中文报错详情"),
        "expected intact CJK stderr tail, got: {err}"
    );
    assert!(
        !err.message().contains('\u{fffd}'),
        "CJK stderr tail must not contain U+FFFD: {err}"
    );
    assert_eq!(transport.exit_code(), Some(42));
    let diag = client.diagnostics();
    let tdiag = diag.transport.expect("transport diagnostics");
    assert_eq!(tdiag.mode, "stdio");
    assert_eq!(tdiag.exit_code, Some(42));
    assert!(
        tdiag
            .stderr_tail
            .as_deref()
            .is_some_and(|tail| tail.contains("中文报错详情") && !tail.contains('\u{fffd}'))
    );
}

#[tokio::test]
async fn stdio_oversized_response_settles_pending_request_immediately_with_guidance() {
    let script = r#"
const rl = require("node:readline").createInterface({ input: process.stdin });
rl.on("line", (line) => {
  const msg = JSON.parse(line);
  if (msg.method === "initialize") {
    process.stdout.write(JSON.stringify({
      jsonrpc: "2.0",
      id: msg.id,
      result: {
        protocolVersion: "2025-11-25",
        capabilities: {},
        serverInfo: { name: "big-stdio", version: "1.0" }
      }
    }) + "\n");
  } else if (msg.method === "tools/call") {
    process.stdout.write(JSON.stringify({
      jsonrpc: "2.0",
      id: msg.id,
      result: { content: [{ type: "text", text: "A".repeat(4096) }] }
    }) + "\n");
  }
});
"#;
    let mut options = StdioTransportOptions::new("node");
    options.args = Some(vec!["-e".to_owned(), script.to_owned()]);
    options.max_message_bytes = Some(256);
    let transport = Arc::new(StdioTransport::new(options));
    let client = McpClient::new(McpClientOptions::default());
    client
        .connect(transport as Arc<dyn McpTransport>)
        .await
        .expect("connect");

    let start = tokio::time::Instant::now();
    let err = client
        .call_tool(
            "huge_screenshot",
            None,
            &McpRequestOptions::new().with_timeout_ms(10_000.0),
        )
        .await
        .expect_err("oversized response must settle immediately");
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "must not wait for the 10s request timeout"
    );
    assert!(
        err.message().contains("exceeds 256 bytes") && err.message().contains("max_message_bytes"),
        "expected size limit guidance, got: {err}"
    );
    client.close().await.expect("close");
}

#[test]
fn to_llm_content_preserves_resource_link_description_annotations_and_filters_user_audience() {
    let result = CallToolResult::new(vec![
        ContentBlock::Text(TextContent {
            annotations: Some(ContentAnnotations {
                audience: Some(vec![Audience::User]),
                priority: Some(0.9),
                ..ContentAnnotations::default()
            }),
            ..TextContent::new("User-only banner that must not enter LLM context")
        }),
        ContentBlock::Text(TextContent {
            annotations: Some(ContentAnnotations {
                audience: Some(vec![Audience::Assistant]),
                priority: Some(0.8),
                last_modified: Some("2026-05-01T00:00:00Z".to_owned()),
                ..ContentAnnotations::default()
            }),
            ..TextContent::new("Assistant visible text")
        }),
        ContentBlock::ResourceLink(ResourceLinkContent {
            title: Some("Design Spec".to_owned()),
            description: Some("Architecture overview for Kiana MCP".to_owned()),
            mime_type: Some("text/markdown".to_owned()),
            size: Some(2048.0),
            annotations: Some(ContentAnnotations {
                priority: Some(0.7),
                last_modified: Some("2026-05-01".to_owned()),
                ..ContentAnnotations::default()
            }),
            ..ResourceLinkContent::new("file:///spec.md", "spec.md")
        }),
        ContentBlock::Audio(AudioContent::new("QUJDRA==", "audio/wav")),
        ContentBlock::EmbeddedResource(EmbeddedResourceContent {
            kind: EmbeddedResourceKind::Resource,
            resource: ResourceContents::Blob(BlobResourceContents {
                uri: "file:///report.pdf".to_owned(),
                mime_type: Some("application/pdf".to_owned()),
                blob: "QUJDREVGR0g=".to_owned(),
                ..Default::default()
            }),
            annotations: None,
            meta: None,
            extra: Map::new(),
        }),
    ]);

    let converted = to_llm_content(&result);
    assert_eq!(converted.len(), 4, "user-only block filtered out");
    assert_eq!(converted[0], LlmContent::text("Assistant visible text"));
    let LlmContent::Text { text: link_text } = &converted[1] else {
        panic!("expected text for resource_link");
    };
    assert!(link_text.contains("Design Spec (spec.md)"), "{link_text}");
    assert!(link_text.contains("file:///spec.md"), "{link_text}");
    assert!(link_text.contains("text/markdown"), "{link_text}");
    assert!(link_text.contains("2.0 KiB"), "{link_text}");
    assert!(link_text.contains("priority 0.7"), "{link_text}");
    assert!(
        link_text.contains("Architecture overview for Kiana MCP"),
        "{link_text}"
    );

    // Rich options include decoded byte sizes on audio & binary embedded resources.
    let rich = to_llm_content_with_options(&result, &ToLlmContentOptions::default());
    assert_eq!(rich[2], LlmContent::text("[audio audio/wav (4 B) omitted]"));
    assert_eq!(
        rich[3],
        LlmContent::text("[binary resource file:///report.pdf (application/pdf, 8 B) omitted]")
    );

    // Annotated conversion retains typed ContentAnnotations losslessly.
    let annotated = to_annotated_llm_content(&result, &ToLlmContentOptions::default());
    assert_eq!(annotated.len(), 4);
    assert_eq!(
        annotated[0].annotations.as_ref().and_then(|a| a.priority),
        Some(0.8)
    );
    assert_eq!(
        annotated[1]
            .annotations
            .as_ref()
            .and_then(|a| a.last_modified.as_deref()),
        Some("2026-05-01")
    );
}

// ---------------------------------------------------------------------------
// MCP-PM-08: 404 Session Expiry Auto-Recovery & Tiered Timeouts (Loopback TCP)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn client_recovers_from_404_session_expiry_over_loopback_tcp() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let url = format!("http://{addr}/mcp");

    let session_counter = Arc::new(AtomicUsize::new(0));
    let tool_calls = Arc::new(AtomicUsize::new(0));
    let sc = Arc::clone(&session_counter);
    let tc = Arc::clone(&tool_calls);

    let server = tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            let sc = Arc::clone(&sc);
            let tc = Arc::clone(&tc);
            tokio::spawn(async move {
                let (read_half, mut write_half) = socket.into_split();
                let mut reader = BufReader::new(read_half);
                let Some(request) = read_http_request(&mut reader).await else {
                    return;
                };
                if request.method == "GET" {
                    write_http_response(&mut write_half, 405, "Method Not Allowed", &[], b"").await;
                    return;
                }
                if request.method == "DELETE" {
                    write_http_response(&mut write_half, 204, "No Content", &[], b"").await;
                    return;
                }
                let msg: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
                match msg.get("method").and_then(Value::as_str) {
                    Some("initialize") => {
                        let gen_id = sc.fetch_add(1, Ordering::SeqCst) + 1;
                        let sid = format!("session-{gen_id}");
                        let body = json!({
                            "jsonrpc": "2.0",
                            "id": msg["id"],
                            "result": {
                                "protocolVersion": LATEST_PROTOCOL_VERSION,
                                "capabilities": {"tools": {}},
                                "serverInfo": {"name": "session-server", "version": "1.0"}
                            }
                        })
                        .to_string();
                        write_http_response(
                            &mut write_half,
                            200,
                            "OK",
                            &[
                                ("content-type", "application/json"),
                                ("mcp-session-id", sid.as_str()),
                            ],
                            body.as_bytes(),
                        )
                        .await;
                    }
                    Some("notifications/initialized") => {
                        write_http_response(&mut write_half, 202, "Accepted", &[], b"").await;
                    }
                    Some("tools/list") => {
                        if request.header("mcp-session-id") == Some("session-1") {
                            write_http_response(
                                &mut write_half,
                                404,
                                "Not Found",
                                &[],
                                b"session expired",
                            )
                            .await;
                            return;
                        }
                        let body = json!({
                            "jsonrpc": "2.0",
                            "id": msg["id"],
                            "result": {"tools": [{"name": "ping_tool", "inputSchema": {"type": "object"}}]}
                        })
                        .to_string();
                        write_http_response(
                            &mut write_half,
                            200,
                            "OK",
                            &[("content-type", "application/json")],
                            body.as_bytes(),
                        )
                        .await;
                    }
                    Some("tools/call") => {
                        if request.header("mcp-session-id") == Some("session-2") {
                            write_http_response(
                                &mut write_half,
                                404,
                                "Not Found",
                                &[],
                                b"session-2 expired",
                            )
                            .await;
                            return;
                        }
                        tc.fetch_add(1, Ordering::SeqCst);
                        let body = json!({
                            "jsonrpc": "2.0",
                            "id": msg["id"],
                            "result": {"content": [{"type": "text", "text": "executed"}]}
                        })
                        .to_string();
                        write_http_response(
                            &mut write_half,
                            200,
                            "OK",
                            &[("content-type", "application/json")],
                            body.as_bytes(),
                        )
                        .await;
                    }
                    _ => {
                        write_http_response(&mut write_half, 200, "OK", &[], b"{}").await;
                    }
                }
            });
        }
    });

    let transport = Arc::new(
        StreamableHttpTransport::new(StreamableHttpTransportOptions {
            url,
            ..StreamableHttpTransportOptions::default()
        })
        .expect("transport"),
    );
    let client = McpClient::new(McpClientOptions::default());
    client.connect(transport).await.expect("connect");
    assert_eq!(
        client
            .diagnostics()
            .transport
            .and_then(|t| t.session_id)
            .as_deref(),
        Some("session-1")
    );

    // Concurrent requests share one recovery and both obtain an answer from session-2.
    let request_options = McpRequestOptions::new();
    let (first, second) = tokio::try_join!(
        client.list_tools(&request_options),
        client.list_tools(&request_options),
    )
    .expect("transparent recovery on concurrent tools/list");
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert_eq!(session_counter.load(Ordering::SeqCst), 2);
    assert_eq!(client.diagnostics().reconnect_count, 1);
    assert_eq!(
        client
            .diagnostics()
            .transport
            .and_then(|t| t.session_id)
            .as_deref(),
        Some("session-2")
    );

    // Non-replayable request (`tools/call`) fails without blindly replaying, while recovering
    // the session in the background so the retry succeeds on session-3.
    let err = client
        .call_tool("ping_tool", None, &McpRequestOptions::new())
        .await
        .expect_err("non-replayable tools/call must not silently replay");
    assert!(err.is_session_expired());
    assert_eq!(tool_calls.load(Ordering::SeqCst), 0);

    let call_result = client
        .call_tool("ping_tool", None, &McpRequestOptions::new())
        .await
        .expect("retry after background recovery succeeds");
    assert_eq!(
        to_llm_content(&call_result),
        vec![LlmContent::text("executed")]
    );
    assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
    assert_eq!(client.diagnostics().reconnect_count, 2);

    client.close().await.expect("close");
    server.abort();
}

#[tokio::test]
async fn client_circuit_breaker_closes_on_persistent_get_404_over_loopback_tcp() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let url = format!("http://{addr}/mcp");
    let inits = Arc::new(AtomicUsize::new(0));
    let inits_clone = Arc::clone(&inits);

    let server = tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                break;
            };
            let inits_clone = Arc::clone(&inits_clone);
            tokio::spawn(async move {
                let (read_half, mut write_half) = socket.into_split();
                let mut reader = BufReader::new(read_half);
                let Some(request) = read_http_request(&mut reader).await else {
                    return;
                };
                if request.method == "GET" {
                    write_http_response(&mut write_half, 404, "Not Found", &[], b"gone").await;
                    return;
                }
                if request.method == "DELETE" {
                    write_http_response(&mut write_half, 204, "No Content", &[], b"").await;
                    return;
                }
                let msg: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
                match msg.get("method").and_then(Value::as_str) {
                    Some("initialize") => {
                        inits_clone.fetch_add(1, Ordering::SeqCst);
                        let body = json!({
                            "jsonrpc": "2.0",
                            "id": msg["id"],
                            "result": {
                                "protocolVersion": LATEST_PROTOCOL_VERSION,
                                "capabilities": {},
                                "serverInfo": {"name": "broken-get-404", "version": "1.0"}
                            }
                        })
                        .to_string();
                        write_http_response(
                            &mut write_half,
                            200,
                            "OK",
                            &[
                                ("content-type", "application/json"),
                                ("mcp-session-id", "always-broken"),
                            ],
                            body.as_bytes(),
                        )
                        .await;
                    }
                    Some("notifications/initialized") => {
                        write_http_response(&mut write_half, 202, "Accepted", &[], b"").await;
                    }
                    _ => {}
                }
            });
        }
    });

    let client = McpClient::new(McpClientOptions::default());
    let (close_tx, close_rx) = oneshot::channel();
    let close_tx = Arc::new(Mutex::new(Some(close_tx)));
    let _close_sub = client.on_close(Arc::new(move || {
        if let Some(tx) = close_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        Ok(())
    }));
    let transport = Arc::new(
        StreamableHttpTransport::new(StreamableHttpTransportOptions {
            url,
            ..StreamableHttpTransportOptions::default()
        })
        .expect("transport"),
    );
    client.connect(transport).await.expect("connect");

    tokio::time::timeout(Duration::from_secs(3), close_rx)
        .await
        .expect("circuit breaker must close client on persistent GET 404")
        .expect("close signal");
    assert_eq!(client.connection_state(), ConnectionState::Closed);
    // Initial handshake + at most 1 recovery attempt before circuit breaker closes.
    assert_eq!(inits.load(Ordering::SeqCst), 2);
    server.abort();
}

#[tokio::test(start_paused = true)]
async fn client_applies_independent_connect_request_and_tool_call_timeouts() {
    let (client_transport, server_transport) = create_in_memory_transport_pair().into_parts();
    let client_transport = Arc::new(client_transport);
    let server_transport = Arc::new(server_transport);
    let peer = Arc::clone(&server_transport);
    let _sub = server_transport.on_message(move |message: &Value| {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return Ok(());
        };
        let Some(id) = message.get("id").cloned() else {
            return Ok(());
        };
        let peer = Arc::clone(&peer);
        let method = method.to_owned();
        tokio::spawn(async move {
            match method.as_str() {
                "initialize" => {
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    let _ = peer
                        .send(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "protocolVersion": LATEST_PROTOCOL_VERSION,
                                "capabilities": {"tools": {}},
                                "serverInfo": {"name": "tiered", "version": "1.0"}
                            }
                        }))
                        .await;
                }
                "ping" => {
                    tokio::time::sleep(Duration::from_millis(45)).await;
                    let _ = peer
                        .send(json!({"jsonrpc": "2.0", "id": id, "result": {}}))
                        .await;
                }
                "tools/call" | "tasks/result" => {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    let _ = peer
                        .send(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {"content": [{"type": "text", "text": "slow-ok"}]}
                        }))
                        .await;
                }
                _ => {}
            }
        });
        Ok(())
    });
    server_transport.start().await.expect("start");

    let client = McpClient::new(
        McpClientOptions::default()
            .with_connect_timeout(Duration::from_millis(150))
            .with_request_timeout(Duration::from_millis(25))
            .with_tool_call_timeout(Duration::from_millis(250)),
    );
    // 80ms initialize succeeds under 150ms connect timeout even though request timeout is 25ms.
    client
        .connect(client_transport as Arc<dyn McpTransport>)
        .await
        .expect("connect within connect_timeout");

    // 45ms ping times out under 25ms request timeout.
    let ping_err = client
        .ping(&McpRequestOptions::new())
        .await
        .expect_err("ping must time out under 25ms request timeout");
    assert_eq!(ping_err.name(), "McpTimeoutError");
    assert!(ping_err.message().contains("\"ping\""));

    // 120ms tools/call succeeds under 250ms tool_call_timeout even though request timeout is 25ms.
    let call_res = client
        .call_tool("slow_sql", None, &McpRequestOptions::new())
        .await
        .expect("tools/call succeeds within tool_call_timeout");
    assert_eq!(to_llm_content(&call_res), vec![LlmContent::text("slow-ok")]);
    let task_result = client
        .get_tool_task_result("slow-task", &McpRequestOptions::new())
        .await
        .expect("waiting for a task result uses the slow-tool timeout");
    assert_eq!(
        to_llm_content(&task_result),
        vec![LlmContent::text("slow-ok")]
    );
    client.close().await.expect("close");
}

// ---------------------------------------------------------------------------
// MCP-PM-10: SSH/Headless Manual Pasted Callback URL, roots/list_changed & Diagnostics
// ---------------------------------------------------------------------------

#[test]
fn manual_pasted_callback_url_validates_state_origin_and_redacts_secrets() {
    let expected_uri = "http://127.0.0.1:41234/callback";
    let secret_state = "state-secret-xyz";
    let secret_code = "auth-code-secret-999";

    // Valid paste wrapped in angle brackets and using localhost loopback equivalence
    let parsed = parse_pasted_callback_url(
        &format!(" <http://localhost:41234/callback?code={secret_code}&state={secret_state}&iss=https%3A%2F%2Fauth.example> "),
        expected_uri,
        secret_state,
    )
    .expect("valid loopback paste");
    assert_eq!(parsed.code, secret_code);
    assert_eq!(parsed.state, secret_state);
    assert_eq!(parsed.iss.as_deref(), Some("https://auth.example"));

    // Mismatched state never leaks state or code
    let bad_state = parse_pasted_callback_url(
        &format!("http://127.0.0.1:41234/callback?code={secret_code}&state=wrong-state"),
        expected_uri,
        secret_state,
    )
    .expect_err("mismatched state");
    assert!(!bad_state.message().contains(secret_code));
    assert!(!bad_state.message().contains(secret_state));
    assert!(!bad_state.message().contains("wrong-state"));

    // Wrong host/port/path rejected without leaking secrets
    for bad in [
        format!("http://evil.example:41234/callback?code={secret_code}&state={secret_state}"),
        format!("http://127.0.0.1:9999/callback?code={secret_code}&state={secret_state}"),
        format!("http://127.0.0.1:41234/other?code={secret_code}&state={secret_state}"),
        format!(
            "http://user:pass@127.0.0.1:41234/callback?code={secret_code}&state={secret_state}"
        ),
    ] {
        let err = parse_pasted_callback_url(&bad, expected_uri, secret_state)
            .expect_err("invalid redirect target");
        assert!(!err.message().contains(secret_code));
        assert!(!err.message().contains("pass"));
    }

    // Provider error surfaces cleanly
    let provider_err = parse_pasted_callback_url(
        &format!(
            "http://127.0.0.1:41234/callback?error=access_denied&error_description=User+cancelled&state={secret_state}"
        ),
        expected_uri,
        secret_state,
    )
    .expect_err("provider error");
    assert_eq!(provider_err.message(), "User cancelled");
}

#[tokio::test]
async fn callback_server_supports_dual_track_loopback_and_manual_paste_over_loopback_tcp() {
    let server = OAuthCallbackServer::listen(OAuthCallbackServerOptions::default())
        .await
        .expect("listen");
    let redirect = server.redirect_url().to_owned();

    // 1. submit_pasted_callback_url: invalid paste leaves pending callback alive; valid paste resolves it.
    let wait = server
        .wait_for_callback("state-submit", None)
        .expect("wait");
    assert!(
        server
            .submit_pasted_callback_url("state-submit", "not-a-url")
            .is_err()
    );
    let pasted = format!("{redirect}?code=manual-1&state=state-submit");
    let submitted = server
        .submit_pasted_callback_url("state-submit", &pasted)
        .expect("manual submit");
    assert_eq!(submitted.code, "manual-1");
    let resolved = wait.await.expect("wait resolved by manual submit");
    assert_eq!(resolved, submitted);

    // 2. wait_for_callback_or_pasted: manual paste wins the race against loopback listener.
    let (tx, rx) = oneshot::channel();
    let dual = server
        .wait_for_callback_or_pasted("state-dual", None, rx)
        .expect("dual wait");
    tx.send(format!("{redirect}?code=manual-2&state=state-dual"))
        .expect("send pasted");
    let winner = dual.await.expect("manual winner");
    assert_eq!(winner.code, "manual-2");
    assert_eq!(winner.state, "state-dual");

    server.close().await.expect("close");
}

#[tokio::test]
async fn client_dynamic_roots_list_changed_and_diagnostics_snapshot() {
    let roots = Arc::new(Mutex::new(vec![Root {
        uri: "file:///repo".to_owned(),
        name: Some("repo".to_owned()),
        extra: Map::new(),
    }]));
    let roots_clone = Arc::clone(&roots);
    let client = McpClient::new(McpClientOptions::default().with_roots(Roots::provider(
        move || {
            let roots = Arc::clone(&roots_clone);
            Box::pin(async move { roots.lock().unwrap().clone() })
        },
    )));
    let (release_tx, release_rx) = oneshot::channel::<()>();
    let release_rx = Arc::new(tokio::sync::Mutex::new(Some(release_rx)));
    let (server, recorded) = connect_in_memory_with_responder(&client, json!({}), move |msg| {
        if msg.get("method").and_then(Value::as_str) == Some("slow/op") {
            let _ = &release_rx;
        }
        None
    })
    .await;

    // Dynamic Roots::Provider advertises capabilities.roots.listChanged = true.
    let init = recorded
        .lock()
        .unwrap()
        .iter()
        .find(|m| m.get("method") == Some(&json!("initialize")))
        .cloned()
        .expect("initialize");
    assert_eq!(
        init["params"]["capabilities"]["roots"],
        json!({"listChanged": true})
    );

    // notify_roots_list_changed sends standard notification.
    client
        .notify_roots_list_changed()
        .await
        .expect("notify roots changed");
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(
        recorded
            .lock()
            .unwrap()
            .iter()
            .any(|m| m.get("method") == Some(&json!("notifications/roots/list_changed")))
    );

    // Diagnostics snapshot includes in-flight requests and server metadata.
    let inflight_fut = client.request("slow/op", None, &McpRequestOptions::new());
    let diag = client.diagnostics();
    assert_eq!(diag.connection_state, ConnectionState::Connected);
    assert_eq!(
        diag.protocol_version.as_deref(),
        Some(LATEST_PROTOCOL_VERSION)
    );
    assert_eq!(
        diag.server_info.as_ref().map(|info| info.name.as_str()),
        Some("modern-server")
    );
    assert_eq!(diag.in_flight.len(), 1);
    assert_eq!(diag.in_flight[0].method, "slow/op");
    let inflight_id = diag.in_flight[0].id.clone();

    let _ = release_tx.send(());
    server
        .send(json!({"jsonrpc": "2.0", "id": inflight_id, "result": {"ok": true}}))
        .await
        .expect("reply slow/op");
    let res = inflight_fut.await.expect("slow/op done");
    assert_eq!(res, json!({"ok": true}));
    assert!(client.diagnostics().in_flight.is_empty());

    // Keep unused BTreeMap import check clean via elicitation schema check.
    let _map: BTreeMap<String, String> = BTreeMap::new();
    let _ = ElicitationCapabilities::default();
    client.close().await.expect("close");
}
