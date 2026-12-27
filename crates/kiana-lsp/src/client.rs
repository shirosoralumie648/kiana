//! A single initialized LSP connection over stdio.

mod diagnostics;
mod documents;
mod environment;
mod process;
mod progress;
mod refactor;
mod request;
mod stderr;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::{Mutex as AsyncMutex, broadcast, mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use url::Url;

use diagnostics::DiagnosticStore;
pub use diagnostics::{
    Diagnostic, DiagnosticCode, DiagnosticCodeDescription, DiagnosticRelatedInformation,
    DiagnosticReport, DiagnosticSeverity,
};
use documents::DocumentStore;
pub use documents::{DEFAULT_OPEN_DOCUMENT_LIMIT, FileChangeKind};
use process::Process;
pub(crate) use progress::ProgressTracker;
use progress::Registrations;
pub use progress::{ProgressToken, WorkDoneProgress};
pub use refactor::PrepareRenameResult;

use crate::jsonrpc::{self, FrameError};
use crate::normalize::{Position, Range};
use crate::{LspError, LspServerConfig, ProcessDiagnostics};

/// Full or incremental UTF-16 document change matching LSP `TextDocumentContentChangeEvent`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct TextDocumentChange {
    #[serde(default)]
    pub range: Option<Range>,
    pub text: String,
}

