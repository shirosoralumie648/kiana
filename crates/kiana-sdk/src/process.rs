use std::collections::HashMap;
use std::io;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_headless_protocol::control::{ControlCancelRequest, normalize_request_id_aliases};
use kiana_headless_protocol::jsonl::JsonlLineReader;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{sleep, timeout};

use crate::permission::PermissionCallbacks;
use crate::{
    CancellationToken, ControlRequest, ControlRequestPayload, ControlResponse, PermissionHandler,
    ProtocolEvent, Query, ResultObject, SdkError,
};

// 子进程退出后继续接收管道中已写出的数据，同时限制继承了管道的进程造成的等待。
const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

type QueryEvent = Result<ProtocolEvent, SdkError>;
type ControlResult = Result<(), SdkError>;

#[derive(Clone)]
pub(crate) struct Transport {
    routes: Arc<Mutex<Routes>>,
    outbound: mpsc::UnboundedSender<Outgoing>,
}

struct Outgoing {
    line: String,
    written: Option<oneshot::Sender<()>>,
}

struct Routes {
    startup_events: Option<Vec<QueryEvent>>,
    active_query: Option<mpsc::UnboundedSender<QueryEvent>>,
    pending_controls: HashMap<String, oneshot::Sender<ControlResult>>,
    next_control_id: u64,
    terminal: Option<SdkError>,
}

impl Routes {
    fn publish(&mut self, event: QueryEvent) {
        if let Some(startup) = &mut self.startup_events {
            startup.push(event);
        } else if matches!(&event, Ok(ProtocolEvent::Result(_))) {
            // 结束当前查询后才允许注册下一轮，避免两轮事件串流。
            if let Some(sender) = self.active_query.take() {
                let _ = sender.send(event);
            }
        } else if let Some(sender) = &self.active_query {
            let _ = sender.send(event);
        }
    }

    fn finish(&mut self, error: SdkError) {
        if self.terminal.is_some() {
            return;
        }
        if let Some(sender) = self.active_query.take() {
            let _ = sender.send(Err(error.duplicate()));
        }
        for (_, sender) in self.pending_controls.drain() {
            let _ = sender.send(Err(error.duplicate()));
        }
        self.startup_events = None;
        self.terminal = Some(error);
    }
}

impl Transport {
    pub(crate) async fn query(&self, line: String) -> Result<Query, SdkError> {
        let (written, write_done) = oneshot::channel();
        let (events, receiver) = mpsc::unbounded_channel();
        {
            let mut routes = self.routes.lock().unwrap();
            if let Some(error) = &routes.terminal {
                return Err(error.duplicate());
            }
            if routes.active_query.is_some() {
                return Err(SdkError::Protocol("A query is already in progress".into()));
            }
            if let Some(startup) = routes.startup_events.take() {
                for event in startup {
                    let _ = events.send(event);
                }
            }
            routes.active_query = Some(events);
            self.send(line, Some(written));
        }
        // 写入失败时，查询仍可通过事件流收到退出码和 stderr。
        let _ = write_done.await;
        Ok(Query::new(receiver))
    }

    pub(crate) fn request(
        &self,
        request: ControlRequestPayload,
    ) -> Result<PendingControl<'_>, SdkError> {
        let mut routes = self.routes.lock().unwrap();
        if let Some(error) = &routes.terminal {
            return Err(error.duplicate());
        }
        let request_id = format!("sdk_{}", routes.next_control_id);
        routes.next_control_id += 1;
        let request = ControlRequest {
            request_id: request_id.clone(),
            request,
        };
        let (sender, receiver) = oneshot::channel();
        routes.pending_controls.insert(request_id.clone(), sender);
        self.send(request.to_json_line(), None);
        Ok(PendingControl {
            request_id,
            receiver,
            routes: &self.routes,
        })
    }

    fn send(&self, line: String, written: Option<oneshot::Sender<()>>) {
        // 写入任务退出时，I/O 错误或子进程退出状态会通过路由交付。
        let _ = self.outbound.send(Outgoing { line, written });
    }

    fn publish(&self, event: QueryEvent) {
        self.routes.lock().unwrap().publish(event);
    }

    fn respond(&self, response: ControlResponse) {
        let mut routes = self.routes.lock().unwrap();
        let (request_id, result) = match &response {
            ControlResponse::Success { request_id, .. } => (request_id, Ok(())),
            ControlResponse::Error { request_id, error } => {
                (request_id, Err(SdkError::Protocol(error.clone())))
            }
        };
        if let Some(pending) = routes.pending_controls.remove(request_id) {
            let _ = pending.send(result);
        } else {
            routes.publish(Ok(ProtocolEvent::ControlResponse(response)));
        }
    }
}

pub(crate) struct PendingControl<'a> {
    request_id: String,
    receiver: oneshot::Receiver<ControlResult>,
    routes: &'a Mutex<Routes>,
}

