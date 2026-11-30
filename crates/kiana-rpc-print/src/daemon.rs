//! daemon / 多客户端事件服务：把 [`EventFeed`] 暴露成 SSE / WebSocket / REST。
//!
//! 这是 [`event_feed`] 的传输接线层：
//!
//! - `GET /events`（`Accept: text/event-stream` 或普通 GET）→ SSE；
//! - `GET /events` + `Upgrade: websocket` → WebSocket（每帧一条预编码 JSON）；
//! - `GET /events/latest?limit=N` → REST 最新一页 durable 事件，`since` 可直接作为
//!   WebSocket 的 `?since=` 续传游标；
//! - `GET /healthz` → `ok`。
//!
//! # 语义
//!
//! - 每条事件只编码一次（[`FeedEvent`] 已持有 JSON），SSE/WS 共用同一份字节。
//! - 每个连接一个 [`Subscription`]；队列满时 [`EventFeed::publish`] 只移除该订阅，
//!   不会阻塞其它连接或无限增长内存。
//! - `since` 早于 replay log 起点时，SSE 仍然只补可用事件；REST 响应里的
//!   `has_more`/`since` 让客户端可以重新拉取最新页。`SubscribeOutcome::gap` 的
//!   精确序号不在当前帧格式里暴露（见 `event_feed` 的测试），需要时调用方应直接使用
//!   [`EventFeed::subscribe`]。
//! - 新连接第一条事件固定是 `server.connected`（由 `subscribe` 入队）；心跳由
//!   [`DaemonConfig::heartbeat_interval`] 控制，默认 15s。
//!
//! # 默认只监听 loopback
//!
//! [`DaemonConfig::bind_addr`] 默认 `127.0.0.1:0`。daemon 没有内建鉴权，跨主机
//! 暴露必须由调用方在前面加认证/反代；本模块不读取任何凭据。

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::{FutureExt, SinkExt, StreamExt};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::header::{CONNECTION, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_KEY, UPGRADE};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode, Uri};
use hyper_util::rt::TokioIo;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_util::sync::CancellationToken;

use kiana_session_core::work_protocol::{
    TRANSPORT_VERSION,
    errors::{ErrorCode, ProtocolError},
    framing::MAX_LINE_BYTES,
    hello::{Capability, ClientIdentity, ClientPurpose, Limits},
};
use serde_json::{Value, json};

use crate::event_feed::{EventChannel, EventFeed, HEARTBEAT_INTERVAL_SECS, Subscription};
use crate::v3_control::dispatcher::{display_frame, error_frame};
use crate::v3_control::traits::{Clock, SystemClock, wire_error};
use crate::v3_control::{Connection, LiveAdapter, V3Dispatcher};

/// daemon 配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonConfig {
    /// REST 最新页默认条数。
    pub latest_page_limit: usize,
    /// 心跳间隔。
    pub heartbeat_interval: Duration,
    /// 订阅队列轮询间隔（SSE/WS 写出节奏）。
    pub poll_interval: Duration,
    /// `bind_daemon` 使用的监听地址。
    pub bind_addr: SocketAddr,
    /// 可选的 bearer token。
    ///
    /// `Some` 时 `/events` 与 `/events/latest` 必须携带
    /// `Authorization: Bearer <token>`；浏览器 `EventSource`/`WebSocket` 无法设置
    /// 请求头，也可以用 `?token=<token>`。`/healthz` 保持免鉴权（供进程健康检查）。
    /// `None` 时不校验——调用方仍应只绑定 loopback。
    pub auth_token: Option<String>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            latest_page_limit: 200,
            heartbeat_interval: Duration::from_secs(HEARTBEAT_INTERVAL_SECS),
            poll_interval: Duration::from_millis(50),
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            auth_token: None,
        }
    }
}

type ServerBody = UnsyncBoxBody<Bytes, Infallible>;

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

fn json_response(value: &serde_json::Value) -> Response<ServerBody> {
    // 协议 JSON 走 kiana-json（JS 数字/键序/转义语义），与 SSE/WS 帧保持同一编码器。
    let body = kiana_json::js_object::stringify(value).into_bytes();
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(full_body(body))
        .expect("json response")
}

/// daemon 服务器。
#[derive(Clone)]
pub struct DaemonServer {
    feed: EventFeed,
    config: Arc<DaemonConfig>,
    control: Arc<ControlPlane>,
}

impl DaemonServer {
    /// 新建。
    pub fn new(feed: EventFeed, config: DaemonConfig) -> Self {
        Self {
            feed,
            config: Arc::new(config),
            control: Arc::new(ControlPlane::new(
                DaemonControlOptions::default(),
                Arc::new(SystemClock),
                None,
            )),
        }
    }

    /// Configure pairing with an injectable clock. The default service grants read access.
    pub fn with_control_options(
        mut self,
        options: DaemonControlOptions,
        clock: Arc<dyn Clock + Send + Sync>,
    ) -> Self {
        self.control = Arc::new(ControlPlane::new(options, clock, None));
        self
    }

