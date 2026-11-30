use std::{collections::HashMap, sync::Arc};

use kiana_json::js_object::stringify;
use kiana_session_core::work_protocol::{
    SCHEMA_VERSION, TRANSPORT_VERSION,
    envelope::{EventEnvelope, Frame, Request, Response},
    errors::{ErrorCode, ProtocolError, SuggestedAction, UiState},
    framing::FramingParser,
    hello::{
        ClientHello, ClientPurpose, HelloRequest, HelloResponse, MAX_IN_FLIGHT, Shutdown,
        VersionRange,
    },
};
use serde_json::{Map, Value};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{Mutex, mpsc, oneshot, watch},
};
use tokio_util::sync::CancellationToken;

use crate::protocol::{OperationMap, UiError, protocol_ui_error};

pub use kiana_session_core::work_protocol::framing::MAX_LINE_BYTES;

pub const TOKEN_ENV: &str = "KIANA_HOST_TOKEN";
const EVENT_QUEUE: usize = 64;

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum HostLinkError {
    #[error("Host token or identity did not match")]
    TokenInvalid,
    #[error("Host protocol version is incompatible")]
    ProtocolVersion,
    #[error("Host already initialized")]
    AlreadyInitialized,
    #[error("Host frame exceeds 8 MiB")]
    LineTooLong,
    #[error("Host connection closed")]
    Closed,
    #[error("Host connection I/O failed")]
    Io,
    #[error("Host operation cancelled")]
    Cancelled,
    #[error("Invalid host frame")]
    InvalidFrame,
    #[error("Host rejected request: {}", .0.code)]
    Protocol(Box<ProtocolError>),
}

impl From<ProtocolError> for HostLinkError {
    fn from(error: ProtocolError) -> Self {
        match error.code {
            ErrorCode::TokenInvalid => Self::TokenInvalid,
            ErrorCode::ProtocolVersion | ErrorCode::UnsupportedSchema => Self::ProtocolVersion,
            ErrorCode::AlreadyInitialized => Self::AlreadyInitialized,
            ErrorCode::LineTooLong => Self::LineTooLong,
            _ => Self::Protocol(Box::new(error)),
        }
    }
}

impl From<ErrorCode> for HostLinkError {
    fn from(code: ErrorCode) -> Self {
        Self::from(ProtocolError::new(code))
    }
}

impl HostLinkError {
    pub fn ui_error(self, trace_id: impl Into<String>) -> UiError {
        let error = match self {
            Self::TokenInvalid => ProtocolError::new(ErrorCode::TokenInvalid),
            Self::ProtocolVersion => ProtocolError::new(ErrorCode::ProtocolVersion),
            Self::AlreadyInitialized => ProtocolError::new(ErrorCode::AlreadyInitialized),
            Self::LineTooLong => ProtocolError::new(ErrorCode::LineTooLong),
            Self::Protocol(error) => *error,
            Self::InvalidFrame => ProtocolError::new(ErrorCode::InvalidParams),
            Self::Cancelled => ProtocolError::new(ErrorCode::Invalid),
            Self::Closed | Self::Io => {
                return UiError {
                    state: UiState::Offline,
                    reason: "host_disconnected".into(),
                    message_key: "error.host_disconnected".into(),
                    message_args: vec![],
                    doc_url: None,
                    trace_id: crate::redact::redact(&trace_id.into(), &[]),
                    retry_after_ms: None,
                    suggested_action: Some(SuggestedAction {
                        command: "hello".into(),
                        label_key: "action.reconnect".into(),
                    }),
                };
            }
        };
        protocol_ui_error(&error, trace_id)
    }
}

pub fn idempotency_key() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn generate_host_token() -> Result<String, getrandom::Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)?;
    Ok(hex::encode(bytes))
}

#[derive(Clone)]
pub struct HostLink {
    inner: Arc<Link>,
    hello: Arc<HelloResponse>,
}

struct Link {
    requests: mpsc::Sender<Outgoing>,
    events: Mutex<mpsc::Receiver<EventEnvelope>>,
    ended: watch::Receiver<Option<HostLinkError>>,
    lifetime: CancellationToken,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.lifetime.cancel();
    }
}

