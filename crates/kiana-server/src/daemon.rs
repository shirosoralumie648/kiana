//! Loopback HTTP and Unix socket transports for the local event feed and optional WP21 control.

mod body;
mod control;
mod desk;
pub use desk::{
    DeskClient, DeskExecutor, DispatchChoice, DispatchPolicy, DispatchReview, serve_personal_desk,
};
mod gateway;
mod security;
mod transport;
mod ui_bridge;
#[cfg(unix)]
mod unix;
mod work_http;
mod workspace_watch;

use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::BodyExt;
use http_body_util::Full;
use http_body_util::combinators::UnsyncBoxBody;
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response, StatusCode};
use kiana_session_core::work_protocol::hello::ClientPurpose;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::event_feed::{EventChannel, EventFeed, HEARTBEAT_INTERVAL_SECS};
use crate::v3_control::LiveAdapter;
use crate::v3_control::traits::{Clock, SystemClock};

use control::ControlPlane;
use security::{Admission, Endpoint, RateSource, one_header};
use transport::Transport;

pub use control::DaemonControlOptions;
#[cfg(unix)]
pub use unix::bind_daemon_unix;

/// Local daemon settings. The server has no direct TLS listener and only binds loopback TCP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonConfig {
    /// Default size of the latest durable events page.
    pub latest_page_limit: usize,
    /// Shared heartbeat interval for event feed connections.
    pub heartbeat_interval: Duration,
    /// Compatibility setting retained for callers. Event subscribers are notified on publication.
    pub poll_interval: Duration,
    /// Address used by TCP binding helpers.
    pub bind_addr: SocketAddr,
    /// Optional bearer credential for the event feed. Browser clients can exchange it for a
    /// single-use 30-second ticket at `POST /events/ticket`.
    pub auth_token: Option<String>,
    /// Exact HTTP Origin values allowed in addition to the bound server's own origin.
    pub allowed_origins: Vec<String>,
    /// Maximum concurrent HTTP and upgraded WebSocket connections.
    pub max_connections: usize,
    /// Maximum time to receive a complete HTTP/1 request header.
    pub header_timeout: Duration,
    /// Maximum time to read a complete request body.
    pub body_timeout: Duration,
    /// Maximum requests per minute from one source address or local Unix socket.
    pub requests_per_source_per_minute: u32,
    /// Maximum authenticated control requests per client per minute.
    pub requests_per_client_per_minute: u32,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            latest_page_limit: 200,
            heartbeat_interval: Duration::from_secs(HEARTBEAT_INTERVAL_SECS),
            poll_interval: Duration::ZERO,
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            auth_token: None,
            allowed_origins: vec!["tauri://localhost".into(), "https://tauri.localhost".into()],
            max_connections: 128,
            header_timeout: Duration::from_secs(5),
            body_timeout: Duration::from_secs(10),
            requests_per_source_per_minute: 600,
            requests_per_client_per_minute: 240,
        }
    }
}

type ServerBody = UnsyncBoxBody<Bytes, Infallible>;
type DaemonTask = JoinHandle<io::Result<()>>;

fn full_body(bytes: impl Into<Bytes>) -> ServerBody {
    Full::new(bytes.into())
        .map_err(|never| match never {})
        .boxed_unsync()
}

fn text_response(status: StatusCode, body: impl Into<Bytes>) -> Response<ServerBody> {
    Response::builder()
        .status(status)
        .header("content-type", "text/plain; charset=utf-8")
        .body(full_body(body))
        .expect("static response")
}

fn json_response(value: &Value) -> Response<ServerBody> {
    let body = kiana_json::js_object::stringify(value).into_bytes();
    Response::builder()
        .header("content-type", "application/json")
        .body(full_body(body))
        .expect("json response")
}

/// Local event feed server with an opt-in control plane.
#[derive(Clone)]
pub struct DaemonServer {
    feed: EventFeed,
    config: Arc<DaemonConfig>,
    admission: Arc<Admission>,
    control: Option<Arc<ControlPlane>>,
    shutdown: CancellationToken,
}