    /// Run domain operations on the enclosing LocalSet while HTTP connections stay Send.
    pub fn with_live_control(
        mut self,
        options: DaemonControlOptions,
        clock: Arc<dyn Clock + Send + Sync>,
        adapter: LiveAdapter,
    ) -> Self {
        let (sender, mut receiver) = mpsc::channel::<ControlRequest>(64);
        let dispatcher = V3Dispatcher::with_clock(adapter, Arc::clone(&clock), Limits::default());
        tokio::task::spawn_local(async move {
            while let Some(request) = receiver.recv().await {
                let frame = dispatcher
                    .dispatch(&request.client, request.frame, &request.cancel)
                    .await;
                let _ = request.response.send(frame);
            }
        });
        self.control = Arc::new(ControlPlane::new(options, clock, Some(sender)));
        self
    }

    // 为本地受信任的调用方签发独立的控制凭据。
    pub(crate) fn register_local_client(&self, purpose: ClientPurpose) -> String {
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let client_id = uuid::Uuid::new_v4().simple().to_string();
        let connection = Arc::new(Connection::new(
            ClientIdentity {
                client_id: client_id.clone(),
                principal_id: "local".into(),
                tenant_id: None,
                purpose,
                expires_at_ms: Some(self.control.clock.now_ms().saturating_add(TOKEN_TTL_MS)),
            },
            vec![Capability::Read, Capability::Control],
            false,
            CancellationToken::new(),
        ));
        self.control.state.lock().unwrap().clients.insert(
            client_id,
            PairedClient {
                cookie: uuid::Uuid::new_v4().simple().to_string(),
                bearer: Some(token.clone()),
                connection,
                hello_attempts: VecDeque::new(),
            },
        );
        token
    }

    /// A local operator can read the code until it is used or expires.
    pub fn pairing_code(&self) -> Option<String> {
        let state = self.control.state.lock().unwrap();
        state
            .code
            .as_ref()
            .filter(|(_, expires)| self.control.clock.now_ms() < *expires)
            .map(|(code, _)| code.clone())
    }

    /// Mint a replacement code for local presentation.
    pub fn renew_pairing_code(&self) -> String {
        let code = uuid::Uuid::new_v4().simple().to_string();
        self.control.state.lock().unwrap().code = Some((
            code.clone(),
            self.control.clock.now_ms().saturating_add(PAIR_TTL_MS),
        ));
        code
    }

    /// 在已绑定的 listener 上服务，直到 listener 被关闭/任务被取消。
    pub async fn serve(self, listener: TcpListener) -> std::io::Result<()> {
        let address = listener.local_addr()?;
        require_loopback(address)?;
        let cancellation = CancellationToken::new();
        let _cancel_connections = cancellation.clone().drop_guard();
        loop {
            let (stream, _peer) = listener.accept().await?;
            let server = self.clone();
            let cancellation = cancellation.child_token();
            tokio::spawn(async move {
                let _ = server.serve_connection(stream, address, cancellation).await;
            });
        }
    }

