//! A single initialized LSP connection. Run its futures on a Tokio LocalSet.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::{Future, poll_fn};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::jsonrpc::{self, FrameError};
use crate::{LspError, LspOperation, LspResponse, LspServerConfig};

type RpcResult = Result<Value, LspError>;

#[derive(Debug, Clone)]
pub struct LspNotification {
    pub method: String,
    pub params: Value,
}

pub struct LspClient {
    config: LspServerConfig,
    root: PathBuf,
    server_capabilities: Value,
    process: Rc<Process>,
    connection: Rc<Connection>,
    writer: mpsc::UnboundedSender<Vec<u8>>,
    opened: RefCell<HashMap<Url, i32>>,
    shutdown_lock: Mutex<()>,
}

impl LspClient {
    /// Starts the configured command and completes the LSP handshake on the current LocalSet.
    pub async fn start(config: LspServerConfig, workspace_root: &Path) -> Result<Self, LspError> {
        let root = std::path::absolute(workspace_root)
            .map_err(|error| LspError::io("resolve workspace root", error))?;
        let root_uri = file_uri(&root)?;
        let workspace_folders = json!([{
            "uri": root_uri.as_str(),
            "name": root.file_name().map_or_else(|| root.display().to_string(), |name| {
                name.to_string_lossy().into_owned()
            }),
        }]);
        let mut child = Command::new(&config.command)
            .args(&config.args)
            .envs(&config.env)
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound && root.is_dir() {
                    return LspError::ServerNotFound {
                        command: config.command.clone(),
                    };
                }
                LspError::io("spawn server", error)
            })?;
        let stdin = child.stdin.take().expect("piped server stdin");
        let stdout = child.stdout.take().expect("piped server stdout");
        let process = Rc::new(Process {
            child: RefCell::new(child),
            result: RefCell::new(None),
            finished: CancellationToken::new(),
        });
        let connection = Rc::new(Connection {
            command: config.command.clone(),
            workspace_folders,
            next_id: Cell::new(1),
            pending: RefCell::new(HashMap::new()),
            error: RefCell::new(None),
            closed: CancellationToken::new(),
            expecting_exit: Cell::new(false),
            notifications: broadcast::channel(64).0,
        });
        let (writer, frames) = mpsc::unbounded_channel();
        tokio::task::spawn_local(read_frames(stdout, Rc::clone(&connection), writer.clone()));
        tokio::task::spawn_local(write_frames(stdin, Rc::clone(&connection), frames));
        tokio::task::spawn_local(watch_process(Rc::clone(&process), Rc::clone(&connection)));

        let mut client = Self {
            config,
            root,
            server_capabilities: Value::Null,
            process,
            connection,
            writer,
            opened: RefCell::new(HashMap::new()),
            shutdown_lock: Mutex::new(()),
        };
        let result = client
            .request_inner(
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "rootUri": root_uri.as_str(),
                    "workspaceFolders": client.connection.workspace_folders,
                    "capabilities": {
                        "textDocument": {
                            "definition": { "linkSupport": true },
                            "implementation": { "linkSupport": true },
                            "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                            "hover": { "contentFormat": ["markdown", "plaintext"] },
                        },
                        "workspace": { "workspaceFolders": true }
                    },
                }),
                &CancellationToken::new(),
                client.config.startup_timeout,
            )
            .await
            .and_then(|result| {
                let capabilities = result.get("capabilities").filter(|value| value.is_object());
                match capabilities {
                    Some(capabilities) => {
                        client.server_capabilities = capabilities.clone();
                        client.notify("initialized", json!({}))
                    }
                    None => Err(LspError::InvalidResponse {
                        method: "initialize",
                        message: "missing server capabilities".to_owned(),
                    }),
                }
            });
        if let Err(error) = result {
            client.connection.close(error.clone());
            let _ = client.wait_for_exit().await;
            return Err(error);
        }
        Ok(client)
    }

    pub fn server_capabilities(&self) -> &Value {
        &self.server_capabilities
    }

    pub fn subscribe_notifications(&self) -> broadcast::Receiver<LspNotification> {
        self.connection.notifications.subscribe()
    }

    pub fn pid(&self) -> Option<u32> {
        self.process.child.borrow().id()
    }

    /// Checks the OS child handle and reaps an exited child.
    pub fn try_wait(&self) -> Result<Option<ExitStatus>, LspError> {
        let status = self
            .process
            .child
            .borrow_mut()
            .try_wait()
            .map_err(|error| LspError::io("check server process", error))?;
        if let Some(status) = status {
            self.connection
                .close(self.connection.process_exited(Some(status)));
        }
        Ok(status)
    }

    pub async fn wait_for_exit(&self) -> Result<ExitStatus, LspError> {
        self.process.finished.cancelled().await;
        self.process
            .result
            .borrow()
            .clone()
            .expect("monitor records the result before notifying")
    }

    pub fn document_uri(&self, path: &Path) -> Result<Url, LspError> {
        file_uri(&self.root.join(path))
    }

    pub fn document_version(&self, uri: &Url) -> Option<i32> {
        self.opened.borrow().get(uri).copied()
    }

    /// Sends didOpen with version 1 once per URI in this connection.
    pub async fn open_document(
        &self,
        path: &Path,
        cancellation: &CancellationToken,
    ) -> Result<Url, LspError> {
        if cancellation.is_cancelled() {
            return Err(LspError::Cancelled);
        }
        let path = self.root.join(path);
        let uri = file_uri(&path)?;
        if self.opened.borrow().contains_key(&uri) {
            return Ok(uri);
        }
        let text = tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(LspError::Cancelled),
            () = self.connection.closed.cancelled() => return Err(self.connection.closed_error()),
            result = tokio::fs::read_to_string(&path) => {
                result.map_err(|error| LspError::io("read document", error))?
            }
        };
        // Only one caller can enqueue didOpen even when concurrent callers read the same file.
        let mut opened = self.opened.borrow_mut();
        if let std::collections::hash_map::Entry::Vacant(entry) = opened.entry(uri.clone()) {
            let version = 1;
            self.notify(
                "textDocument/didOpen",
                json!({
                    "textDocument": {
                        "uri": uri.as_str(),
                        "languageId": self.config.language_id(&path),
                        "version": version,
                        "text": text,
                    },
                }),
            )?;
            entry.insert(version);
        }
        Ok(uri)
    }

    /// Sends a raw request for an already-open document or a workspace-level operation.
    pub async fn request(
        &self,
        method: &str,
        params: Value,
        cancellation: &CancellationToken,
    ) -> RpcResult {
        self.request_inner(method, params, cancellation, self.config.request_timeout)
            .await
    }

    /// Opens the file before sending the request. Params are passed through to the server.
    pub async fn request_for_file(
        &self,
        path: &Path,
        method: &str,
        params: Value,
        cancellation: &CancellationToken,
    ) -> RpcResult {
        self.open_document(path, cancellation).await?;
        self.request(method, params, cancellation).await
    }

    pub async fn request_operation(
        &self,
        path: &Path,
        operation: LspOperation,
        params: Value,
        cancellation: &CancellationToken,
    ) -> Result<LspResponse, LspError> {
        let uri = self.open_document(path, cancellation).await?;
        let response = self
            .request(operation.method(), params, cancellation)
            .await?;
        operation.normalize(response, uri.as_str())
    }

    /// Sends shutdown and exit within the same deadline, then forcibly reaps if needed.
    pub async fn shutdown(&self) -> Result<(), LspError> {
        let _guard = self.shutdown_lock.lock().await;
        if self.disconnect_error()?.is_some() {
            self.wait_for_exit().await?;
            return Ok(());
        }
        let _stop_on_drop = StopOnDrop(&self.connection);

        let timeout = self.config.shutdown_timeout;
        let graceful = async {
            let result = self
                .request_inner("shutdown", Value::Null, &CancellationToken::new(), timeout)
                .await;
            if !matches!(result, Err(LspError::Timeout { .. })) {
                self.connection.expecting_exit.set(true);
                self.notify("exit", Value::Null)?;
                let status = self.wait_for_exit().await?;
                if !status.success() {
                    return Err(self.connection.process_exited(Some(status)));
                }
            }
            result.map(|_| ())
        };
        let result = tokio::time::timeout(timeout, graceful)
            .await
            .unwrap_or_else(|_| Err(LspError::timeout("shutdown", timeout)));
        if let Err(error) = result {
            self.connection.close(error.clone());
            self.wait_for_exit().await?;
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn disconnect_error(&self) -> Result<Option<LspError>, LspError> {
        self.try_wait()?;
        Ok(self.connection.error.borrow().clone())
    }

    async fn request_inner(
        &self,
        method: &str,
        params: Value,
        cancellation: &CancellationToken,
        timeout: Duration,
    ) -> RpcResult {
        if cancellation.is_cancelled() {
            return Err(LspError::Cancelled);
        }
        let id = self.connection.next_id.get();
        // The serializer writes JSON numbers with JS precision. Never reuse or round a request ID.
        if id > (1 << 53) - 1 {
            return Err(LspError::Protocol("request IDs exhausted".to_owned()));
        }
        self.connection.next_id.set(id + 1);

        let mut message = rpc_message(method, params);
        message["id"] = json!(id);
        let (sender, receiver) = oneshot::channel();
        self.send(&message)?;
        self.connection.pending.borrow_mut().insert(id, sender);
        let _pending = Pending { client: self, id };

        tokio::select! {
            biased;
            result = receiver => result.unwrap_or_else(|_| Err(self.connection.closed_error())),
            () = cancellation.cancelled() => Err(LspError::Cancelled),
            () = tokio::time::sleep(timeout) => Err(LspError::timeout(method, timeout)),
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<(), LspError> {
        self.send(&rpc_message(method, params))
    }

    fn send(&self, message: &Value) -> Result<(), LspError> {
        if let Some(error) = self.connection.error.borrow().as_ref() {
            return Err(error.clone());
        }
        let frame =
            jsonrpc::encode(message).map_err(|error| LspError::Protocol(error.to_string()))?;
        self.writer
            .send(frame)
            .map_err(|_| self.connection.closed_error())
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        self.connection.close(self.connection.process_exited(None));
        // Trigger termination even if the LocalSet is dropped before its monitor runs again.
        let _ = self.process.child.borrow_mut().start_kill();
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

struct Pending<'a> {
    client: &'a LspClient,
    id: u64,
}

struct StopOnDrop<'a>(&'a Connection);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.close(self.0.process_exited(None));
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        let removed = self.client.connection.pending.borrow_mut().remove(&self.id);
        if removed.is_some() {
            // The single writer queues the cancel behind the request even when its pipe is busy.
            let _ = self
                .client
                .notify("$/cancelRequest", json!({ "id": self.id }));
        }
    }
}

struct Connection {
    command: String,
    workspace_folders: Value,
    next_id: Cell<u64>,
    pending: RefCell<HashMap<u64, oneshot::Sender<RpcResult>>>,
    error: RefCell<Option<LspError>>,
    closed: CancellationToken,
    expecting_exit: Cell<bool>,
    notifications: broadcast::Sender<LspNotification>,
}

impl Connection {
    fn close(&self, error: LspError) {
        let mut current = self.error.borrow_mut();
        if current.is_some() {
            return;
        }
        *current = Some(error.clone());
        for (_, waiter) in self.pending.take() {
            let _ = waiter.send(Err(error.clone()));
        }
        self.closed.cancel();
    }

    fn process_exited(&self, status: Option<ExitStatus>) -> LspError {
        LspError::ProcessExited {
            command: self.command.clone(),
            status,
        }
    }

    fn closed_error(&self) -> LspError {
        self.error
            .borrow()
            .clone()
            .unwrap_or_else(|| self.process_exited(None))
    }

    fn pipe_closed(&self) {
        // After exit the process can close its pipes before it finishes. Let shutdown's
        // deadline govern how long it gets to exit on its own.
        if !self.expecting_exit.get() {
            self.close(self.process_exited(None));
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
                    let _ = self.notifications.send(LspNotification {
                        method: method.to_owned(),
                        params: params.clone(),
                    });
                    None
                }
            };
        }
        if let Some(id) = id.and_then(Value::as_u64)
            && let Some(waiter) = self.pending.borrow_mut().remove(&id)
        {
            let _ = waiter.send(response(message));
        }
        None
    }

    fn server_request(&self, id: &Value, method: &str, params: &Value) -> Value {
        let result = match method {
            "workspace/configuration" => params["items"]
                .as_array()
                .map_or(Value::Null, |items| json!(vec![Value::Null; items.len()])),
            "workspace/workspaceFolders" => self.workspace_folders.clone(),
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

async fn read_frames(
    stdout: ChildStdout,
    connection: Rc<Connection>,
    writer: mpsc::UnboundedSender<Vec<u8>>,
) {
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

        if let Some(reply) = connection.route(message) {
            match jsonrpc::encode(&reply) {
                Ok(frame) => {
                    if writer.send(frame).is_err() {
                        connection.pipe_closed();
                        return;
                    }
                }
                Err(error) => {
                    connection.close(LspError::Protocol(error.to_string()));
                    return;
                }
            }
        }
    }
}

async fn write_frames(
    mut stdin: ChildStdin,
    connection: Rc<Connection>,
    mut frames: mpsc::UnboundedReceiver<Vec<u8>>,
) {
    let write = async {
        while let Some(frame) = frames.recv().await {
            stdin.write_all(&frame).await?;
        }
        Ok::<(), std::io::Error>(())
    };
    tokio::select! {
        biased;
        () = connection.closed.cancelled() => {}
        _ = write => connection.pipe_closed(),
    }
}

struct Process {
    child: RefCell<Child>,
    result: RefCell<Option<Result<ExitStatus, LspError>>>,
    finished: CancellationToken,
}

impl Process {
    async fn wait(&self) -> std::io::Result<ExitStatus> {
        // Child::wait is cancel-safe. Borrow only during poll so try_wait remains available.
        poll_fn(|cx| {
            let mut child = self.child.borrow_mut();
            std::pin::pin!(child.wait()).poll(cx)
        })
        .await
    }

    async fn kill_and_wait(&self) -> std::io::Result<ExitStatus> {
        self.child.borrow_mut().start_kill()?;
        self.wait().await
    }
}

async fn watch_process(process: Rc<Process>, connection: Rc<Connection>) {
    let result = tokio::select! {
        biased;
        result = process.wait() => result,
        () = connection.closed.cancelled() => process.kill_and_wait().await,
    }
    .map_err(|error| LspError::io("reap server process", error));
    match &result {
        Ok(status) => connection.close(connection.process_exited(Some(*status))),
        Err(error) => connection.close(error.clone()),
    }
    *process.result.borrow_mut() = Some(result);
    process.finished.cancel();
}
