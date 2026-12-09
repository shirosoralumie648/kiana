//! Child process transport for stream-JSON requests, events, and control replies.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kiana_protocol::control::{ControlResponseFrame, InitializeResponse};
use kiana_protocol::event::SystemInitMetadata;
use serde_json::Value;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::timeout;

use crate::options::LaunchSpec;
use crate::permission::PermissionCallbacks;
use crate::tools::ToolCallbacks;
use crate::{
    CancellationToken, ControlRequest, ControlRequestPayload, ControlResponse, ProtocolEvent,
    Query, SdkError,
};

mod io;
pub(crate) mod supervisor;

pub(crate) use io::{read_stdout, write_stdin};
pub(crate) use supervisor::StderrTail;

use supervisor::{PipeReaders, read_stderr, reap, supervise};

// 子进程退出后继续接收管道中已写出的数据，同时限制继承了管道的进程造成的等待。
pub(crate) const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
const AUTOMATIC_INTERRUPT_PREFIX: &str = "sdk_cancel_";

type QueryEvent = Result<ProtocolEvent, SdkError>;
pub(crate) type ControlResult = Result<(), SdkError>;
type ControlValueResult = Result<Option<Value>, SdkError>;

#[derive(Debug, Default, Clone)]
pub(crate) struct SessionMeta {
    pub(crate) session_id: Option<String>,
    pub(crate) system_init: Option<SystemInitMetadata>,
    pub(crate) initialize_response: Option<InitializeResponse>,
}

#[derive(Clone)]
pub(crate) struct Transport {
    pub(crate) routes: Arc<Mutex<Routes>>,
    pub(crate) outbound: mpsc::UnboundedSender<Outgoing>,
    watchdog: QueryWatchdog,
    meta: Arc<Mutex<SessionMeta>>,
    startup: watch::Sender<Option<ControlResult>>,
}

#[derive(Clone)]
struct QueryWatchdog {
    runtime: Handle,
    grace: Duration,
    stalled: CancellationToken,
}

pub(crate) struct Outgoing {
    pub(crate) line: String,
    pub(crate) written: Option<oneshot::Sender<()>>,
}

struct ControlReply {
    sender: Option<oneshot::Sender<ControlValueResult>>,
    end_session: bool,
}

#[derive(Default)]
pub(crate) struct Routes {
    pub(crate) startup_events: Option<Vec<QueryEvent>>,
    active_query: Option<mpsc::UnboundedSender<QueryEvent>>,
    abandoned_query: Option<CancellationToken>,
    pending_controls: HashMap<String, ControlReply>,
    next_control_id: u64,
    pub(crate) terminal: Option<SdkError>,
    pub(crate) last_result_failed: bool,
    pub(crate) end_session_acknowledged: bool,
    pub(crate) closing: bool,
    startup_tx: Option<watch::Sender<Option<ControlResult>>>,
}

impl Routes {
    pub(crate) fn new(startup_tx: watch::Sender<Option<ControlResult>>) -> Self {
        Self {
            startup_events: Some(Vec::new()),
            startup_tx: Some(startup_tx),
            ..Self::default()
        }
    }

    fn publish(&mut self, event: QueryEvent) {
        if let Some(abandoned) = &self.abandoned_query {
            if let Ok(ProtocolEvent::Result(result)) = event {
                self.last_result_failed = result.is_error();
                abandoned.cancel();
                self.abandoned_query = None;
            }
            return;
        }
        if let Some(startup) = &mut self.startup_events {
            startup.push(event);
        } else if let Ok(ProtocolEvent::Result(result)) = &event {
            // 结束当前查询后才允许注册下一轮，避免两轮事件串流。
            if let Some(sender) = self.active_query.take() {
                self.last_result_failed = result.is_error();
                let _ = sender.send(event);
            }
        } else if let Some(sender) = &self.active_query {
            let _ = sender.send(event);
        }
    }

