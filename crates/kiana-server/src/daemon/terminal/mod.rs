//! Prepares workspace shell launches and allocates pending IDE terminal sessions.

use std::collections::HashMap;
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::daemon::{ServerBody, body::read_rpc_body, control::json_status};

use super::{Transport, ide::Ide, is_websocket_upgrade};

#[cfg(any(target_os = "linux", target_os = "macos"))]
const ATTACH_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_TERMINALS: usize = 16;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod plan;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod pty;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod websocket;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TerminalRequest {
    #[serde(default, deserialize_with = "present_string")]
    cwd: Option<String>,
    cols: NonZeroU16,
    rows: NonZeroU16,
    kind: TerminalKind,
    #[serde(default, deserialize_with = "present_string")]
    task_id: Option<String>,
}

fn present_string<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    String::deserialize(input).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum TerminalKind {
    Shell,
    BgTask,
}

struct PendingTerminal {
    space_id: String,
    expires: Instant,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    plan: plan::LaunchPlan,
    _permit: OwnedSemaphorePermit,
}

pub(super) struct Terminals {
    pending: Mutex<HashMap<Uuid, PendingTerminal>>,
    capacity: Arc<Semaphore>,
}

impl Default for Terminals {
    fn default() -> Self {
        Self {
            pending: Mutex::default(),
            capacity: Arc::new(Semaphore::new(MAX_TERMINALS)),
        }
    }
}

impl Terminals {
    pub(super) async fn create(
        &self,
        ide: &Ide,
        space_id: &str,
        request: Request<Incoming>,
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> Response<ServerBody> {
        let body = match read_rpc_body(request.into_body(), cancel, timeout).await {
            Ok(body) => body,
            Err(response) => return *response,
        };
        let Ok(spec) = serde_json::from_slice::<TerminalRequest>(&body) else {
            return error(
                StatusCode::BAD_REQUEST,
                "E_INVALID_PARAMS",
                "invalid terminal request",
            );
        };
        let (root, cwd) = match ide.resolve_terminal_cwd(space_id, spec.cwd.as_deref()) {
            Ok(paths) => paths,
            Err(error) => return error.into_response(),
        };
        match (&spec.kind, &spec.task_id) {
            (TerminalKind::Shell, None) => {}
            (TerminalKind::BgTask, Some(task_id)) if !task_id.is_empty() => return not_found(),
            _ => {
                return error(
                    StatusCode::BAD_REQUEST,
                    "E_INVALID_PARAMS",
                    "invalid task_id",
                );
            }
        }
        self.purge_expired();
        let Ok(permit) = self.capacity.clone().try_acquire_owned() else {
            return error(
                StatusCode::TOO_MANY_REQUESTS,
                "E_BUSY",
                "terminal capacity reached",
            );
        };
        let pending = match prepare(space_id.into(), root, cwd, spec, permit).await {
            Ok(pending) => pending,
            Err(message) => {
                return error(StatusCode::SERVICE_UNAVAILABLE, "E_UNAVAILABLE", message);
            }
        };
        let id = Uuid::new_v4();
        crate::lock_unpoisoned(&self.pending).insert(id, pending);
        json_status(StatusCode::CREATED, &json!({"terminal_id": id.to_string()}))
    }

    pub(super) fn purge_expired(&self) {
        let now = Instant::now();
        crate::lock_unpoisoned(&self.pending).retain(|_, terminal| terminal.expires > now);
    }

    pub(super) fn upgrade(
        &self,
        space_id: &str,
        terminal_id: &str,
        request: Request<Incoming>,
        transport: Transport,
        shutdown: CancellationToken,
    ) -> Response<ServerBody> {
        if !is_websocket_upgrade(&request) {
            return error(
                StatusCode::BAD_REQUEST,
                "E_INVALID_PARAMS",
                "terminal attachment requires WebSocket upgrade",
            );
        }
        let Ok(id) = Uuid::parse_str(terminal_id) else {
            return not_found();
        };
        self.purge_expired();
        let pending = {
            let mut registry = crate::lock_unpoisoned(&self.pending);
            if registry
                .get(&id)
                .is_none_or(|terminal| terminal.space_id != space_id)
            {
                return not_found();
            }
            registry
                .remove(&id)
                .expect("verified under the registry lock")
        };
        transport.upgrade_websocket(request, shutdown, move |socket| async move {
            connect(pending, socket).await;
        })
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn prepare(
    space_id: String,
    root: std::path::PathBuf,
    cwd: std::path::PathBuf,
    spec: TerminalRequest,
    permit: OwnedSemaphorePermit,
) -> Result<PendingTerminal, &'static str> {
    let plan = tokio::task::spawn_blocking(move || plan::LaunchPlan::new(root, cwd, spec))
        .await
        .map_err(|_| "terminal preparation failed")??;
    Ok(PendingTerminal {
        space_id,
        expires: Instant::now() + ATTACH_TIMEOUT,
        plan,
        _permit: permit,
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
async fn prepare(
    _space_id: String,
    _root: std::path::PathBuf,
    _cwd: std::path::PathBuf,
    spec: TerminalRequest,
    _permit: OwnedSemaphorePermit,
) -> Result<PendingTerminal, &'static str> {
    let _ = (spec.cols, spec.rows);
    Err("sandboxed terminals are unavailable on this platform")
}

type Socket = tokio_tungstenite::WebSocketStream<hyper_util::rt::TokioIo<hyper::upgrade::Upgraded>>;

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn connect(pending: PendingTerminal, socket: Socket) {
    let PendingTerminal { plan, _permit, .. } = pending;
    websocket::connect(plan, socket).await;
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
async fn connect(_pending: PendingTerminal, _socket: Socket) {}

fn not_found() -> Response<ServerBody> {
    error(
        StatusCode::NOT_FOUND,
        "E_NOT_FOUND",
        "terminal or task not found",
    )
}

fn error(status: StatusCode, code: &str, message: &str) -> Response<ServerBody> {
    json_status(status, &json!({"code": code, "message": message}))
}