    async fn serve_connection(
        &self,
        stream: TcpStream,
        address: SocketAddr,
        cancellation: CancellationToken,
    ) -> Result<(), hyper::Error> {
        let server = self.clone();
        let _cancel_requests = cancellation.clone().drop_guard();
        let requests = cancellation.clone();
        let service = service_fn(move |request| {
            let server = server.clone();
            let token = requests.child_token();
            async move { Ok::<_, Infallible>(server.handle(request, address, token).await) }
        });
        let http = hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(stream), service)
            .with_upgrades();
        tokio::select! {
            biased;
            () = cancellation.cancelled() => Ok(()),
            result = http => result,
        }
    }

    async fn handle(
        &self,
        request: Request<Incoming>,
        address: SocketAddr,
        cancel: CancellationToken,
    ) -> Response<ServerBody> {
        if request.method() == Method::POST {
            match request.uri().path() {
                "/pair" => return self.control.pair(request, address, cancel).await,
                "/rpc" => return self.control.rpc(request, address, cancel).await,
                _ => {}
            }
        }
        if request.method() != Method::GET {
            return text_response(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
        }
        let path = request.uri().path();
        // `/healthz` 有意免鉴权：进程管理器只需要知道进程是否还在。
        if path != "/healthz" && !self.authorized(&request) {
            return text_response(StatusCode::UNAUTHORIZED, "unauthorized");
        }
        match path {
            "/healthz" => text_response(StatusCode::OK, "ok"),
            "/events/latest" => {
                let limit = query_param(request.uri().query(), "limit")
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(self.config.latest_page_limit)
                    .clamp(1, 10_000);
                let page = self.feed.latest_page(limit);
                let events: Vec<serde_json::Value> = page
                    .events
                    .iter()
                    .filter_map(|event| serde_json::from_str(event.json()).ok())
                    .collect();
                json_response(&serde_json::json!({
                    "events": events,
                    "since": page.since,
                    "has_more": page.has_more,
                }))
            }
            "/events" => {
                if is_websocket_upgrade(&request) {
                    self.handle_websocket(request).await
                } else {
                    self.handle_sse(request)
                }
            }
            _ => text_response(StatusCode::NOT_FOUND, "not found"),
        }
    }

    /// 校验 bearer token（请求头优先，其次 `?token=`）。
    fn authorized(&self, request: &Request<Incoming>) -> bool {
        let Some(expected) = self.config.auth_token.as_deref() else {
            return true;
        };
        if let Some(header) = request
            .headers()
            .get("authorization")
            .and_then(|value| value.to_str().ok())
        {
            let header = header.trim();
            if let Some(token) = header
                .strip_prefix("Bearer ")
                .or_else(|| header.strip_prefix("bearer "))
            {
                return constant_time_eq(token.trim(), expected);
            }
        }
        query_param(request.uri().query(), "token")
            .is_some_and(|token| constant_time_eq(&token, expected))
    }

    fn handle_sse(&self, request: Request<Incoming>) -> Response<ServerBody> {
        let since =
            query_param(request.uri().query(), "since").and_then(|value| value.parse().ok());
        let outcome = self.feed.subscribe(since);
        let subscription = outcome.subscription;
        let feed = self.feed.clone();
        let poll_interval = self.config.poll_interval;
        let heartbeat_interval = self.config.heartbeat_interval;

        let stream = futures::stream::unfold(
            (
                subscription,
                feed,
                std::time::Instant::now(),
                poll_interval,
                heartbeat_interval,
            ),
            |(subscription, feed, mut last_heartbeat, poll_interval, heartbeat_interval)| async move {
                loop {
                    if let Some(event) = subscription.try_recv() {
                        let frame = Frame::data(Bytes::from(event.to_sse_frame()));
                        return Some((
                            Ok::<_, Infallible>(frame),
                            (
                                subscription,
                                feed,
                                last_heartbeat,
                                poll_interval,
                                heartbeat_interval,
                            ),
                        ));
                    }
                    if subscription.is_failed() {
                        return None;
                    }
                    tokio::time::sleep(poll_interval).await;
                    let now = std::time::Instant::now();
                    if now.duration_since(last_heartbeat) >= heartbeat_interval {
                        let _ = feed.publish_heartbeat(now_unix_millis());
                        last_heartbeat = now;
                    }
                }
            },
        );

        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .header("cache-control", "no-cache")
            .header("connection", "keep-alive")
            .body(StreamBody::new(stream).boxed_unsync())
            .expect("sse response")
    }

    async fn handle_websocket(&self, mut request: Request<Incoming>) -> Response<ServerBody> {
        let key = request
            .headers()
            .get(SEC_WEBSOCKET_KEY)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let Some(key) = key else {
            return text_response(StatusCode::BAD_REQUEST, "missing Sec-WebSocket-Key");
        };
        let accept = derive_accept_key(key.as_bytes());
        let since =
            query_param(request.uri().query(), "since").and_then(|value| value.parse().ok());
        let outcome = self.feed.subscribe(since);
        let subscription = outcome.subscription;
        let poll_interval = self.config.poll_interval;
        // 在返回 101 之前注册 upgrade；hyper 在响应写出后把它解析成 Upgraded。
        let upgrade = hyper::upgrade::on(&mut request);

        tokio::spawn(async move {
            let Ok(upgraded) = upgrade.await else {
                return;
            };
            let websocket =
                WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, None).await;
            forward_websocket(websocket, subscription, poll_interval).await;
        });

        Response::builder()
            .status(StatusCode::SWITCHING_PROTOCOLS)
            .header(CONNECTION, "upgrade")
            .header(UPGRADE, "websocket")
            .header(SEC_WEBSOCKET_ACCEPT, accept)
            .body(full_body(Bytes::new()))
            .expect("upgrade response")
    }
}

const PAIR_TTL_MS: u64 = 60_000;
const TOKEN_TTL_MS: u64 = 900_000;
const PAIR_ATTEMPTS: usize = 5;

/// Capability policy for the control endpoints. Legacy writes remain explicitly scoped.
#[derive(Clone, Copy, Debug, Default)]
pub struct DaemonControlOptions {
    pub serve_control: bool,
    pub serve_allow_writes: bool,
}

impl DaemonControlOptions {
    pub fn apply_flag(&mut self, flag: &str) -> bool {
        match flag {
            "--serve-control" => self.serve_control = true,
            "--serve-allow-writes" => self.serve_allow_writes = true,
            _ => return false,
        }
        true
    }
}

type ControlClock = Arc<dyn Clock + Send + Sync>;

struct ControlPlane {
    options: DaemonControlOptions,
    clock: ControlClock,
    state: Mutex<PairState>,
    dispatcher: V3Dispatcher<LiveAdapter, ControlClock>,
    gateway: Option<mpsc::Sender<ControlRequest>>,
}

struct ControlRequest {
    frame: Value,
    client: Arc<Connection>,
    cancel: CancellationToken,
    response: oneshot::Sender<Value>,
}