    pub(crate) fn finish(&mut self, error: SdkError) {
        if self.terminal.is_some() {
            return;
        }
        if let Some(startup_tx) = &self.startup_tx
            && startup_tx.borrow().is_none()
        {
            startup_tx.send_replace(Some(Err(error.duplicate())));
        }
        if let Some(sender) = self.active_query.take() {
            let _ = sender.send(Err(error.duplicate()));
        }
        for (_, ControlReply { sender, .. }) in self.pending_controls.drain() {
            if let Some(sender) = sender {
                let _ = sender.send(Err(error.duplicate()));
            }
        }
        if let Some(abandoned) = self.abandoned_query.take() {
            abandoned.cancel();
        }
        self.startup_events = None;
        self.terminal = Some(error);
    }
}

pub(crate) struct QueryRegistration {
    transport: Transport,
    sender: mpsc::WeakUnboundedSender<QueryEvent>,
}

impl std::fmt::Debug for QueryRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueryRegistration").finish_non_exhaustive()
    }
}

impl Drop for QueryRegistration {
    fn drop(&mut self) {
        if let Some(sender) = self.sender.upgrade() {
            self.transport.abandon(&sender);
        }
    }
}

impl Transport {
    pub(crate) fn new_pair(
        graceful: Duration,
        stalled: CancellationToken,
    ) -> (
        Self,
        mpsc::UnboundedReceiver<Outgoing>,
        watch::Receiver<Option<ControlResult>>,
    ) {
        let (outbound, writer) = mpsc::unbounded_channel();
        let (startup_tx, startup_rx) = watch::channel(None);
        let transport = Self {
            routes: Arc::new(Mutex::new(Routes::new(startup_tx.clone()))),
            outbound,
            watchdog: QueryWatchdog {
                runtime: Handle::current(),
                grace: graceful,
                stalled,
            },
            meta: Arc::new(Mutex::new(SessionMeta::default())),
            startup: startup_tx,
        };
        (transport, writer, startup_rx)
    }

    pub(crate) fn meta_snapshot(&self) -> SessionMeta {
        crate::lock_unpoisoned(&self.meta).clone()
    }

    pub(crate) fn record_session_id(&self, id: &str) {
        if !id.is_empty() {
            crate::lock_unpoisoned(&self.meta).session_id = Some(id.to_owned());
        }
    }

    pub(crate) fn record_system_init(
        &self,
        initialize: InitializeResponse,
        metadata: SystemInitMetadata,
    ) {
        let mut meta = crate::lock_unpoisoned(&self.meta);
        if let Some(id) = &metadata.session_id
            && !id.is_empty()
        {
            meta.session_id = Some(id.clone());
        }
        meta.initialize_response = Some(initialize);
        meta.system_init = Some(metadata);
    }

    pub(crate) fn record_initialize_response(&self, response: InitializeResponse) {
        crate::lock_unpoisoned(&self.meta).initialize_response = Some(response);
    }

    pub(crate) fn mark_startup_ready(&self) {
        if self.startup.borrow().is_none() {
            self.startup.send_replace(Some(Ok(())));
        }
    }

    pub(crate) async fn query(
        &self,
        line: String,
        cancel: Option<CancellationToken>,
    ) -> Result<Query, SdkError> {
        let (written, write_done) = oneshot::channel();
        let (events, receiver) = mpsc::unbounded_channel();
        let registration = QueryRegistration {
            transport: self.clone(),
            sender: events.downgrade(),
        };
        loop {
            let abandoned = {
                let mut routes = crate::lock_unpoisoned(&self.routes);
                if let Some(error) = &routes.terminal {
                    return Err(error.duplicate());
                }
                if routes.closing {
                    return Err(SdkError::Closed);
                }
                if routes.active_query.is_some() {
                    return Err(SdkError::Protocol("A query is already in progress".into()));
                }
                if let Some(abandoned) = &routes.abandoned_query {
                    abandoned.clone()
                } else {
                    if let Some(startup) = routes.startup_events.take() {
                        for event in startup {
                            let _ = events.send(event);
                        }
                    }
                    routes.active_query = Some(events);
                    self.send(line, Some(written));
                    break;
                }
            };
            // 结果帧不带查询 ID，必须等上一轮结束再发送下一轮。
            abandoned.cancelled().await;
        }
        // 写入失败时，查询仍可通过事件流收到退出码和 stderr。
        let _ = write_done.await;
        Ok(Query::new(receiver, registration, cancel))
    }