impl DaemonServer {
    /// Create a server that exposes only the event feed and health endpoints.
    pub fn new(feed: EventFeed, config: DaemonConfig) -> Self {
        Self {
            feed,
            config: Arc::new(config),
            admission: Arc::new(Admission::default()),
            control: None,
            shutdown: CancellationToken::new(),
        }
    }

    /// Enable standalone control protocol and pairing with an injectable clock.
    /// Requests requiring a live session are unavailable.
    pub fn with_control_options(
        mut self,
        options: DaemonControlOptions,
        clock: Arc<dyn Clock + Send + Sync>,
    ) -> Self {
        self.control = Some(Arc::new(ControlPlane::offline(
            options,
            clock,
            self.shutdown.child_token(),
        )));
        self
    }

    /// Enable a live control plane on the enclosing Tokio `LocalSet` when explicitly requested.
    pub fn with_live_control(
        mut self,
        options: DaemonControlOptions,
        clock: Arc<dyn Clock + Send + Sync>,
        adapter: LiveAdapter,
    ) -> Self {
        self.control = options.enabled().then(|| {
            Arc::new(ControlPlane::live(
                options,
                clock,
                adapter,
                self.shutdown.child_token(),
            ))
        });
        self
    }

    pub(crate) fn register_local_client(&self, purpose: ClientPurpose) -> String {
        self.control
            .as_ref()
            .expect("local clients require the control plane")
            .register_local_client(purpose)
    }

    /// Read the current pairing code if the control plane is enabled and the code has not expired.
    pub fn pairing_code(&self) -> Option<String> {
        self.control.as_ref()?.pairing_code()
    }

    /// Generate a replacement code for a local operator when pairing is enabled.
    pub fn renew_pairing_code(&self) -> Option<String> {
        self.control
            .as_ref()
            .map(|control| control.renew_pairing_code())
    }

    async fn handle(
        &self,
        request: Request<Incoming>,
        transport: Transport,
        cancel: CancellationToken,
    ) -> Response<ServerBody> {
        if !transport.endpoint.valid_host(&request) {
            return text_response(StatusCode::FORBIDDEN, "invalid host");
        }
        let path = request.uri().path();
        let is_control = matches!(path, "/pair" | "/rpc") && self.control.is_some();
        let origin = match security::allow_origin(
            &request,
            transport.endpoint,
            &self.config.allowed_origins,
        ) {
            Ok(origin) => origin,
            Err(()) if is_control => return control::token_invalid(),
            Err(()) => return text_response(StatusCode::FORBIDDEN, "invalid origin"),
        };
        let response = if !self
            .admission
            .allow_source(transport.source, self.config.requests_per_source_per_minute)
        {
            text_response(StatusCode::TOO_MANY_REQUESTS, "too many requests")
        } else if request.method() == Method::OPTIONS {
            security::preflight(&request, origin.as_ref(), is_control)
        } else {
            self.route(request, transport, cancel).await
        };
        security::with_cors(response, origin)
    }