type Reply = oneshot::Sender<Result<Value, HostLinkError>>;

struct Outgoing {
    id: String,
    write: WriteFrame,
    reply: Reply,
}

struct WriteFrame {
    line: String,
    cancel: CancellationToken,
}

impl HostLink {
    /// 使用管道内的握手证明子进程持有通过环境设置的令牌。
    pub async fn connect<R, W>(
        stdout: R,
        stdin: W,
        token: &str,
        locale: &str,
        cancel: &CancellationToken,
    ) -> Result<Self, HostLinkError>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        if cancel.is_cancelled() {
            return Err(HostLinkError::Cancelled);
        }
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(HostLinkError::TokenInvalid);
        }
        let lifetime = CancellationToken::new();
        let (requests, outgoing) = mpsc::channel(MAX_IN_FLIGHT);
        let (event_tx, events) = mpsc::channel(EVENT_QUEUE);
        let (ended_tx, ended) = watch::channel(None);
        let inner = Arc::new(Link {
            requests,
            events: Mutex::new(events),
            ended,
            lifetime: lifetime.clone(),
        });
        tokio::spawn(async move {
            let _guard = lifetime.clone().drop_guard();
            let (incoming_tx, incoming) = mpsc::channel(4);
            let reader_cancel = lifetime.clone();
            tokio::spawn(async move {
                let error = read_frames(stdout, &incoming_tx, &reader_cancel).await;
                let _ = incoming_tx.send(Err(error)).await;
            });
            let (writes_tx, writes) = mpsc::channel(MAX_IN_FLIGHT);
            drive(
                outgoing,
                incoming,
                &event_tx,
                &writes_tx,
                &ended_tx,
                write_frames(stdin, writes, &lifetime),
                &lifetime,
            )
            .await;
        });
        let hello = HelloRequest {
            protocol: VersionRange {
                min: TRANSPORT_VERSION,
                max: TRANSPORT_VERSION,
            },
            protocol_schema: Some(VersionRange {
                min: SCHEMA_VERSION,
                max: SCHEMA_VERSION,
            }),
            client: ClientHello {
                purpose: ClientPurpose::Desktop,
                locale: Some(locale.into()),
            },
            features: ["foreground.v3", "detail.read", "approval.cas"]
                .map(str::to_owned)
                .to_vec(),
            token: Some(token.into()),
            limits: None,
        };
        let result = inner.request("hello", object(&hello)?, cancel).await?;
        let hello = verify_hello(result, token)?;
        Ok(Self {
            inner,
            hello: Arc::new(hello),
        })
    }

    pub fn hello(&self) -> &HelloResponse {
        &self.hello
    }

    pub async fn request(
        &self,
        method: &str,
        params: Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Result<Value, HostLinkError> {
        OperationMap::embedded().validate(method)?;
        self.inner.request(method, params, cancel).await
    }

    pub async fn foreground_snapshot(
        &self,
        cancel: &CancellationToken,
    ) -> Result<crate::ForegroundSnapshot, HostLinkError> {
        let snapshot = self
            .inner
            .request("foreground.snapshot", Map::new(), cancel)
            .await?;
        serde_json::from_value(snapshot).map_err(|_| HostLinkError::InvalidFrame)
    }

    pub async fn next_event(
        &self,
        cancel: &CancellationToken,
    ) -> Result<EventEnvelope, HostLinkError> {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(HostLinkError::Cancelled),
            result = async { self.inner.events.lock().await.recv().await } =>
                result.ok_or_else(|| self.inner.terminal()),
        }
    }

    pub async fn wait_closed(&self, cancel: &CancellationToken) -> HostLinkError {
        let mut ended = self.inner.ended.clone();
        tokio::select! {
            biased;
            () = cancel.cancelled() => HostLinkError::Cancelled,
            result = ended.wait_for(Option::is_some) =>
                result.ok().and_then(|error| error.clone()).unwrap_or(HostLinkError::Closed),
        }
    }

    pub(crate) fn close(&self) {
        self.inner.lifetime.cancel();
    }

    pub async fn shutdown(&self, cancel: &CancellationToken) -> Result<(), HostLinkError> {
        let params = object(&Shutdown {
            reason: "desktop_exit".into(),
        })?;
        self.inner
            .request("shutdown", params, cancel)
            .await
            .map(|_| ())
    }
}