struct PairedClient {
    cookie: String,
    bearer: Option<String>,
    connection: Arc<Connection>,
    hello_attempts: VecDeque<u64>,
}

struct PairState {
    code: Option<(String, u64)>,
    attempts: VecDeque<u64>,
    clients: HashMap<String, PairedClient>,
}

impl ControlPlane {
    fn new(
        options: DaemonControlOptions,
        clock: ControlClock,
        gateway: Option<mpsc::Sender<ControlRequest>>,
    ) -> Self {
        let code = uuid::Uuid::new_v4().simple().to_string();
        let expiry = clock.now_ms().saturating_add(PAIR_TTL_MS);
        Self {
            options,
            dispatcher: V3Dispatcher::with_clock(
                LiveAdapter::dynamic(|| None),
                Arc::clone(&clock),
                Limits::default(),
            ),
            clock,
            state: Mutex::new(PairState {
                code: Some((code, expiry)),
                attempts: VecDeque::new(),
                clients: HashMap::new(),
            }),
            gateway,
        }
    }

    async fn pair(
        &self,
        request: Request<Incoming>,
        address: SocketAddr,
        cancel: CancellationToken,
    ) -> Response<ServerBody> {
        let _guard = cancel.clone().drop_guard();
        if !same_origin(&request, address) {
            return token_invalid();
        }
        let now = self.clock.now_ms();
        if !take_attempt(&mut self.state.lock().unwrap().attempts, now) {
            return rpc_error(StatusCode::TOO_MANY_REQUESTS, ErrorCode::RateLimited);
        }
        let body = match read_rpc_body(request.into_body(), &cancel).await {
            Ok(body) => body,
            Err(response) => return *response,
        };
        let body: Value = match serde_json::from_slice(&body) {
            Ok(body) => body,
            Err(_) => return rpc_error(StatusCode::BAD_REQUEST, ErrorCode::InvalidParams),
        };
        let Some(code) = body["code"].as_str() else {
            return rpc_error(StatusCode::BAD_REQUEST, ErrorCode::InvalidParams);
        };
        let mut state = self.state.lock().unwrap();
        let now = self.clock.now_ms();
        let valid = state
            .code
            .as_ref()
            .is_some_and(|(expected, expires)| constant_time_eq(code, expected) && now < *expires);
        if !valid || cancel.is_cancelled() {
            return token_invalid();
        }
        state.code = None;
        state.clients.retain(|_, client| {
            client
                .connection
                .expires_at_ms()
                .is_some_and(|expiry| now < expiry)
        });
        let client_id = uuid::Uuid::new_v4().simple().to_string();
        let cookie = uuid::Uuid::new_v4().simple().to_string();
        let expires_at_ms = now.saturating_add(TOKEN_TTL_MS);
        let legacy_write = self.options.serve_allow_writes && body["legacy"] == true;
        if legacy_write {
            eprintln!("daemon audit: deprecated --serve-allow-writes legacy_write=true");
        }
        let mut capabilities = vec![Capability::Read];
        if self.options.serve_control || legacy_write {
            capabilities.push(Capability::Control);
        }
        let connection = Arc::new(
            Connection::new(
                ClientIdentity {
                    client_id: client_id.clone(),
                    principal_id: "local".into(),
                    tenant_id: None,
                    purpose: ClientPurpose::DaemonRpc,
                    expires_at_ms: Some(expires_at_ms),
                },
                capabilities,
                legacy_write,
                CancellationToken::new(),
            )
            .restrict_control_to_legacy(legacy_write && !self.options.serve_control),
        );
        state.clients.insert(
            client_id.clone(),
            PairedClient {
                cookie: cookie.clone(),
                bearer: None,
                connection,
                hello_attempts: VecDeque::new(),
            },
        );
        let mut response = json_response(&json!({
            "v": TRANSPORT_VERSION, "id": "", "result": {"client_id": client_id, "expires_at_ms": expires_at_ms}
        }));
        set_session_cookie(&mut response, &cookie, address.port());
        response.headers_mut().insert(
            hyper::header::CACHE_CONTROL,
            hyper::header::HeaderValue::from_static("no-store"),
        );
        response
    }