    pub(crate) fn request(
        &self,
        request: ControlRequestPayload,
    ) -> Result<PendingControl<'_>, SdkError> {
        let mut routes = crate::lock_unpoisoned(&self.routes);
        if let Some(error) = &routes.terminal {
            return Err(error.duplicate());
        }
        if routes.closing {
            return Err(SdkError::Closed);
        }
        let (sender, receiver) = oneshot::channel();
        let request_id = self.send_control(&mut routes, request, Some(sender));
        Ok(PendingControl {
            request_id,
            receiver,
            routes: &self.routes,
        })
    }

    fn send_control(
        &self,
        routes: &mut Routes,
        request: ControlRequestPayload,
        sender: Option<oneshot::Sender<ControlValueResult>>,
    ) -> String {
        let end_session = matches!(request, ControlRequestPayload::EndSession);
        let automatic_interrupt = sender.is_none() && !end_session;
        // 自动中断的回执可能在下一轮开始后到达，使用独立的请求 ID 前缀过滤。
        let prefix = if automatic_interrupt {
            AUTOMATIC_INTERRUPT_PREFIX
        } else {
            "sdk_"
        };
        let request_id = format!("{prefix}{}", routes.next_control_id);
        routes.next_control_id += 1;
        if end_session {
            routes.closing = true;
        }
        if !automatic_interrupt {
            routes.pending_controls.insert(
                request_id.clone(),
                ControlReply {
                    sender,
                    end_session,
                },
            );
        }
        self.send(
            ControlRequest {
                request_id: request_id.clone(),
                request,
            }
            .to_json_line(),
            None,
        );
        request_id
    }

    fn abandon(&self, sender: &mpsc::UnboundedSender<QueryEvent>) {
        let started = Instant::now();
        let completed = {
            let mut routes = self
                .routes
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if routes.closing
                || !routes
                    .active_query
                    .as_ref()
                    .is_some_and(|active| active.same_channel(sender))
            {
                return;
            }
            routes.active_query = None;
            let completed = CancellationToken::new();
            routes.abandoned_query = Some(completed.clone());
            self.send_control(&mut routes, ControlRequestPayload::Interrupt, None);
            completed
        };
        let routes = self.routes.clone();
        let stalled = self.watchdog.stalled.clone();
        let grace = self.watchdog.grace;
        // 查询句柄也可能在未进入 Tokio 运行时的线程中释放。
        self.watchdog.runtime.spawn(async move {
            if timeout(
                grace.saturating_sub(started.elapsed()),
                completed.cancelled(),
            )
            .await
            .is_err()
            {
                let mut routes = crate::lock_unpoisoned(&routes);
                if !completed.is_cancelled() && !routes.closing {
                    routes.closing = true;
                    stalled.cancel();
                }
            }
        });
    }

    pub(crate) fn shutdown(&self) {
        let mut routes = self
            .routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if routes.closing || routes.terminal.is_some() {
            return;
        }
        if routes.active_query.is_some() {
            self.send_control(&mut routes, ControlRequestPayload::Interrupt, None);
        }
        self.send_control(&mut routes, ControlRequestPayload::EndSession, None);
    }

    pub(crate) fn send(&self, line: String, written: Option<oneshot::Sender<()>>) {
        // 写入任务退出时，I/O 错误或子进程退出状态会通过路由交付。
        let _ = self.outbound.send(Outgoing { line, written });
    }

    pub(crate) fn publish(&self, event: QueryEvent) {
        crate::lock_unpoisoned(&self.routes).publish(event);
    }

    pub(crate) fn respond(&self, frame: ControlResponseFrame) {
        let mut routes = crate::lock_unpoisoned(&self.routes);
        let response = frame.response().clone();
        let (request_id, result) = match &response {
            ControlResponse::Success {
                request_id,
                response,
            } => (request_id.clone(), Ok(response.clone())),
            ControlResponse::Error { request_id, error } => {
                let err = frame.error_info().map_or_else(
                    || SdkError::Protocol(error.clone()),
                    |info| SdkError::from_error_info(info.clone()),
                );
                (request_id.clone(), Err(err))
            }
        };
        if let Some(pending) = routes.pending_controls.remove(&request_id) {
            if pending.end_session && result.is_ok() {
                routes.end_session_acknowledged = true;
            }
            if let Some(sender) = pending.sender {
                let _ = sender.send(result);
            }
        } else if !request_id.starts_with(AUTOMATIC_INTERRUPT_PREFIX) {
            routes.publish(Ok(ProtocolEvent::ControlResponse(response)));
        }
    }
}