impl Link {
    fn terminal(&self) -> HostLinkError {
        self.ended.borrow().clone().unwrap_or(HostLinkError::Closed)
    }

    async fn request(
        &self,
        method: &str,
        params: Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Result<Value, HostLinkError> {
        if cancel.is_cancelled() {
            return Err(HostLinkError::Cancelled);
        }
        let id = idempotency_key();
        let request = Request {
            v: TRANSPORT_VERSION,
            id: id.clone(),
            method: method.into(),
            params,
        };
        let mut frame = object(&request)?;
        frame.shift_insert(1, "schema_version".into(), SCHEMA_VERSION.into());
        frame.shift_insert(2, "kind".into(), "command".into());
        let mut line = stringify(&Value::Object(frame));
        if line.len() > MAX_LINE_BYTES {
            return Err(HostLinkError::LineTooLong);
        }
        line.push('\n');
        let (reply, response) = oneshot::channel();
        let frame_cancel = cancel.child_token();
        let _cancel_on_drop = frame_cancel.clone().drop_guard();
        let outgoing = Outgoing {
            id,
            write: WriteFrame {
                line,
                cancel: frame_cancel,
            },
            reply,
        };
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(HostLinkError::Cancelled),
            result = async {
                self.requests.send(outgoing).await.map_err(|_| self.terminal())?;
                response.await.map_err(|_| self.terminal())?
            } => result,
        }
    }
}

fn object(value: &impl serde::Serialize) -> Result<Map<String, Value>, HostLinkError> {
    match serde_json::to_value(value) {
        Ok(Value::Object(object)) => Ok(object),
        _ => Err(HostLinkError::InvalidFrame),
    }
}

fn verify_hello(result: Value, token: &str) -> Result<HelloResponse, HostLinkError> {
    // WP21 的宿主校验请求中的令牌，标准响应省略令牌。若响应带有回显，则逐字节核对。
    if result.get("token").is_some_and(|echo| {
        echo.as_str()
            .is_none_or(|echo| echo.as_bytes() != token.as_bytes())
    }) {
        return Err(HostLinkError::TokenInvalid);
    }
    if result["protocol"] != TRANSPORT_VERSION
        || result["protocol_schema"] != SCHEMA_VERSION
        || result["schema_version"] != SCHEMA_VERSION
        || result["legacy_projection"] != false
    {
        return Err(HostLinkError::ProtocolVersion);
    }
    let hello: HelloResponse =
        serde_json::from_value(result).map_err(|_| HostLinkError::InvalidFrame)?;
    let identity = &hello.identity;
    if hello.server.name != "kiana"
        || hello.server.version != env!("CARGO_PKG_VERSION")
        || identity.principal_id != "local"
        || identity.purpose != ClientPurpose::Desktop
        || identity.tenant_id.is_some()
        || identity.expires_at_ms.is_some()
        || !uuid::Uuid::parse_str(&identity.client_id).is_ok_and(|id| {
            id.get_version_num() == 4 && id.to_string().as_bytes() == identity.client_id.as_bytes()
        })
        || hello.session_id.is_empty()
    {
        return Err(HostLinkError::TokenInvalid);
    }
    Ok(hello)
}

async fn read_frames(
    mut stdout: impl AsyncRead + Unpin,
    incoming: &mpsc::Sender<Result<Frame, HostLinkError>>,
    cancel: &CancellationToken,
) -> HostLinkError {
    let mut parser = FramingParser::default();
    let mut bytes = [0; 8192];
    loop {
        let count = tokio::select! {
            biased;
            () = cancel.cancelled() => return HostLinkError::Closed,
            result = stdout.read(&mut bytes) => match result {
                Ok(0) => return if parser.finish().is_ok() { HostLinkError::Closed } else { HostLinkError::InvalidFrame },
                Ok(count) => count,
                Err(_) => return HostLinkError::Io,
            }
        };
        for frame in parser.push(&bytes[..count]) {
            let frame = match frame {
                Err(ErrorCode::LineTooLong) => return HostLinkError::LineTooLong,
                Err(_) => return HostLinkError::InvalidFrame,
                Ok(value) => match Frame::decode(value) {
                    Ok(frame) => frame,
                    Err(error) => return error.into(),
                },
            };
            tokio::select! {
                biased;
                () = cancel.cancelled() => return HostLinkError::Closed,
                result = incoming.send(Ok(frame)) => if result.is_err() { return HostLinkError::Closed; },
            }
        }
    }
}