    async fn rpc(
        &self,
        request: Request<Incoming>,
        address: SocketAddr,
        cancel: CancellationToken,
    ) -> Response<ServerBody> {
        let _guard = cancel.clone().drop_guard();
        if !same_origin(&request, address) {
            return token_invalid();
        }
        let client = {
            let state = self.state.lock().unwrap();
            let authorized = if request.headers().contains_key(hyper::header::AUTHORIZATION) {
                one_header(&request, "authorization")
                    .and_then(|header| header.strip_prefix("Bearer "))
                    .and_then(|token| {
                        state.clients.values().find(|client| {
                            client
                                .bearer
                                .as_deref()
                                .is_some_and(|expected| constant_time_eq(token, expected))
                        })
                    })
            } else {
                one_header(&request, "x-kiana-client")
                    .and_then(|id| state.clients.get(id))
                    .filter(|client| {
                        client.bearer.is_none()
                            && request_cookie(&request, address.port())
                                .is_some_and(|cookie| constant_time_eq(cookie, &client.cookie))
                    })
            };
            let Some(client) = authorized.filter(|client| {
                client
                    .connection
                    .expires_at_ms()
                    .is_some_and(|expires| self.clock.now_ms() < expires)
            }) else {
                return token_invalid();
            };
            Arc::clone(&client.connection)
        };
        let client_id = client.client_id();
        if !one_header(&request, "content-type").is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
        }) {
            return rpc_error(StatusCode::UNSUPPORTED_MEDIA_TYPE, ErrorCode::InvalidParams);
        }
        let stream = query_param(request.uri().query(), "stream").as_deref() == Some("1");
        let body = match read_rpc_body(request.into_body(), &cancel).await {
            Ok(body) => body,
            Err(response) => return *response,
        };
        let frame = match serde_json::from_slice::<Value>(&body) {
            Ok(frame)
                if frame["v"].as_u64() == Some(TRANSPORT_VERSION.into())
                    && frame["schema_version"]
                        .as_u64()
                        .and_then(|schema| u32::try_from(schema).ok())
                        .is_some() =>
            {
                frame
            }
            _ => return rpc_error(StatusCode::BAD_REQUEST, ErrorCode::InvalidParams),
        };
        let id = frame["id"].as_str().unwrap_or_default().to_owned();
        let method = frame["method"].as_str().unwrap_or_default();
        let renew = method == "auth.renew";
        if body.len() > client.limits().max_line_bytes {
            return rpc_error(StatusCode::PAYLOAD_TOO_LARGE, ErrorCode::LineTooLong);
        }
        if method == "hello" {
            let mut state = self.state.lock().unwrap();
            if let Some(client) = state.clients.get_mut(client_id)
                && !take_attempt(&mut client.hello_attempts, self.clock.now_ms())
            {
                return rpc_error(StatusCode::TOO_MANY_REQUESTS, ErrorCode::RateLimited);
            }
        }
        if stream && matches!(method, "auth.renew" | "auth.revoke") {
            return rpc_error(StatusCode::BAD_REQUEST, ErrorCode::InvalidParams);
        }
        let reply = if let Some(gateway) = &self.gateway {
            let (response, result) = oneshot::channel();
            let request = ControlRequest {
                frame,
                client: Arc::clone(&client),
                cancel: cancel.clone(),
                response,
            };
            match gateway.try_send(request) {
                Ok(()) => tokio::select! {
                    biased;
                    () = cancel.cancelled() => return rpc_error(StatusCode::BAD_REQUEST, ErrorCode::Invalid),
                    reply = result => reply.unwrap_or_else(|_| busy_frame(&id)),
                },
                Err(_) => busy_frame(&id),
            }
        } else {
            self.dispatcher
                .dispatch(&client, frame, &cancel)
                .now_or_never()
                .unwrap_or_else(|| busy_frame(&id))
        };
        if reply["error"]["code"] == "E_TOKEN_INVALID" {
            return token_invalid();
        }
        if stream && reply.get("result").is_some() {
            return self.stream_response(reply, client, cancel, _guard);
        }
        let status = match reply["error"]["code"].as_str() {
            Some("E_BUSY" | "E_SESSION_BUSY") => StatusCode::SERVICE_UNAVAILABLE,
            Some("E_INVALID_PARAMS" | "E_PROTOCOL_VERSION") => StatusCode::BAD_REQUEST,
            Some("E_RATE_LIMITED") => StatusCode::TOO_MANY_REQUESTS,
            _ if reply["result"]["not_modified"] == true => StatusCode::NOT_MODIFIED,
            _ => StatusCode::OK,
        };
        if status == StatusCode::NOT_MODIFIED {
            let mut response = Response::builder()
                .status(status)
                .body(full_body(Bytes::new()))
                .expect("conditional response");
            if let Some(etag) = reply["result"]["etag"]
                .as_str()
                .and_then(|etag| format!(r#""{etag}""#).parse().ok())
            {
                response.headers_mut().insert(hyper::header::ETAG, etag);
            }
            return response;
        }
        if status == StatusCode::SERVICE_UNAVAILABLE {
            return json_status(status, &busy_frame(&id));
        }
        let mut response = json_status(status, &reply);
        if renew && reply.get("result").is_some() {
            let mut state = self.state.lock().unwrap();
            if let Some(client) = state.clients.get_mut(client_id)
                && client.bearer.is_none()
            {
                client.cookie = uuid::Uuid::new_v4().simple().to_string();
                set_session_cookie(&mut response, &client.cookie, address.port());
            }
        }
        response
    }

    fn stream_response(
        &self,
        reply: Value,
        client: Arc<Connection>,
        cancel: CancellationToken,
        guard: tokio_util::sync::DropGuard,
    ) -> Response<ServerBody> {
        let mut initial = VecDeque::from([reply]);
        if let Some(snapshot) = client.take_initial_snapshot() {
            initial.push_back(display_frame(json!(snapshot)));
        }
        let subscription = client.subscription();
        let interval = Duration::from_millis(client.limits().heartbeat_ms);
        let mut heartbeat =
            tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let clock = Arc::clone(&self.clock);
        let events = futures::stream::unfold(
            (
                initial,
                subscription,
                heartbeat,
                cancel,
                guard,
                clock,
                client,
                0,
            ),
            |(
                mut initial,
                subscription,
                mut heartbeat,
                cancel,
                guard,
                clock,
                client,
                mut watermark,
            )| async move {
                let frame = if let Some(frame) = initial.pop_front() {
                    watermark = frame["watermark"].as_u64().unwrap_or(watermark);
                    frame
                } else {
                    let subscription = subscription.as_ref()?;
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => return None,
                        event = subscription.recv(&cancel) => {
                            let event = event?;
                            watermark = event.watermark;
                            display_frame(json!(*event))
                        }
                        _ = heartbeat.tick() => {
                            if client.expires_at_ms().is_none_or(|expiry| clock.now_ms() >= expiry) { return None }
                            display_frame(json!(crate::v3_control::fanout::heartbeat_at(watermark, clock.now_ms())))
                        }
                    }
                };
                let line = kiana_json::js_object::stringify(&frame);
                Some((
                    Ok::<_, Infallible>(Frame::data(Bytes::from(format!("data: {line}\n\n")))),
                    (
                        initial,
                        subscription,
                        heartbeat,
                        cancel,
                        guard,
                        clock,
                        client,
                        watermark,
                    ),
                ))
            },
        );
        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .header("cache-control", "no-store")
            .body(StreamBody::new(events).boxed_unsync())
            .expect("control stream")
    }
}