pub(in crate::client) fn apply_text_changes(buffer: &mut String, changes: &[TextDocumentChange]) {
    for change in changes {
        match change.range {
            None => {
                buffer.clear();
                buffer.push_str(&change.text);
            }
            Some(range) => {
                let start = utf16_offset(buffer, range.start);
                let end = utf16_offset(buffer, range.end).max(start);
                buffer.replace_range(start..end, &change.text);
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(in crate::client) struct EndPosition {
    pub(in crate::client) line: usize,
    pub(in crate::client) character: usize,
}

impl EndPosition {
    pub(in crate::client) fn of(text: &str) -> Self {
        let mut end = Self::default();
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '\r' | '\n' => {
                    if ch == '\r' && chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    end.line += 1;
                    end.character = 0;
                }
                _ => end.character += ch.len_utf16(),
            }
        }
        end
    }
}

fn utf16_offset(text: &str, position: Position) -> usize {
    let mut line = 0u32;
    let mut utf16_col = 0u32;
    let mut chars = text.char_indices().peekable();
    while let Some((byte_idx, ch)) = chars.next() {
        if line == position.line {
            if utf16_col >= position.character || ch == '\r' || ch == '\n' {
                return byte_idx;
            }
            utf16_col += ch.len_utf16() as u32;
        } else if ch == '\r' {
            if chars.peek().is_some_and(|(_, next)| *next == '\n') {
                chars.next();
            }
            line += 1;
            utf16_col = 0;
        } else if ch == '\n' {
            line += 1;
            utf16_col = 0;
        }
    }
    text.len()
}

type RpcResult = Result<Value, LspError>;

/// An unsolicited JSON-RPC notification received from the language server.
#[derive(Debug, Clone)]
pub struct LspNotification {
    pub method: String,
    pub params: Value,
}

/// Shareable stdio client for a single language-server process and its document state.
#[derive(Clone)]
pub struct LspClient {
    inner: Arc<ClientInner>,
}

struct ClientInner {
    config: LspServerConfig,
    root: PathBuf,
    project_root: PathBuf,
    server_capabilities: Value,
    connection: Arc<Connection>,
    documents: DocumentStore,
    shutdown_lock: AsyncMutex<()>,
}

impl LspClient {
    /// Starts the configured command and completes the LSP handshake.
    pub async fn start(config: LspServerConfig, workspace_root: &Path) -> Result<Self, LspError> {
        Self::start_with_cancellation(
            config,
            workspace_root,
            workspace_root,
            &CancellationToken::new(),
            Arc::default(),
            &[],
        )
        .await
    }

    async fn initialize(
        &mut self,
        root_uri: &Url,
        cancellation: &CancellationToken,
    ) -> Result<(), LspError> {
        let mut params = json!({
            "processId": std::process::id(),
            "rootUri": root_uri.as_str(),
            "workspaceFolders": self.inner.connection.workspace_folders,
            "capabilities": {
                "textDocument": {
                    "definition": { "linkSupport": true },
                    "implementation": { "linkSupport": true },
                    "typeDefinition": { "linkSupport": true },
                    "rename": { "prepareSupport": true },
                    "codeAction": {
                        "codeActionLiteralSupport": { "codeActionKind": { "valueSet": [
                            "", "quickfix", "refactor", "refactor.extract", "refactor.inline",
                            "refactor.rewrite", "source", "source.organizeImports", "source.fixAll"
                        ] } },
                        "dataSupport": true,
                        "resolveSupport": { "properties": ["edit"] },
                        "isPreferredSupport": true,
                        "disabledSupport": true,
                    },
                    "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                    "callHierarchy": {},
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "publishDiagnostics": {
                        "versionSupport": true, "relatedInformation": true,
                        "codeDescriptionSupport": true, "tagSupport": { "valueSet": [1, 2] },
                    },
                    "diagnostic": {},
                    "synchronization": { "didSave": true },
                },
                "workspace": {
                    "workspaceFolders": true, "configuration": true,
                    "workspaceEdit": { "documentChanges": true, "failureHandling": "textOnlyTransactional" },
                    "didChangeWatchedFiles": { "dynamicRegistration": true, "relativePatternSupport": true },
                    "fileOperations": { "dynamicRegistration": true, "didCreate": true, "didDelete": true },
                },
                "window": { "workDoneProgress": true },
                "general": { "positionEncodings": ["utf-16"] },
            },
        });
        if let Some(options) = &self.inner.config.initialization_options {
            params["initializationOptions"] = options.clone();
        }
        let response = self
            .request_inner(
                "initialize",
                params,
                cancellation,
                self.inner.config.startup_timeout,
            )
            .await?;
        if cancellation.is_cancelled() {
            return Err(LspError::Cancelled);
        }
        let capabilities = response
            .get("capabilities")
            .filter(|value| value.is_object())
            .ok_or_else(|| LspError::InvalidResponse {
                method: "initialize",
                message: "missing server capabilities".to_owned(),
            })?;
        if !capabilities["positionEncoding"].is_null()
            && capabilities["positionEncoding"] != "utf-16"
        {
            return Err(LspError::InvalidResponse {
                method: "initialize",
                message: "the server selected a position encoding other than UTF-16".to_owned(),
            });
        }
        Arc::get_mut(&mut self.inner)
            .expect("client is never shared before initialization")
            .server_capabilities = capabilities.clone();
        self.notify("initialized", json!({}))?;
        if let Some(settings) = &self.inner.config.settings {
            self.notify(
                "workspace/didChangeConfiguration",
                json!({"settings": settings}),
            )?;
        }
        Ok(())
    }

    /// Returns the capabilities advertised by the server during initialization.
    pub fn server_capabilities(&self) -> &Value {
        &self.inner.server_capabilities
    }

    /// Returns a snapshot of tracked server work-progress items.
    pub fn work_done_progress(&self) -> Vec<WorkDoneProgress> {
        self.inner.connection.progress.snapshot()
    }

    pub(crate) fn dynamic_registrations(&self, method: &str) -> Vec<Value> {
        self.inner.connection.registrations.options(method)
    }

    pub(crate) fn touch(&self) {
        *crate::lock_unpoisoned(&self.inner.connection.last_activity) = Instant::now();
    }

    pub(crate) fn is_idle(&self, idle_for: Duration) -> bool {
        Arc::strong_count(&self.inner) == 1
            && !self.has_any_unsaved_documents()
            && crate::lock_unpoisoned(&self.inner.connection.state)
                .pending
                .is_empty()
            && crate::lock_unpoisoned(&self.inner.connection.last_activity).elapsed() >= idle_for
    }

    pub(crate) fn refresh_configuration(&self) -> Result<(), LspError> {
        self.notify(
            "workspace/didChangeConfiguration",
            json!({"settings": self.inner.config.settings}),
        )
    }

    /// Subscribes to subsequent server notifications on the client's broadcast channel.
    pub fn subscribe_notifications(&self) -> broadcast::Receiver<LspNotification> {
        self.inner.connection.notifications.subscribe()
    }

    /// Returns the server process ID while its child handle is live.
    pub fn pid(&self) -> Option<u32> {
        self.inner.connection.process.pid()
    }

    /// Checks the OS child handle and reaps an exited child.
    pub fn try_wait(&self) -> Result<Option<ExitStatus>, LspError> {
        self.inner
            .connection
            .process
            .try_wait()
            .map_err(|error| LspError::io("check server process", error))
    }

    /// Waits for the server process to exit and returns the recorded status.
    pub async fn wait_for_exit(&self) -> Result<ExitStatus, LspError> {
        self.inner.connection.process.outcome().await
    }

    /// Returns the latest bounded server stderr and any observed process exit status.
    pub fn process_diagnostics(&self) -> ProcessDiagnostics {
        self.inner.connection.process.diagnostics()
    }

    pub(crate) fn last_request_timeout(&self) -> Option<LspError> {
        crate::lock_unpoisoned(&self.inner.connection.last_request_timeout).clone()
    }

    /// Resolves a document path against the client root and converts it to a file URI.
    pub fn document_uri(&self, path: &Path) -> Result<Url, LspError> {
        file_uri(&self.inner.root.join(path))
    }

    /// Sends shutdown and exit within the same deadline, then forcibly reaps if needed.
    pub async fn shutdown(&self) -> Result<(), LspError> {
        let _guard = self.inner.shutdown_lock.lock().await;
        if self.try_wait()?.is_some() || self.disconnect_error().is_some() {
            self.wait_for_exit().await?;
            return Ok(());
        }
        let _stop_on_drop = StopOnDrop(&self.inner.connection);

        let timeout = self.inner.config.shutdown_timeout;
        let graceful = async {
            let result = self
                .request_inner("shutdown", Value::Null, &CancellationToken::new(), timeout)
                .await;
            if !matches!(result, Err(LspError::Timeout { .. })) {
                self.inner.connection.send_exit()?;
                let status = self.wait_for_exit().await?;
                if !status.success() {
                    return Err(self.inner.connection.process_exited());
                }
            }
            result.map(|_| ())
        };
        let result = tokio::time::timeout(timeout, graceful)
            .await
            .unwrap_or_else(|_| Err(LspError::timeout("shutdown", timeout)));
        if let Err(error) = result {
            self.inner.connection.stop.cancel();
            self.wait_for_exit().await?;
            return Err(if matches!(error, LspError::Timeout { .. }) {
                self.request_timed_out("shutdown", timeout)
            } else {
                error
            });
        }
        Ok(())
    }

    pub(crate) fn disconnect_error(&self) -> Option<LspError> {
        crate::lock_unpoisoned(&self.inner.connection.state)
            .error
            .clone()
    }

    pub(crate) fn disconnect_failure(&self) -> Option<(LspError, Instant)> {
        let state = crate::lock_unpoisoned(&self.inner.connection.state);
        Some((state.error.clone()?, state.closed_at?))
    }
}

impl Drop for ClientInner {
    fn drop(&mut self) {
        self.connection.stop.cancel();
        // Trigger termination even if the runtime drops the monitor before it can reap.
        let _ = self.connection.process.start_kill();
    }
}

fn file_uri(path: &Path) -> Result<Url, LspError> {
    Url::from_file_path(path).map_err(|()| LspError::InvalidFilePath {
        path: path.to_owned(),
    })
}

fn rpc_message(method: &str, params: Value) -> Value {
    let mut message = json!({ "jsonrpc": "2.0", "method": method });
    if !params.is_null() {
        message["params"] = params;
    }
    message
}

struct StopOnDrop<'a>(&'a Connection);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.stop.cancel();
    }
}

