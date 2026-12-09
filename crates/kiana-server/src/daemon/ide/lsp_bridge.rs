//! Serves IDE language-server requests over a workspace-scoped WebSocket.

mod diagnostics;
mod requests;
mod wire;
mod workspace;

use std::sync::Arc;
use std::time::Duration;

use futures::stream::FuturesUnordered;
use futures::{SinkExt, StreamExt};
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use kiana_session::agent_session::AgentSession;
use serde_json::Value;
use tokio::sync::Semaphore;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use crate::daemon::{ServerBody, body::read_rpc_body, control::json_status, full_body};

use super::super::{Transport, is_websocket_upgrade};
use super::{Ide, IdeError, Space};
use diagnostics::SocketDiagnostics;
use requests::Call;
use wire::{BridgeError, handshake, response_id, success, valid_frame};
use workspace::{Workspace, Workspaces};

const SOCKET_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONCURRENT: usize = 8;
const MAX_QUEUED: usize = 32;

type Socket = WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>;

#[derive(Clone)]
pub(in crate::daemon) struct LspBridge {
    workspaces: Arc<Workspaces>,
    admitted: Arc<Semaphore>,
    active: Arc<Semaphore>,
}

impl LspBridge {
    pub(in crate::daemon) fn new(session: &AgentSession) -> Self {
        Self {
            workspaces: Arc::new(Workspaces::new(session)),
            admitted: Arc::new(Semaphore::new(MAX_CONCURRENT + MAX_QUEUED)),
            active: Arc::new(Semaphore::new(MAX_CONCURRENT)),
        }
    }

    pub(in crate::daemon) fn upgrade(
        &self,
        ide: &Ide,
        space_id: &str,
        request: Request<Incoming>,
        transport: Transport,
        shutdown: CancellationToken,
    ) -> Response<ServerBody> {
        let space = match trusted_space(ide, space_id) {
            Ok(space) => space,
            Err(error) => return error.into_response(),
        };
        if !is_websocket_upgrade(&request) {
            return IdeError::invalid("LSP requires a WebSocket upgrade").into_response();
        }
        let bridge = self.clone();
        let default = space_id == ide.default_space_id();
        let cancel = shutdown.child_token();
        transport.upgrade_websocket(request, shutdown, move |socket| async move {
            bridge.connect(socket, space, default, cancel).await;
        })
    }