fn require_loopback(address: SocketAddr) -> std::io::Result<()> {
    if address.ip().is_loopback() {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "daemon requires a loopback bind address",
        ))
    }
}

fn one_header<'a>(request: &'a Request<Incoming>, name: &str) -> Option<&'a str> {
    let mut values = request.headers().get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn same_origin(request: &Request<Incoming>, address: SocketAddr) -> bool {
    let Some(origin) = one_header(request, "origin").and_then(|origin| origin.parse::<Uri>().ok())
    else {
        return false;
    };
    let Some(authority) = origin.authority() else {
        return false;
    };
    let host = authority.host().trim_matches(['[', ']']);
    let local_host = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    local_host
        && origin.scheme_str() == Some("http")
        && origin.path() == "/"
        && origin.query().is_none()
        && authority.port_u16().unwrap_or(80) == address.port()
        && one_header(request, "host")
            .is_some_and(|host| authority.as_str().eq_ignore_ascii_case(host))
}

fn set_session_cookie(response: &mut Response<ServerBody>, cookie: &str, port: u16) {
    let header = format!(
        "{}={cookie}; HttpOnly; SameSite=Strict; Path=/",
        cookie_name(port)
    );
    response.headers_mut().insert(
        hyper::header::SET_COOKIE,
        header.parse().expect("ASCII cookie"),
    );
}

fn cookie_name(port: u16) -> String {
    format!("kiana_session_{port}")
}

fn request_cookie(request: &Request<Incoming>, port: u16) -> Option<&str> {
    let name = cookie_name(port);
    let mut cookies = one_header(request, "cookie")?
        .split(';')
        .filter_map(|cookie| {
            let (key, value) = cookie.trim().split_once('=')?;
            (key == name).then_some(value)
        });
    let cookie = cookies.next()?;
    cookies.next().is_none().then_some(cookie)
}

fn take_attempt(attempts: &mut VecDeque<u64>, now: u64) -> bool {
    while attempts
        .front()
        .is_some_and(|attempt| now.saturating_sub(*attempt) >= PAIR_TTL_MS)
    {
        attempts.pop_front();
    }
    if attempts.len() >= PAIR_ATTEMPTS {
        return false;
    }
    attempts.push_back(now);
    true
}

async fn read_rpc_body(
    mut body: Incoming,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, Box<Response<ServerBody>>> {
    let mut bytes = Vec::new();
    let mut oversized = false;
    loop {
        let frame = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(Box::new(rpc_error(StatusCode::BAD_REQUEST, ErrorCode::Invalid))),
            frame = body.frame() => frame,
        };
        let Some(frame) = frame else { break };
        let frame = frame
            .map_err(|_| Box::new(rpc_error(StatusCode::BAD_REQUEST, ErrorCode::InvalidParams)))?;
        if let Ok(data) = frame.into_data() {
            if oversized || bytes.len().saturating_add(data.len()) > MAX_LINE_BYTES {
                // Consume the remaining frames without retaining them so HTTP/1 can reuse the socket.
                oversized = true;
                bytes = Vec::new();
            } else {
                bytes.extend_from_slice(&data);
            }
        }
    }
    if oversized {
        Err(Box::new(rpc_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::LineTooLong,
        )))
    } else {
        Ok(bytes)
    }
}