enum Outbound {
    Frame(Vec<u8>),
    Exit(Vec<u8>),
}

type Waiter = oneshot::Sender<RpcResult>;

struct Connection {
    command: String,
    process: Process,
    workspace_folders: Value,
    settings: Option<Value>,
    next_id: AtomicU64,
    writer: mpsc::UnboundedSender<Outbound>,
    state: Mutex<ConnectionState>,
    closed: CancellationToken,
    stop: CancellationToken,
    broken_pipe: CancellationToken,
    last_request_timeout: Mutex<Option<LspError>>,
    notifications: broadcast::Sender<LspNotification>,
    diagnostics: DiagnosticStore,
    progress: Arc<ProgressTracker>,
    registrations: Registrations,
    last_activity: Mutex<Instant>,
}

#[derive(Default)]
struct ConnectionState {
    pending: HashMap<u64, Waiter>,
    error: Option<LspError>,
    closed_at: Option<Instant>,
    expecting_exit: bool,
}

impl Connection {
    fn enqueue(&self, message: &Value, request: Option<(u64, Waiter)>) -> Result<(), LspError> {
        let frame =
            jsonrpc::encode(message).map_err(|error| LspError::Protocol(error.to_string()))?;
        let mut state = crate::lock_unpoisoned(&self.state);
        self.check_writable(&state)?;
        *crate::lock_unpoisoned(&self.last_activity) = Instant::now();
        // Register the waiter and enqueue under the same lock observed by the reader and closer.
        if let Some((id, sender)) = request {
            state.pending.insert(id, sender);
        }
        self.writer.send(Outbound::Frame(frame)).map_err(|_| {
            let error = self.process_exited();
            self.close_locked(&mut state, error.clone());
            error
        })
    }