    pub(in crate::daemon) async fn request(
        &self,
        ide: &Ide,
        space_id: &str,
        request: Request<Incoming>,
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> Response<ServerBody> {
        let space = match trusted_space(ide, space_id) {
            Ok(space) => space,
            Err(error) => return error.into_response(),
        };
        let body = match read_rpc_body(request.into_body(), cancel, timeout).await {
            Ok(body) => body,
            Err(response) => return *response,
        };
        let value: Value = match serde_json::from_slice(&body) {
            Ok(value) => value,
            Err(_) => return BridgeError::PARSE.http(Value::Null),
        };
        let frame = value.get("request").unwrap_or(&value);
        let fallback = value.get("uri").and_then(Value::as_str);
        let id = response_id(frame);
        let call = match Call::parse(&space, frame, fallback) {
            Ok(call) => call,
            Err(error) => return error.http(id),
        };
        let workspace = self
            .workspaces
            .get(&space, space_id == ide.default_space_id());
        match self
            .dispatch(workspace.as_deref(), &space, call, None, cancel)
            .await
        {
            Ok(_) if frame.get("id").is_none() => Response::builder()
                .status(StatusCode::NO_CONTENT)
                .body(full_body(hyper::body::Bytes::new()))
                .expect("valid LSP response"),
            Ok(value) => json_status(StatusCode::OK, &success(id, value)),
            Err(error) => error.http(id),
        }
    }

    async fn connect(
        &self,
        mut socket: Socket,
        space: Arc<Space>,
        default: bool,
        cancel: CancellationToken,
    ) {
        let _cancel_on_close = cancel.clone().drop_guard();
        let Ok(Some(initial)) = tokio::time::timeout(SOCKET_TIMEOUT, receive(&mut socket)).await
        else {
            return;
        };
        let id = initial.as_ref().map_or(Value::Null, response_id);
        let (fallback, mut next) = match initial.and_then(|frame| handshake(&space, frame)) {
            Ok(opened) => opened,
            Err(error) => {
                let _ = send(&mut socket, error.rpc(id)).await;
                return;
            }
        };
        let workspace = self.workspaces.get(&space, default);
        let mut diagnostics = SocketDiagnostics::new(workspace.as_deref());
        let mut pending = FuturesUnordered::new();
        loop {
            if let Some(frame) = next.take() {
                if requests::is_sync(&frame) {
                    if let Some(response) = self
                        .ws_frame(
                            workspace.as_deref(),
                            &space,
                            &fallback,
                            frame,
                            Some(&mut diagnostics),
                            &cancel,
                        )
                        .await
                        && !send(&mut socket, response).await
                    {
                        break;
                    }
                } else {
                    pending.push(self.ws_frame(
                        workspace.as_deref(),
                        &space,
                        &fallback,
                        frame,
                        None,
                        &cancel,
                    ));
                }
            }
            tokio::select! {
                response = pending.next(), if !pending.is_empty() => {
                    if let Some(Some(response)) = response
                        && !send(&mut socket, response).await
                    {
                        break;
                    }
                }
                report = diagnostics.next() => {
                    if space.trusted() && !send(&mut socket, report).await {
                        break;
                    }
                }
                received = receive(&mut socket), if pending.len() < MAX_CONCURRENT => {
                    match received {
                        Some(Ok(frame)) => next = Some(frame),
                        Some(Err(error)) if send(&mut socket, error.rpc(Value::Null)).await => {},
                        _ => break,
                    }
                }
            }
        }
    }

    async fn ws_frame(
        &self,
        workspace: Option<&Workspace>,
        space: &Space,
        fallback: &str,
        frame: Value,
        diagnostics: Option<&mut SocketDiagnostics>,
        cancel: &CancellationToken,
    ) -> Option<Value> {
        if frame.get("id").is_none() && valid_frame(&frame) {
            if requests::is_sync(&frame)
                && let Ok(call) = Call::parse(space, &frame, Some(fallback))
            {
                let _ = self
                    .dispatch(workspace, space, call, diagnostics, cancel)
                    .await;
            }
            return None;
        }
        let id = response_id(&frame);
        let result = match Call::parse(space, &frame, Some(fallback)) {
            Ok(call) => {
                self.dispatch(workspace, space, call, diagnostics, cancel)
                    .await
            }
            Err(error) => Err(error),
        };
        Some(match result {
            Ok(value) => success(id, value),
            Err(error) => error.rpc(id),
        })
    }

    async fn dispatch(
        &self,
        workspace: Option<&Workspace>,
        space: &Space,
        call: Call<'_>,
        diagnostics: Option<&mut SocketDiagnostics>,
        cancel: &CancellationToken,
    ) -> Result<Value, BridgeError> {
        let _admitted = self
            .admitted
            .try_acquire()
            .map_err(|_| BridgeError::UNAVAILABLE)?;
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(BridgeError::UNAVAILABLE),
            result = async {
                let _active = self.active.acquire().await.map_err(|_| BridgeError::UNAVAILABLE)?;
                let workspace = workspace.ok_or(BridgeError::UNAVAILABLE)?;
                call.execute(space, workspace, diagnostics, cancel).await
            } => result,
        }
    }
}

fn trusted_space(ide: &Ide, space_id: &str) -> Result<Arc<Space>, IdeError> {
    let space = ide.space(space_id)?;
    if !space.trusted() {
        return Err(IdeError::new(
            StatusCode::FORBIDDEN,
            "E_WORKSPACE_UNTRUSTED",
            "Language servers require a trusted workspace",
        ));
    }
    Ok(space)
}

async fn receive(socket: &mut Socket) -> Option<Result<Value, BridgeError>> {
    while let Some(Ok(message)) = socket.next().await {
        match message {
            Message::Text(text) => {
                return Some(serde_json::from_str(&text).map_err(|_| BridgeError::PARSE));
            }
            Message::Binary(_) => return Some(Err(BridgeError::INVALID_FRAME)),
            Message::Close(_) => return None,
            _ => {}
        }
    }
    None
}

async fn send(socket: &mut Socket, value: Value) -> bool {
    let text = kiana_json::js_object::stringify(&value);
    tokio::time::timeout(SOCKET_TIMEOUT, socket.send(Message::Text(text.into())))
        .await
        .is_ok_and(|result| result.is_ok())
}