fn json_status(status: StatusCode, frame: &Value) -> Response<ServerBody> {
    let mut response = json_response(frame);
    *response.status_mut() = status;
    response.headers_mut().insert(
        hyper::header::CACHE_CONTROL,
        hyper::header::HeaderValue::from_static("no-store"),
    );
    response
}

fn rpc_error(status: StatusCode, code: ErrorCode) -> Response<ServerBody> {
    json_status(status, &error_frame("", wire_error(code)))
}

fn token_invalid() -> Response<ServerBody> {
    rpc_error(StatusCode::FORBIDDEN, ErrorCode::TokenInvalid)
}

fn busy_frame(id: &str) -> Value {
    error_frame(
        id,
        ProtocolError::with_data(ErrorCode::SessionBusy, json!({"retry_after_ms": 250})),
    )
}

async fn forward_websocket(
    mut websocket: WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>,
    subscription: Subscription,
    poll_interval: Duration,
) {
    loop {
        while let Some(event) = subscription.try_recv() {
            let message = Message::Text(event.to_ws_frame().to_string().into());
            if websocket.send(message).await.is_err() {
                subscription.close();
                return;
            }
        }
        if subscription.is_failed() {
            let _ = websocket.close(None).await;
            break;
        }
        tokio::select! {
            incoming = websocket.next() => {
                match incoming {
                    None | Some(Ok(Message::Close(_))) | Some(Err(_)) => break,
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = websocket.send(Message::Pong(payload)).await;
                    }
                    Some(Ok(_)) => {}
                }
            }
            _ = tokio::time::sleep(poll_interval) => {}
        }
    }
    subscription.close();
}