    fn send_exit(&self) -> Result<(), LspError> {
        let frame = jsonrpc::encode(&rpc_message("exit", Value::Null))
            .map_err(|error| LspError::Protocol(error.to_string()))?;
        let mut state = crate::lock_unpoisoned(&self.state);
        self.check_writable(&state)?;
        state.expecting_exit = true;
        self.writer
            .send(Outbound::Exit(frame))
            .map_err(|_| self.process_exited())
    }

    fn check_writable(&self, state: &ConnectionState) -> Result<(), LspError> {
        if let Some(error) = &state.error {
            return Err(error.clone());
        }
        if state.expecting_exit {
            return Err(self.process_exited());
        }
        Ok(())
    }

    fn close(&self, error: LspError) {
        self.close_locked(&mut crate::lock_unpoisoned(&self.state), error);
    }

    fn close_locked(&self, state: &mut ConnectionState, error: LspError) {
        if state.error.is_some() {
            return;
        }
        state.error = Some(error.clone());
        state.closed_at = Some(Instant::now());
        for (_, waiter) in state.pending.drain() {
            let _ = waiter.send(Err(error.clone()));
        }
        self.closed.cancel();
    }

    fn process_exited(&self) -> LspError {
        let diagnostics = self.process.diagnostics();
        LspError::ProcessExited {
            command: self.command.clone(),
            status: diagnostics.exit_status,
            stderr_tail: diagnostics.stderr_tail,
        }
    }

    fn closed_error(&self) -> LspError {
        crate::lock_unpoisoned(&self.state)
            .error
            .clone()
            .unwrap_or_else(|| self.process_exited())
    }

    fn pipe_closed(&self) {
        // Let the watcher collect the actual exit status and stderr before publishing an error.
        // Graceful shutdown keeps its own deadline when the child closes pipes after `exit`.
        if !crate::lock_unpoisoned(&self.state).expecting_exit {
            self.broken_pipe.cancel();
        }
    }

    fn route(&self, message: Value) -> Option<Value> {
        if message["jsonrpc"] != "2.0" {
            return None;
        }
        let id = message.get("id");
        if let Some(method) = message["method"].as_str() {
            let params = &message["params"];
            return match id {
                Some(id) => Some(self.server_request(id, method, params)),
                None => {
                    if method == "textDocument/publishDiagnostics" {
                        self.diagnostics.publish(params);
                    }
                    if method == "$/progress" {
                        self.progress.update(params);
                        *crate::lock_unpoisoned(&self.last_activity) = Instant::now();
                    }
                    let _ = self.notifications.send(LspNotification {
                        method: method.to_owned(),
                        params: params.clone(),
                    });
                    None
                }
            };
        }
        if let Some(id) = id.and_then(Value::as_u64) {
            let waiter = crate::lock_unpoisoned(&self.state).pending.remove(&id);
            if let Some(waiter) = waiter {
                let _ = waiter.send(response(message));
            }
        }
        None
    }