    async fn route(
        &self,
        request: Request<Incoming>,
        transport: Transport,
        cancel: CancellationToken,
    ) -> Response<ServerBody> {
        let path = request.uri().path();
        if request.method() == Method::POST {
            let port = transport.endpoint.port();
            return match (path, self.control.as_deref()) {
                ("/pair", Some(control)) => {
                    if !request.headers().contains_key("origin") {
                        return control::token_invalid();
                    }
                    control
                        .pair(request, port, cancel, self.config.body_timeout)
                        .await
                }
                ("/rpc", Some(control)) => {
                    if !request.headers().contains_key("origin") {
                        return control::token_invalid();
                    }
                    control
                        .rpc(
                            request,
                            port,
                            cancel,
                            self.config.body_timeout,
                            self.config.requests_per_client_per_minute,
                        )
                        .await
                }
                ("/events/ticket", _) => self.issue_ticket(request, &transport, cancel).await,
                _ => text_response(StatusCode::NOT_FOUND, "not found"),
            };
        }
        if request.method() != Method::GET {
            return text_response(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
        }
        if path == "/healthz" {
            return text_response(StatusCode::OK, "ok");
        }
        if !self.authorized_event_request(&request, &transport) {
            return text_response(StatusCode::UNAUTHORIZED, "unauthorized");
        }
        match path {
            "/events/latest" => self.latest_page(&request),
            "/events" if transport::is_websocket_upgrade(&request) => {
                self.handle_websocket(request, transport)
            }
            "/events" => self.handle_sse(&request),
            _ => text_response(StatusCode::NOT_FOUND, "not found"),
        }
    }

    fn latest_page(&self, request: &Request<Incoming>) -> Response<ServerBody> {
        let limit = query_param(request.uri().query(), "limit")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(self.config.latest_page_limit)
            .clamp(1, 10_000);
        let page = self.feed.latest_page(limit);
        let events: Vec<Value> = page
            .events
            .iter()
            .filter_map(|event| serde_json::from_str(event.json()).ok())
            .collect();
        control::json_status(
            StatusCode::OK,
            &json!({
                "events": events,
                "since": page.since,
                "has_more": page.has_more,
            }),
        )
    }

    fn authorized_event_request(&self, request: &Request<Incoming>, transport: &Transport) -> bool {
        let query = request.uri().query();
        if has_query_param(query, "token") {
            return false;
        }
        if has_query_param(query, "ticket") {
            return request.uri().path() == "/events"
                && query_param(query, "ticket").is_some_and(|ticket| {
                    self.admission.consume_ticket(
                        &ticket,
                        transport.source,
                        transport.endpoint.ticket_origin(request),
                    )
                });
        }
        self.authorized_bearer(request)
    }

    fn authorized_bearer(&self, request: &Request<Incoming>) -> bool {
        let Some(expected) = self.config.auth_token.as_deref() else {
            return true;
        };
        !expected.is_empty()
            && one_header(request, "authorization")
                .and_then(|header| {
                    let (scheme, token) = header.split_once(' ')?;
                    scheme.eq_ignore_ascii_case("bearer").then_some(token)
                })
                .is_some_and(|token| constant_time_eq(token, expected))
    }

    async fn issue_ticket(
        &self,
        request: Request<Incoming>,
        transport: &Transport,
        cancel: CancellationToken,
    ) -> Response<ServerBody> {
        if has_query_param(request.uri().query(), "token") || !self.authorized_bearer(&request) {
            return text_response(StatusCode::UNAUTHORIZED, "unauthorized");
        }
        let origin = transport
            .endpoint
            .ticket_origin(&request)
            .map(str::to_owned);
        match body::read_rpc_body(request.into_body(), &cancel, self.config.body_timeout).await {
            Ok(body) if body.is_empty() => {}
            Ok(_) => return text_response(StatusCode::BAD_REQUEST, "expected empty body"),
            Err(response) => return *response,
        }
        let Some(ticket) = self.admission.issue_ticket(transport.source, origin) else {
            return text_response(
                StatusCode::TOO_MANY_REQUESTS,
                "too many outstanding tickets",
            );
        };
        control::json_status(
            StatusCode::OK,
            &json!({"ticket": ticket, "expires_in_seconds": security::TICKET_TTL.as_secs()}),
        )
    }

    fn print_pairing_code(&self) {
        if let Some(code) = self.pairing_code() {
            crate::logging::stderr_line(format_args!(
                "Daemon pairing code (valid for 60 seconds): {code}"
            ));
        }
    }
}

/// Bind and spawn an event-feed daemon on `config.bind_addr`.
pub async fn bind_daemon(
    feed: EventFeed,
    config: DaemonConfig,
) -> io::Result<(SocketAddr, DaemonTask)> {
    let listener = bind_tcp(config.bind_addr).await?;
    let address = listener.local_addr()?;
    let server = DaemonServer::new(feed, config);
    Ok((address, tokio::spawn(server.serve(listener))))
}

/// Bind an event-feed daemon and optionally run live control on the enclosing Tokio `LocalSet`.
/// The returned task owns the listener until completion or abortion.
pub async fn bind_daemon_with_control(
    feed: EventFeed,
    config: DaemonConfig,
    options: DaemonControlOptions,
    adapter: LiveAdapter,
) -> io::Result<(SocketAddr, DaemonTask)> {
    let listener = bind_tcp(config.bind_addr).await?;
    let address = listener.local_addr()?;
    let server =
        DaemonServer::new(feed, config).with_live_control(options, Arc::new(SystemClock), adapter);
    server.print_pairing_code();
    Ok((address, tokio::spawn(server.serve(listener))))
}

async fn bind_tcp(address: SocketAddr) -> io::Result<TcpListener> {
    security::require_loopback(address)?;
    TcpListener::bind(address).await
}

/// Start an event-feed daemon on a pre-bound loopback listener.
pub async fn serve_daemon(
    feed: EventFeed,
    listener: TcpListener,
    config: DaemonConfig,
) -> io::Result<()> {
    DaemonServer::new(feed, config).serve(listener).await
}

impl DaemonServer {
    /// Drive one loopback HTTP connection for tests.
    #[doc(hidden)]
    pub async fn serve_test_connection(&self, stream: TcpStream) -> Result<(), hyper::Error> {
        let address = stream.local_addr().unwrap_or(self.config.bind_addr);
        let source = stream.peer_addr().unwrap_or(address).ip();
        self.serve_connection(
            stream,
            Transport::untracked(Endpoint::Tcp(address), RateSource::Tcp(source)),
        )
        .await
    }