impl PendingControl<'_> {
    pub(crate) async fn wait(mut self) -> ControlResult {
        (&mut self.receiver)
            .await
            .unwrap_or(Err(SdkError::Cancelled))
    }
}

impl Drop for PendingControl<'_> {
    fn drop(&mut self) {
        self.routes
            .lock()
            .unwrap()
            .pending_controls
            .remove(&self.request_id);
    }
}

pub(crate) struct ChildProcess {
    shutdown: Option<oneshot::Sender<(Duration, Duration)>>,
    force_kill: CancellationToken,
    exit: watch::Receiver<Option<Result<(), SdkError>>>,
}

impl ChildProcess {
    pub(crate) fn spawn(
        mut command: Command,
        handler: Option<Arc<dyn PermissionHandler>>,
    ) -> Result<(Self, Transport), SdkError> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(SdkError::Spawn)?;
        let stdin = child.stdin.take().expect("Child stdin is piped");
        let stdout = child.stdout.take().expect("Child stdout is piped");
        let stderr = child.stderr.take().expect("Child stderr is piped");

        let (outbound, writer) = mpsc::unbounded_channel();
        let (shutdown, shutdown_request) = oneshot::channel();
        let (exit_status, exit) = watch::channel(None);
        let force_kill = CancellationToken::new();
        let reaped = CancellationToken::new();
        let stop_readers = CancellationToken::new();
        let transport = Transport {
            routes: Arc::new(Mutex::new(Routes {
                startup_events: Some(Vec::new()),
                active_query: None,
                pending_controls: HashMap::new(),
                next_control_id: 0,
                terminal: None,
            })),
            outbound,
        };

        tokio::spawn(write_stdin(
            stdin,
            writer,
            transport.routes.clone(),
            reaped.clone(),
            force_kill.clone(),
        ));
        let stdout_task = tokio::spawn(read_stdout(
            stdout,
            transport.clone(),
            PermissionCallbacks::new(handler),
            stop_readers.clone(),
        ));
        let stderr_task = tokio::spawn(read_stderr(stderr, stop_readers.clone()));
        let routes = transport.routes.clone();
        let kill = force_kill.clone();
        tokio::spawn(async move {
            let status = reap(child, shutdown_request, kill).await;
            reaped.cancel();
            let drain = async { tokio::join!(stdout_task, stderr_task) };
            tokio::pin!(drain);
            let (stdout, stderr) = match timeout(PIPE_DRAIN_TIMEOUT, &mut drain).await {
                Ok(output) => output,
                Err(_) => {
                    stop_readers.cancel();
                    drain.await
                }
            };
            let outcome = match status {
                Ok(status) if !status.success() => Err(SdkError::Exit {
                    code: status.code(),
                    stderr: stderr.map(|(text, _)| text).unwrap_or_default(),
                }),
                Ok(_) => stdout
                    .map_err(|error| SdkError::Protocol(error.to_string()))
                    .and_then(|result| result)
                    .and_then(|()| {
                        let (_, result) =
                            stderr.map_err(|error| SdkError::Protocol(error.to_string()))?;
                        result.map_err(SdkError::Io)
                    }),
                Err(error) => Err(SdkError::Io(error)),
            };
            routes.lock().unwrap().finish(
                outcome
                    .as_ref()
                    .err()
                    .map_or(SdkError::Closed, SdkError::duplicate),
            );
            exit_status.send_replace(Some(outcome));
        });

        Ok((
            Self {
                shutdown: Some(shutdown),
                force_kill,
                exit,
            },
            transport,
        ))
    }

    pub(crate) fn kill(&self) {
        self.force_kill.cancel();
    }

    pub(crate) async fn close(
        &mut self,
        graceful: Duration,
        termination: Duration,
    ) -> ControlResult {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send((graceful, termination));
        }
        let status = self
            .exit
            .wait_for(Option::is_some)
            .await
            .map_err(|_| SdkError::Cancelled)?;
        match status.as_ref().unwrap() {
            Ok(()) => Ok(()),
            Err(error) => Err(error.duplicate()),
        }
    }
}

async fn reap(
    mut child: Child,
    shutdown: oneshot::Receiver<(Duration, Duration)>,
    force_kill: CancellationToken,
) -> io::Result<ExitStatus> {
    // 只有此任务拥有 Child，因此所有路径都在这里 wait 并回收进程。
    let timeouts = tokio::select! {
        biased;
        status = child.wait() => return status,
        _ = force_kill.cancelled() => None,
        requested = shutdown => requested.ok(),
    };
    if let Some((graceful, termination)) = timeouts {
        tokio::select! {
            biased;
            status = child.wait() => return status,
            _ = force_kill.cancelled() => {},
            _ = sleep(graceful) => {
                terminate(&mut child);
                tokio::select! {
                    biased;
                    status = child.wait() => return status,
                    _ = force_kill.cancelled() => {},
                    _ = sleep(termination) => {},
                }
            }
        }
    }
    let _ = child.start_kill();
    child.wait().await
}