    fn server_request(&self, id: &Value, method: &str, params: &Value) -> Value {
        let result = match method {
            "workspace/configuration" => params["items"].as_array().map_or(Value::Null, |items| {
                Value::Array(
                    items
                        .iter()
                        .map(|item| self.configuration_section(item))
                        .collect(),
                )
            }),
            "workspace/workspaceFolders" => self.workspace_folders.clone(),
            "window/workDoneProgress/create" => {
                if !self.progress.create(&params["token"]) {
                    return json!({"jsonrpc": "2.0", "id": id,
                        "error": {"code": -32602, "message": "Invalid or duplicate progress token"}});
                }
                Value::Null
            }
            "client/registerCapability" => {
                self.registrations.register(params);
                Value::Null
            }
            "client/unregisterCapability" => {
                self.registrations.unregister(params);
                Value::Null
            }
            _ => {
                return json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": "Method not found" },
                });
            }
        };
        json!({ "jsonrpc": "2.0", "id": id, "result": result })
    }
    fn configuration_section(&self, item: &Value) -> Value {
        let Some(settings) = &self.settings else {
            return Value::Null;
        };
        let Some(section) = item["section"]
            .as_str()
            .filter(|section| !section.is_empty())
        else {
            return settings.clone();
        };
        section
            .split('.')
            .try_fold(settings, |value, key| value.get(key))
            .cloned()
            .unwrap_or(Value::Null)
    }
}

fn response(mut message: Value) -> RpcResult {
    if let Some(error) = message.get_mut("error") {
        return Err(LspError::Rpc {
            code: error["code"]
                .as_i64()
                .ok_or_else(|| LspError::Protocol("invalid JSON-RPC error code".to_owned()))?,
            message: error["message"]
                .as_str()
                .ok_or_else(|| LspError::Protocol("invalid JSON-RPC error message".to_owned()))?
                .to_owned(),
            data: error
                .as_object_mut()
                .and_then(|object| object.remove("data")),
        });
    }
    message
        .as_object_mut()
        .and_then(|object| object.remove("result"))
        .ok_or_else(|| LspError::Protocol("JSON-RPC response has no result or error".to_owned()))
}

async fn read_frames(stdout: ChildStdout, connection: Arc<Connection>) {
    let mut reader = BufReader::new(stdout);
    loop {
        let message = tokio::select! {
            biased;
            () = connection.closed.cancelled() => return,
            result = jsonrpc::read(&mut reader) => match result {
                Ok(Some(message)) => message,
                Ok(None) | Err(FrameError::Io(_)) => {
                    connection.pipe_closed();
                    return;
                }
                Err(error) => {
                    connection.close(LspError::Protocol(error.to_string()));
                    return;
                }
            },
        };

        if let Some(reply) = connection.route(message)
            && let Err(error) = connection.enqueue(&reply, None)
        {
            if matches!(error, LspError::Protocol(_)) {
                connection.close(error);
            }
            return;
        }
    }
}

async fn write_frames(
    stdin: ChildStdin,
    connection: Arc<Connection>,
    mut frames: mpsc::UnboundedReceiver<Outbound>,
) {
    let write = async {
        // Release the pipe when writing ends so the child can observe EOF before exiting.
        let mut stdin = stdin;
        while let Some(frame) = frames.recv().await {
            match frame {
                Outbound::Frame(bytes) => stdin.write_all(&bytes).await?,
                Outbound::Exit(bytes) => {
                    stdin.write_all(&bytes).await?;
                    stdin.shutdown().await?;
                    break;
                }
            }
        }
        Ok::<(), std::io::Error>(())
    };
    tokio::select! {
        biased;
        () = connection.closed.cancelled() => {}
        _ = write => {
            connection.pipe_closed();
            // Keep the receiver alive until the watcher has published the terminal error.
            connection.closed.cancelled().await;
        }
    }
}
