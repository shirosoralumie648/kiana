//! Local control negotiation, client pairing, and expiring credentials.

#[path = "control_credentials.rs"]
mod credentials;

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::{Request, Response, StatusCode};
use kiana_session_core::work_protocol::{
    TRANSPORT_VERSION,
    errors::{ErrorCode, ProtocolError},
    hello::{Capability, ClientIdentity, ClientPurpose},
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::v3_control::dispatcher::{display_frame, error_frame};
use crate::v3_control::traits::{Clock, wire_error};
use crate::v3_control::{Connection, LiveAdapter};

use super::body::read_rpc_body;
use super::gateway::ControlGateway;
use super::security::{RateWindow, one_header};
use super::transport::LocalHttp;
use super::{ServerBody, constant_time_eq, full_body, json_response, query_param};

const PAIR_TTL_MS: u64 = 60_000;
const TOKEN_TTL_MS: u64 = 900_000;
const PAIR_ATTEMPTS: usize = 5;
const MAX_CLIENTS: usize = 1024;

/// Capability policy for the control endpoints. Legacy writes remain explicitly scoped.
#[derive(Clone, Copy, Debug, Default)]
pub struct DaemonControlOptions {
    /// Enable paired WP21 control over HTTP.
    pub serve_control: bool,
    /// Allow legacy write methods for clients that explicitly request legacy pairing.
    pub serve_allow_writes: bool,
}

impl DaemonControlOptions {
    pub(super) fn enabled(self) -> bool {
        self.serve_control || self.serve_allow_writes
    }

    /// Applies a recognized control-plane flag and reports whether the option consumed it.
    pub fn apply_flag(&mut self, flag: &str) -> bool {
        match flag {
            "--serve-control" => self.serve_control = true,
            "--serve-allow-writes" => self.serve_allow_writes = true,
            _ => return false,
        }
        true
    }
}

pub(super) type ControlClock = Arc<dyn Clock + Send + Sync>;

pub(super) struct ControlPlane {
    options: DaemonControlOptions,
    clock: ControlClock,
    state: Mutex<PairState>,
    pub(super) gateway: ControlGateway,
    pub(super) local_http: Option<Arc<LocalHttp>>,
}

struct PairedClient {
    cookie: String,
    bearer: Option<String>,
    connection: Arc<Connection>,
    windows: HashMap<String, (Arc<Connection>, tokio::time::Instant)>,
    hello_attempts: VecDeque<u64>,
    request_budget: RateWindow,
}

struct PairState {
    code: Option<(String, u64)>,
    attempts: VecDeque<u64>,
    clients: HashMap<String, PairedClient>,
}

impl ControlPlane {
    pub(super) fn offline(
        options: DaemonControlOptions,
        clock: ControlClock,
        shutdown: CancellationToken,
    ) -> Self {
        let gateway = ControlGateway::offline(Arc::clone(&clock), shutdown);
        Self::new(options, clock, gateway)
    }

    pub(super) fn live(
        options: DaemonControlOptions,
        clock: ControlClock,
        adapter: LiveAdapter,
        shutdown: CancellationToken,
    ) -> Self {
        let gateway = ControlGateway::live(Arc::clone(&clock), adapter, shutdown);
        Self::new(options, clock, gateway)
    }

    pub(super) fn local_http(
        options: DaemonControlOptions,
        clock: ControlClock,
        gateway: ControlGateway,
        local: Arc<LocalHttp>,
    ) -> Self {
        let mut control = Self::new(options, clock, gateway);
        control.local_http = Some(local);
        control
    }

    fn new(options: DaemonControlOptions, clock: ControlClock, gateway: ControlGateway) -> Self {
        let control = Self {
            options,
            clock,
            state: Mutex::new(PairState {
                code: None,
                attempts: VecDeque::new(),
                clients: HashMap::new(),
            }),
            gateway,
            local_http: None,
        };
        control.renew_pairing_code();
        control
    }

    pub(super) fn pairing_code(&self) -> Option<String> {
        let now = self.clock.now_ms();
        crate::lock_unpoisoned(&self.state)
            .code
            .as_ref()
            .filter(|(_, expires)| now < *expires)
            .map(|(code, _)| code.clone())
    }

    pub(super) fn renew_pairing_code(&self) -> String {
        let code = uuid::Uuid::new_v4().simple().to_string();
        crate::lock_unpoisoned(&self.state).code = Some((
            code.clone(),
            self.clock.now_ms().saturating_add(PAIR_TTL_MS),
        ));
        code
    }

    pub(super) fn purge_expired(&self) {
        let now = self.clock.now_ms();
        let mut state = crate::lock_unpoisoned(&self.state);
        purge_clients(&mut state, now);
        if state
            .code
            .as_ref()
            .is_some_and(|(_, expires)| now >= *expires)
        {
            state.code = None;
        }
    }

    pub(super) async fn pair(
        &self,
        request: Request<Incoming>,
        port: u16,
        cancel: CancellationToken,
        body_timeout: Duration,
    ) -> Response<ServerBody> {
        let _guard = cancel.clone().drop_guard();
        if !json_content_type(&request) {
            return rpc_error(StatusCode::UNSUPPORTED_MEDIA_TYPE, ErrorCode::InvalidParams);
        }
        let now = self.clock.now_ms();
        if !take_attempt(&mut crate::lock_unpoisoned(&self.state).attempts, now) {
            return rpc_error(StatusCode::TOO_MANY_REQUESTS, ErrorCode::RateLimited);
        }
        let body = match read_rpc_body(request.into_body(), &cancel, body_timeout).await {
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
        let mut state = crate::lock_unpoisoned(&self.state);
        let now = self.clock.now_ms();
        let valid = state
            .code
            .as_ref()
            .is_some_and(|(expected, expires)| constant_time_eq(code, expected) && now < *expires);
        if !valid || cancel.is_cancelled() {
            return token_invalid();
        }
        purge_clients(&mut state, now);
        if state.clients.len() >= MAX_CLIENTS {
            return rpc_error(StatusCode::TOO_MANY_REQUESTS, ErrorCode::RateLimited);
        }
        state.code = None;
        let client_id = uuid::Uuid::new_v4().simple().to_string();
        let cookie = uuid::Uuid::new_v4().simple().to_string();
        let expires_at_ms = now.saturating_add(TOKEN_TTL_MS);
        let legacy_write = self.options.serve_allow_writes && body["legacy"] == true;
        if legacy_write {
            crate::logging::stderr_line(format_args!(
                "daemon audit: deprecated --serve-allow-writes legacy_write=true"
            ));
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
                windows: HashMap::new(),
                hello_attempts: VecDeque::new(),
                request_budget: RateWindow::default(),
            },
        );
        let mut response = json_response(&json!({
            "v": TRANSPORT_VERSION, "id": "", "result": {"client_id": client_id, "expires_at_ms": expires_at_ms}
        }));
        set_session_cookie(&mut response, &cookie, port);
        response.headers_mut().insert(
            hyper::header::CACHE_CONTROL,
            hyper::header::HeaderValue::from_static("no-store"),
        );
        response
    }

    pub(super) async fn rpc(
        &self,
        request: Request<Incoming>,
        port: u16,
        cancel: CancellationToken,
        body_timeout: Duration,
        client_rate: u32,
    ) -> Response<ServerBody> {
        let guard = cancel.clone().drop_guard();
        let client = match self.authenticate(&request, port, client_rate) {
            Ok(client) => client,
            Err(ErrorCode::RateLimited) => {
                return rpc_error(StatusCode::TOO_MANY_REQUESTS, ErrorCode::RateLimited);
            }
            Err(_) => return token_invalid(),
        };
        let client_id = client.client_id();
        if !json_content_type(&request) {
            return rpc_error(StatusCode::UNSUPPORTED_MEDIA_TYPE, ErrorCode::InvalidParams);
        }
        let stream = query_param(request.uri().query(), "stream").as_deref() == Some("1");
        let body = match read_rpc_body(request.into_body(), &cancel, body_timeout).await {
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
            let mut state = crate::lock_unpoisoned(&self.state);
            if let Some(client) = state.clients.values_mut().find(|owner| {
                owner.connection.client_id() == client_id
                    || owner
                        .windows
                        .values()
                        .any(|(window, _)| window.client_id() == client_id)
            }) && !take_attempt(&mut client.hello_attempts, self.clock.now_ms())
            {
                return rpc_error(StatusCode::TOO_MANY_REQUESTS, ErrorCode::RateLimited);
            }
        }
        if stream && matches!(method, "auth.renew" | "auth.revoke") {
            return rpc_error(StatusCode::BAD_REQUEST, ErrorCode::InvalidParams);
        }
        if cancel.is_cancelled() {
            return rpc_error(StatusCode::BAD_REQUEST, ErrorCode::Invalid);
        }
        let reply = self
            .gateway
            .dispatch(Arc::clone(&client), frame, cancel.clone())
            .await
            .unwrap_or_else(|| busy_frame(&id));
        if reply["error"]["code"] == "E_TOKEN_INVALID" {
            return token_invalid();
        }
        if stream && reply.get("result").is_some() {
            return self.stream_response(reply, client, cancel, guard);
        }
        let status = match reply["error"]["code"].as_str() {
            Some("E_BUSY" | "E_SESSION_BUSY") => StatusCode::SERVICE_UNAVAILABLE,
            Some("E_INVALID_PARAMS" | "E_PROTOCOL_VERSION") => StatusCode::BAD_REQUEST,
            Some("E_RATE_LIMITED") => StatusCode::TOO_MANY_REQUESTS,
            Some("E_PATH_OUTSIDE_WORKSPACE") => StatusCode::FORBIDDEN,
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
            let mut state = crate::lock_unpoisoned(&self.state);
            if let Some(client) = state.clients.get_mut(client_id)
                && client.bearer.is_none()
            {
                client.cookie = uuid::Uuid::new_v4().simple().to_string();
                set_session_cookie(&mut response, &client.cookie, port);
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
                if client.cancellation().is_cancelled() {
                    return None;
                }
                let frame = if let Some(frame) = initial.pop_front() {
                    watermark = frame["watermark"].as_u64().unwrap_or(watermark);
                    frame
                } else {
                    let subscription = subscription.as_ref()?;
                    tokio::select! {
                        biased;
                        () = client.cancellation().cancelled() => return None,
                        () = cancel.cancelled() => return None,
                        event = subscription.recv(&cancel) => {
                            let event = event?;
                            watermark = event.watermark;
                            display_frame(json!(*event))
                        }
                        _ = heartbeat.tick() => {
                            if client.expires_at_ms().is_some_and(|expiry| clock.now_ms() >= expiry) { return None }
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

fn purge_clients(state: &mut PairState, now: u64) {
    state.clients.retain(|_, client| {
        let expired = client
            .connection
            .expires_at_ms()
            .is_some_and(|expiry| now >= expiry);
        if expired {
            client.connection.cancellation().cancel();
        }
        !expired && !client.connection.cancellation().is_cancelled()
    });
}

pub(super) fn json_content_type(request: &Request<Incoming>) -> bool {
    one_header(request, "content-type").is_some_and(|value| {
        value
            .split(';')
            .next()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
    })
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

pub(super) fn json_status(status: StatusCode, frame: &Value) -> Response<ServerBody> {
    let mut response = json_response(frame);
    *response.status_mut() = status;
    response.headers_mut().insert(
        hyper::header::CACHE_CONTROL,
        hyper::header::HeaderValue::from_static("no-store"),
    );
    response
}

pub(super) fn rpc_error(status: StatusCode, code: ErrorCode) -> Response<ServerBody> {
    json_status(status, &error_frame("", wire_error(code)))
}

pub(super) fn token_invalid() -> Response<ServerBody> {
    rpc_error(StatusCode::FORBIDDEN, ErrorCode::TokenInvalid)
}

fn busy_frame(id: &str) -> Value {
    error_frame(
        id,
        ProtocolError::with_data(ErrorCode::SessionBusy, json!({"retry_after_ms": 250})),
    )
}