#[cfg(unix)]
fn terminate(child: &mut Child) {
    if let Some(pid) = child.id() {
        // SAFETY: pid 来自本任务独占且尚未回收的子进程。kill 不访问内存。
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    }
}

#[cfg(not(unix))]
fn terminate(child: &mut Child) {
    let _ = child.start_kill();
}

async fn write_stdin(
    mut stdin: ChildStdin,
    mut outbound: mpsc::UnboundedReceiver<Outgoing>,
    routes: Arc<Mutex<Routes>>,
    reaped: CancellationToken,
    force_kill: CancellationToken,
) {
    // 写入由单个任务完成，取消调用方的 future 不会在 stdin 留下半条消息。
    let result = tokio::select! {
        _ = reaped.cancelled() => return,
        result = async {
            while let Some(Outgoing { line, written }) = outbound.recv().await {
                stdin.write_all(line.as_bytes()).await?;
                if let Some(written) = written {
                    let _ = written.send(());
                }
            }
            Ok::<_, io::Error>(())
        } => result,
    };
    if let Err(error) = result {
        // 退出导致的 BrokenPipe 由 watcher 报告，以便保留退出码与 stderr。
        if error.kind() == io::ErrorKind::BrokenPipe
            && timeout(PIPE_DRAIN_TIMEOUT, reaped.cancelled())
                .await
                .is_ok()
        {
            return;
        }
        routes.lock().unwrap().finish(SdkError::Io(error));
        force_kill.cancel();
    }
}

async fn read_stdout(
    mut stdout: ChildStdout,
    transport: Transport,
    mut permissions: PermissionCallbacks,
    stop: CancellationToken,
) -> Result<(), SdkError> {
    let mut reader = JsonlLineReader::new();
    let mut chunk = [0; 8192];
    loop {
        let count = tokio::select! {
            _ = stop.cancelled() => break,
            count = stdout.read(&mut chunk) => count?,
            response = permissions.next_response(), if permissions.has_pending() => {
                if let Some(response) = response {
                    transport.send(response.to_json_line(), None);
                }
                continue;
            }
        };
        if count == 0 {
            break;
        }
        for line in reader.push_bytes(&chunk[..count]) {
            if let Err(error) = handle_line(&line, &transport, &mut permissions) {
                transport.publish(Err(error));
            }
        }
    }
    // 等待退出状态后再报告截断的尾行，进程异常退出时保留 Exit 错误。
    for line in reader.finish() {
        handle_line(&line, &transport, &mut permissions)?;
    }
    Ok(())
}

fn handle_line(
    line: &str,
    transport: &Transport,
    permissions: &mut PermissionCallbacks,
) -> Result<(), SdkError> {
    if kiana_json::js_trim(line).is_empty() {
        return Ok(());
    }
    let mut value = kiana_json::js_parse::parse(line)
        .map_err(|error| SdkError::Protocol(format!("Invalid JSONL message: {error}")))?;
    if matches!(
        value.get("type").and_then(Value::as_str),
        Some("control_request" | "control_cancel_request" | "control_response")
    ) {
        normalize_request_id_aliases(&mut value);
    }
    let event = match value.get("type").and_then(Value::as_str) {
        Some("session" | "header") => ProtocolEvent::Header(value),
        Some("result") => ProtocolEvent::Result(ResultObject::from_json_value(&value)?),
        Some("control_request") => {
            let request = ControlRequest::from_json_value(&value)?;
            if let ControlRequestPayload::CanUseTool(prompt) = &request.request {
                permissions.start(request.request_id.clone(), prompt.clone());
            }
            ProtocolEvent::ControlRequest(request)
        }
        Some("control_cancel_request") => {
            let request = ControlCancelRequest::from_json_value(&value)?;
            permissions.cancel(&request.request_id);
            return Ok(());
        }
        Some("control_response") => {
            transport.respond(ControlResponse::from_json_value(&value)?);
            return Ok(());
        }
        Some(_) => ProtocolEvent::Event(value),
        None => return Err(SdkError::Protocol("Missing or invalid message type".into())),
    };
    transport.publish(Ok(event));
    Ok(())
}

async fn read_stderr(mut stderr: ChildStderr, stop: CancellationToken) -> (String, io::Result<()>) {
    let mut bytes = Vec::new();
    let result = tokio::select! {
        _ = stop.cancelled() => Ok(()),
        result = stderr.read_to_end(&mut bytes) => result.map(|_| ()),
    };
    (String::from_utf8_lossy(&bytes).into_owned(), result)
}