    /// Drive the same HTTP/1 transport over an injected connection for tests.
    #[doc(hidden)]
    pub async fn serve_test_connection_io<I>(
        &self,
        stream: I,
        address: SocketAddr,
    ) -> Result<(), hyper::Error>
    where
        I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        self.serve_connection(
            stream,
            Transport::untracked(Endpoint::Tcp(address), RateSource::Tcp(address.ip())),
        )
        .await
    }
}
/// 与长度无关的逐字节比较，避免 token 校验通过提前返回泄漏前缀。
pub(crate) fn constant_time_eq(provided: &str, expected: &str) -> bool {
    let provided = provided.as_bytes();
    let expected = expected.as_bytes();
    let mut diff = provided.len() ^ expected.len();
    for index in 0..provided.len().max(expected.len()) {
        let left = provided.get(index).copied().unwrap_or(0);
        let right = expected.get(index).copied().unwrap_or(0);
        diff |= usize::from(left ^ right);
    }
    diff == 0
}

fn has_query_param(query: Option<&str>, name: &str) -> bool {
    query_entries(query, name).next().is_some()
}

fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    let mut values = query_entries(query, name);
    let value = values.next()?;
    values.next().is_none().then(|| percent_decode(value))
}

fn query_entries<'a>(query: Option<&'a str>, name: &'a str) -> impl Iterator<Item = &'a str> {
    query
        .into_iter()
        .flat_map(|query| query.split('&'))
        .filter_map(move |pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (key == name || key.contains('%') && percent_decode(key) == name).then_some(value)
        })
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    None => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 把 `AgentSessionEvent` 映射为 daemon 事件时的通道建议：
/// 流式增量用 volatile，最终消息/工具终态/错误用 durable。
///
/// 事件名是 `AgentSessionEvent` 的 serde tag 值（如 `message_update`），不是以
/// `.delta`/`.update` 结尾的点号命名；按精确名字匹配，避免全部事件落进 durable。
pub fn channel_for_event_type(event_type: &str) -> EventChannel {
    match event_type {
        "message_update" | "tool_execution_update" | "bash_execution_update" => {
            EventChannel::Volatile
        }
        _ => EventChannel::Durable,
    }
}

/// 发布一个已经序列化为 JSON 的事件（避免调用方重复实现编码）。
pub fn publish_json(
    feed: &EventFeed,
    channel: EventChannel,
    event_type: &str,
    data: serde_json::Value,
) -> Result<Arc<crate::event_feed::FeedEvent>, crate::event_feed::FeedError> {
    feed.publish(channel, event_type, &data)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
fn assert_local_ide_event_contract(event: &serde_json::Value) {
    use kiana_ai::utils::validation::{check_json_schema, collect_json_schema_errors};
    let mut schema =
        kiana_json::parse_native(include_str!("../../../protocol/ide-local-v1.schema.json"))
            .unwrap();
    schema["$ref"] = serde_json::json!("#/$defs/LocalIdeAgentEvent");
    assert!(
        check_json_schema(&schema, event),
        "schema rejected {event}: {:?}",
        collect_json_schema_errors(&schema, event)
    );
}