pub(crate) struct PendingControl<'a> {
    request_id: String,
    receiver: oneshot::Receiver<ControlValueResult>,
    routes: &'a Mutex<Routes>,
}

impl PendingControl<'_> {
    pub(crate) async fn wait(self) -> ControlResult {
        self.wait_value().await.map(|_| ())
    }

    pub(crate) async fn wait_value(mut self) -> ControlValueResult {
        (&mut self.receiver)
            .await
            .unwrap_or(Err(SdkError::Cancelled))
    }
}

impl Drop for PendingControl<'_> {
    fn drop(&mut self) {
        self.routes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending_controls
            .remove(&self.request_id);
    }
}

pub(crate) struct ChildProcess {
    shutdown: Option<oneshot::Sender<(Duration, Duration)>>,
    exit: watch::Receiver<Option<ControlResult>>,
    stderr: Arc<Mutex<StderrTail>>,
}

impl ChildProcess {
    pub(crate) fn spawn(
        mut spec: LaunchSpec,
        graceful: Duration,
        termination: Duration,
    ) -> Result<(Self, Transport, watch::Receiver<Option<ControlResult>>), SdkError> {
        let mut child = spec
            .command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|source| SdkError::from_spawn(spec.executable.clone(), source))?;
        let stdin = child.stdin.take().expect("Child stdin is piped");
        let stdout = child.stdout.take().expect("Child stdout is piped");
        let stderr = child.stderr.take().expect("Child stderr is piped");

        let (shutdown, shutdown_request) = oneshot::channel();
        let (exit_status, exit) = watch::channel(None);
        let force_kill = CancellationToken::new();
        let stalled = CancellationToken::new();
        let reaped = CancellationToken::new();
        let stop_readers = CancellationToken::new();
        let stderr_tail = Arc::new(Mutex::new(StderrTail::new()));
        let (transport, writer, startup_rx) = Transport::new_pair(graceful, stalled.clone());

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
            PermissionCallbacks::new(spec.permission_handler),
            ToolCallbacks::new(spec.custom_tools),
            stop_readers.clone(),
        ));
        let stderr_task = tokio::spawn(read_stderr(
            stderr,
            stderr_tail.clone(),
            spec.on_stderr_line,
            stop_readers.clone(),
        ));
        tokio::spawn(supervise(
            reap(
                child,
                shutdown_request,
                force_kill.clone(),
                stalled,
                termination,
            ),
            PipeReaders {
                stdout: stdout_task,
                stderr: stderr_task,
                stderr_tail: stderr_tail.clone(),
                stop: stop_readers,
            },
            transport.routes.clone(),
            reaped,
            force_kill,
            exit_status,
        ));

        Ok((
            Self {
                shutdown: Some(shutdown),
                exit,
                stderr: stderr_tail,
            },
            transport,
            startup_rx,
        ))
    }

    pub(crate) fn from_virtual(
        shutdown: oneshot::Sender<(Duration, Duration)>,
        exit: watch::Receiver<Option<ControlResult>>,
        stderr: Arc<Mutex<StderrTail>>,
    ) -> Self {
        Self {
            shutdown: Some(shutdown),
            exit,
            stderr,
        }
    }

    pub(crate) fn stderr_tail(&self) -> String {
        crate::lock_unpoisoned(&self.stderr).snapshot()
    }

    pub(crate) fn begin_shutdown(&mut self, graceful: Duration, termination: Duration) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send((graceful, termination));
        }
    }

    pub(crate) async fn close(
        &mut self,
        graceful: Duration,
        termination: Duration,
    ) -> ControlResult {
        self.begin_shutdown(graceful, termination);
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

#[cfg(test)]
mod tests;