fn is_websocket_upgrade(request: &Request<Incoming>) -> bool {
    request
        .headers()
        .get(UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
        && request.headers().contains_key(SEC_WEBSOCKET_KEY)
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

fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        let key = parts.next()?;
        if key == name {
            let value = parts.next().unwrap_or("");
            return Some(percent_decode(value));
        }
    }
    None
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

fn now_unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

/// 绑定 `config.bind_addr` 并启动服务；返回实际地址与任务句柄。
pub async fn bind_daemon(
    feed: EventFeed,
    config: DaemonConfig,
) -> std::io::Result<(SocketAddr, tokio::task::JoinHandle<std::io::Result<()>>)> {
    require_loopback(config.bind_addr)?;
    let listener = TcpListener::bind(config.bind_addr).await?;
    let address = listener.local_addr()?;
    let server = DaemonServer::new(feed, config);
    if let Some(code) = server.pairing_code() {
        eprintln!("Daemon pairing code (valid for 60 seconds): {code}");
    }
    let handle = tokio::spawn(async move { server.serve(listener).await });
    Ok((address, handle))
}

/// 在已绑定的 listener 上启动 daemon。
pub async fn serve_daemon(
    feed: EventFeed,
    listener: TcpListener,
    config: DaemonConfig,
) -> std::io::Result<()> {
    DaemonServer::new(feed, config).serve(listener).await
}

impl DaemonServer {
    /// 供测试/嵌入方直接驱动一个连接（不 accept）。
    #[doc(hidden)]
    pub async fn serve_test_connection(&self, stream: TcpStream) -> Result<(), hyper::Error> {
        let address = stream.local_addr().unwrap_or(self.config.bind_addr);
        self.serve_connection(stream, address, CancellationToken::new())
            .await
    }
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
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn http_get(address: SocketAddr, path: &str, extra: &str) -> String {
        let mut stream = TcpStream::connect(address).await.expect("connect");
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{extra}\r\n");
        stream
            .write_all(request.as_bytes())
            .await
            .expect("write request");
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.expect("read");
        String::from_utf8_lossy(&response).into_owned()
    }

    #[tokio::test]
    async fn health_and_latest_page_are_served_over_real_http() {
        let feed = EventFeed::new();
        let first = feed
            .publish(
                EventChannel::Durable,
                "message.final",
                &json!({"text": "hello"}),
            )
            .expect("publish");
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("addr");
        let handle = tokio::spawn(serve_daemon(feed, listener, DaemonConfig::default()));

        let health = http_get(address, "/healthz", "").await;
        assert!(health.starts_with("HTTP/1.1 200"), "{health}");
        assert!(health.ends_with("ok"));

        let latest = http_get(address, "/events/latest?limit=10", "").await;
        assert!(latest.starts_with("HTTP/1.1 200"), "{latest}");
        let body = latest.split("\r\n\r\n").nth(1).expect("body");
        let value: serde_json::Value = serde_json::from_str(body).expect("json");
        assert_eq!(value["events"].as_array().expect("events").len(), 1);
        assert_eq!(value["events"][0]["type"], "message.final");
        assert_eq!(value["events"][0]["data"]["text"], "hello");
        assert_eq!(value["since"], first.seq());
        handle.abort();
    }

    #[tokio::test]
    async fn auth_token_is_required_and_accepts_header_or_query() {
        let feed = EventFeed::new();
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("addr");
        let handle = tokio::spawn(serve_daemon(
            feed,
            listener,
            DaemonConfig {
                auth_token: Some("s3cret".to_string()),
                ..Default::default()
            },
        ));

        let missing = http_get(address, "/events/latest", "").await;
        assert!(missing.starts_with("HTTP/1.1 401"), "{missing}");

        let wrong = http_get(address, "/events/latest", "Authorization: Bearer nope\r\n").await;
        assert!(wrong.starts_with("HTTP/1.1 401"), "{wrong}");

        let header = http_get(
            address,
            "/events/latest",
            "Authorization: Bearer s3cret\r\n",
        )
        .await;
        assert!(header.starts_with("HTTP/1.1 200"), "{header}");

        // EventSource / WebSocket 无法设置请求头，允许 `?token=`。
        let query = http_get(address, "/events/latest?token=s3cret", "").await;
        assert!(query.starts_with("HTTP/1.1 200"), "{query}");

        // 健康检查保持免鉴权。
        let health = http_get(address, "/healthz", "").await;
        assert!(health.starts_with("HTTP/1.1 200"), "{health}");
        handle.abort();
    }

    #[tokio::test]
    async fn sse_replays_durable_events_and_emits_connected() {
        let feed = EventFeed::new();
        feed.publish(EventChannel::Durable, "message.final", &json!({"n": 1}))
            .expect("publish");
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("addr");
        let handle = tokio::spawn(serve_daemon(
            feed,
            listener,
            DaemonConfig {
                poll_interval: Duration::from_millis(5),
                ..Default::default()
            },
        ));

        let mut stream = TcpStream::connect(address).await.expect("connect");
        stream
            .write_all(b"GET /events?since=0 HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\n\r\n")
            .await
            .expect("write");
        let mut buffer = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            let mut chunk = [0u8; 4096];
            match tokio::time::timeout(Duration::from_millis(200), stream.read(&mut chunk)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(read)) => buffer.extend_from_slice(&chunk[..read]),
                Ok(Err(_)) => break,
                Err(_) => {}
            }
            let text = String::from_utf8_lossy(&buffer);
            if text.contains("event: message.final") && text.contains("event: server.connected") {
                break;
            }
        }
        let text = String::from_utf8_lossy(&buffer);
        assert!(text.contains("HTTP/1.1 200"), "{text}");
        assert!(text.contains("content-type: text/event-stream"), "{text}");
        assert!(text.contains("event: server.connected"), "{text}");
        assert!(text.contains("event: message.final"), "{text}");
        assert!(text.contains("\"n\":1"), "{text}");
        handle.abort();
    }

    #[tokio::test]
    async fn websocket_handshake_and_since_replay_work() {
        let feed = EventFeed::new();
        feed.publish(EventChannel::Durable, "message.final", &json!({"n": 7}))
            .expect("publish");
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("addr");
        let handle = tokio::spawn(serve_daemon(
            feed,
            listener,
            DaemonConfig {
                poll_interval: Duration::from_millis(5),
                ..Default::default()
            },
        ));

        let (mut websocket, response) =
            tokio_tungstenite::connect_async(format!("ws://{address}/events?since=0"))
                .await
                .expect("ws connect");
        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        let mut saw_connected = false;
        let mut saw_message = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline && !(saw_connected && saw_message) {
            match tokio::time::timeout(Duration::from_millis(500), websocket.next()).await {
                Ok(Some(Ok(Message::Text(text)))) => {
                    if text.contains("server.connected") {
                        saw_connected = true;
                    }
                    if text.contains("message.final") && text.contains("\"n\":7") {
                        saw_message = true;
                    }
                }
                Ok(Some(Ok(Message::Close(_)))) | Ok(None) | Ok(Some(Err(_))) => break,
                Ok(Some(Ok(_))) => {}
                Err(_) => {}
            }
        }
        assert!(saw_connected, "server.connected missing");
        assert!(saw_message, "replayed durable event missing");
        let _ = websocket.close(None).await;
        handle.abort();
    }

    #[test]
    fn query_and_event_type_helpers() {
        assert_eq!(
            query_param(Some("since=4&x=a%20b"), "since"),
            Some("4".into())
        );
        assert_eq!(query_param(Some("x=a+b"), "x"), Some("a b".into()));
        assert_eq!(query_param(None, "since"), None);
        for volatile in [
            "message_update",
            "tool_execution_update",
            "bash_execution_update",
        ] {
            assert_eq!(
                channel_for_event_type(volatile),
                EventChannel::Volatile,
                "{volatile}"
            );
        }
        for durable in [
            "agent_end",
            "message_end",
            "tool_execution_end",
            "queue_update",
        ] {
            assert_eq!(
                channel_for_event_type(durable),
                EventChannel::Durable,
                "{durable}"
            );
        }
    }
}