async fn drive(
    mut outgoing: mpsc::Receiver<Outgoing>,
    mut incoming: mpsc::Receiver<Result<Frame, HostLinkError>>,
    events: &mpsc::Sender<EventEnvelope>,
    writes: &mpsc::Sender<WriteFrame>,
    ended: &watch::Sender<Option<HostLinkError>>,
    writer: impl Future<Output = HostLinkError>,
    cancel: &CancellationToken,
) {
    tokio::pin!(writer);
    let mut pending = HashMap::<String, Reply>::new();
    let mut initialized = false;
    let error = loop {
        tokio::select! {
            () = cancel.cancelled() => break HostLinkError::Closed,
            error = &mut writer => break error,
            frame = incoming.recv() => match frame {
                Some(Ok(Frame::Event(event))) => {
                    if !initialized {
                        break HostLinkError::InvalidFrame;
                    }
                    if events.try_send(event).is_err() {
                        break ErrorCode::Backpressure.into();
                    }
                }
                Some(Ok(Frame::Response(response))) => {
                    let (id, result) = match response {
                        Response::Result(response) => (response.id, Ok(response.result)),
                        Response::Error(response) => (response.id, Err(response.error.into())),
                    };
                    if let Some(reply) = pending.remove(&id) {
                        initialized |= result.is_ok();
                        let fatal = result.as_ref().err().cloned().filter(|error| {
                            matches!(
                                error,
                                HostLinkError::TokenInvalid
                                    | HostLinkError::ProtocolVersion
                                    | HostLinkError::AlreadyInitialized
                                    | HostLinkError::LineTooLong
                            )
                        });
                        let _ = reply.send(result);
                        if let Some(error) = fatal {
                            break error;
                        }
                    } else if !initialized {
                        break HostLinkError::InvalidFrame;
                    }
                }
                Some(Ok(Frame::Request(_))) => break HostLinkError::InvalidFrame,
                Some(Err(error)) => break error,
                None => break HostLinkError::Closed,
            },
            request = outgoing.recv() => {
                let Some(request) = request else { break HostLinkError::Closed };
                if request.reply.is_closed() || request.write.cancel.is_cancelled() {
                    continue;
                }
                pending.retain(|_, reply| !reply.is_closed());
                if pending.len() >= MAX_IN_FLIGHT || writes.try_send(request.write).is_err() {
                    let _ = request.reply.send(Err(ErrorCode::Backpressure.into()));
                    continue;
                }
                pending.insert(request.id, request.reply);
            }
        }
    };
    ended.send_replace(Some(error.clone()));
    for (_, reply) in pending {
        let _ = reply.send(Err(error.clone()));
    }
}

async fn write_frames(
    mut stdin: impl AsyncWrite + Unpin,
    mut writes: mpsc::Receiver<WriteFrame>,
    cancel: &CancellationToken,
) -> HostLinkError {
    while let Some(frame) = tokio::select! {
        biased;
        () = cancel.cancelled() => return HostLinkError::Closed,
        frame = writes.recv() => frame,
    } {
        if frame.cancel.is_cancelled() {
            continue;
        }
        // 如果取消中断了写入，必须关闭管道，防止残缺帧与下一帧拼接。
        let written = tokio::select! {
            biased;
            () = cancel.cancelled() => return HostLinkError::Closed,
            () = frame.cancel.cancelled() => return HostLinkError::Cancelled,
            written = async {
                stdin.write_all(frame.line.as_bytes()).await?;
                stdin.flush().await
            } => written,
        };
        if written.is_err() {
            return HostLinkError::Io;
        }
    }
    HostLinkError::Closed
}
