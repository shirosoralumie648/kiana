//! Drives relay connections, heartbeats, and admitted task execution.

use std::{
    collections::HashMap,
    future::{pending, poll_fn},
    task::Poll,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures::{SinkExt, StreamExt, future::BoxFuture};
use serde_json::Value;
use tokio::{
    io::{AsyncRead, AsyncWrite, DuplexStream},
    time::{self, Instant},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Message,
        protocol::{CloseFrame, frame::coding::CloseCode},
    },
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    MAX_PENDING_TASKS, MeshBridgeAction, MeshClientError, MeshControlRequest,
    MeshLiveSessionConfig, MeshReconnectPolicy, MeshRelayBridge, MeshRelayState,
    MeshSessionSummary, MeshStepUpApprover, MeshTaskExecutionOutput, MeshTaskExecutor,
    MeshTaskStatus, MeshWireFrame, decode_mesh_frame, encode_mesh_frame,
};

/// Open an outbound Mesh connection and serve locally admitted requests until cancellation.
/// A missing approver denies Step-Up requests.
pub async fn run_mesh_live_session(
    config: MeshLiveSessionConfig,
    executor: &dyn MeshTaskExecutor,
    approver: Option<&dyn MeshStepUpApprover>,
    cancel: CancellationToken,
) -> Result<MeshSessionSummary, MeshClientError> {
    let mut summary = MeshSessionSummary::default();
    let jitter_seed = Uuid::new_v4().as_u128() as u64;
    loop {
        let socket = tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(summary),
            socket = time::timeout(config.reconnect.heartbeat_timeout,
                config.endpoint.connect(&config.bearer_token)) => {
                socket.unwrap_or(Err(MeshClientError::Transport))
            }
        };
        let result = match socket {
            Ok(socket) => {
                serve_connection(&config, socket, executor, approver, &cancel, &mut summary).await
            }
            Err(error) => Err(error),
        };
        let Err(error) = result else {
            return Ok(summary);
        };
        if !matches!(
            error,
            MeshClientError::Transport
                | MeshClientError::SessionUnavailable
                | MeshClientError::InvalidState
        ) || config.max_reconnect_attempts == Some(summary.reconnect_attempts)
        {
            return Err(error);
        }
        let delay = config
            .reconnect
            .reconnect_delay(summary.reconnect_attempts, jitter_seed);
        tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(summary),
            () = time::sleep(delay) => {
                summary.reconnect_attempts = summary.reconnect_attempts.saturating_add(1);
            }
        }
    }
}

/// Runs the same connection loop on an upgraded stream for transport tests.
pub async fn run_mesh_live_stream(
    config: MeshLiveSessionConfig,
    socket: WebSocketStream<DuplexStream>,
    executor: &dyn MeshTaskExecutor,
    approver: Option<&dyn MeshStepUpApprover>,
    cancel: CancellationToken,
) -> Result<MeshSessionSummary, MeshClientError> {
    let mut summary = MeshSessionSummary::default();
    serve_connection(&config, socket, executor, approver, &cancel, &mut summary).await?;
    Ok(summary)
}

async fn serve_connection<S: AsyncRead + AsyncWrite + Unpin>(
    config: &MeshLiveSessionConfig,
    mut socket: WebSocketStream<S>,
    executor: &dyn MeshTaskExecutor,
    approver: Option<&dyn MeshStepUpApprover>,
    cancel: &CancellationToken,
    summary: &mut MeshSessionSummary,
) -> Result<(), MeshClientError> {
    let mut connection = LiveConnection {
        bridge: MeshRelayBridge::new(
            &config.device_id,
            config.ceiling.clone(),
            config.ephemeral_guest,
        ),
        executor,
        approver,
        active: HashMap::new(),
    };
    connection.bridge.begin_connecting()?;
    let result = tokio::select! {
        biased;
        () = cancel.cancelled() => Ok(()),
        result = connection.drive(&mut socket, &config.reconnect, summary) => result,
    };
    connection.active.clear();
    if result.is_ok() {
        if connection.bridge.state() == MeshRelayState::Authenticated {
            connection.bridge.begin_draining()?;
        }
        // Bound the close write even if the relay has stopped reading.
        let _ = time::timeout(Duration::from_secs(1), async {
            socket
                .close(Some(CloseFrame {
                    code: CloseCode::Normal,
                    reason: "".into(),
                }))
                .await?;
            let _ = socket.next().await;
            Ok::<_, tokio_tungstenite::tungstenite::Error>(())
        })
        .await;
    }
    connection.bridge.disconnect();
    result
}

enum TaskOutcome {
    Approval { nonce: String, approved: bool },
    Execution(MeshTaskExecutionOutput),
}

struct LiveConnection<'a> {
    bridge: MeshRelayBridge,
    executor: &'a dyn MeshTaskExecutor,
    approver: Option<&'a dyn MeshStepUpApprover>,
    active: HashMap<String, BoxFuture<'a, TaskOutcome>>,
}

impl<'a> LiveConnection<'a> {
    async fn drive<S: AsyncRead + AsyncWrite + Unpin>(
        &mut self,
        socket: &mut WebSocketStream<S>,
        policy: &MeshReconnectPolicy,
        summary: &mut MeshSessionSummary,
    ) -> Result<(), MeshClientError> {
        let opened = Instant::now();
        let mut heartbeat_at = None;
        loop {
            let remaining = self.liveness_remaining(policy, opened);
            if remaining.is_zero() {
                return Err(MeshClientError::Transport);
            }
            tokio::select! {
                () = time::sleep(remaining) => return Err(MeshClientError::Transport),
                () = wait_heartbeat(heartbeat_at) => {
                    let text = encode_mesh_frame(&MeshWireFrame::Heartbeat)?;
                    let remaining = self.liveness_remaining(policy, opened);
                    bounded(remaining, socket.send(Message::Text(text.into()))).await?;
                    heartbeat_at = self.next_heartbeat();
                }
                (id, outcome) = next_task(&mut self.active), if !self.active.is_empty() => {
                    if let Some(result) = self.finish_task(&id, outcome) {
                        let remaining = self.liveness_remaining(policy, opened);
                        send_result(socket, id, result, remaining, summary).await?;
                    }
                }
                incoming = socket.next() => {
                    let remaining = self.liveness_remaining(policy, opened);
                    if remaining.is_zero() {
                        return Err(MeshClientError::Transport);
                    }
                    match incoming.and_then(Result::ok).ok_or(MeshClientError::Transport)? {
                        Message::Text(text) => {
                            let connecting = self.bridge.state() == MeshRelayState::Connecting;
                            let frame = decode_mesh_frame(text.as_str())
                                .map_err(|_| MeshClientError::InvalidState)?;
                            if let Some((id, result)) = self.handle_frame(frame)? {
                                send_result(socket, id, result, remaining, summary).await?;
                            }
                            if connecting {
                                summary.authenticated_connections += 1;
                                heartbeat_at = self.next_heartbeat();
                            }
                        }
                        Message::Ping(_) => bounded(remaining, socket.flush()).await?,
                        Message::Pong(_) => {}
                        Message::Close(_) => {
                            let _ = bounded(remaining.min(Duration::from_secs(1)), socket.flush()).await;
                            return Err(MeshClientError::Transport);
                        }
                        _ => return Err(MeshClientError::InvalidState),
                    }
                }
            }
        }
    }

    fn liveness_remaining(&self, policy: &MeshReconnectPolicy, opened: Instant) -> Duration {
        if self.bridge.state() == MeshRelayState::Connecting {
            return policy.heartbeat_timeout.saturating_sub(opened.elapsed());
        }
        let now = unix_ms();
        if self.bridge.heartbeat_timed_out(policy, now) {
            return Duration::ZERO;
        }
        Duration::from_millis(self.bridge.expires_at_ms.saturating_sub(now)).min(
            policy
                .heartbeat_timeout
                .saturating_sub(Duration::from_millis(
                    now.saturating_sub(self.bridge.last_heartbeat_ms),
                )),
        )
    }

    fn next_heartbeat(&self) -> Option<Instant> {
        Instant::now().checked_add(self.bridge.heartbeat_interval()?)
    }

    fn handle_frame(
        &mut self,
        frame: MeshWireFrame,
    ) -> Result<Option<(String, MeshTaskExecutionOutput)>, MeshClientError> {
        let now = unix_ms();
        if self.bridge.state() == MeshRelayState::Connecting {
            self.bridge.handle_inbound(frame, now)?;
            return Ok(None);
        }
        match frame {
            MeshWireFrame::TaskDispatch(ref task) => {
                let id = task.task_id.clone();
                if self.active.contains_key(&id) {
                    return Ok(None);
                }
                let output = if self.active.len() >= MAX_PENDING_TASKS {
                    Some(failure("Local mesh task limit reached."))
                } else {
                    match self.bridge.handle_inbound(frame, now) {
                        Ok(MeshBridgeAction::Dispatch(request)) => {
                            self.execute(id.clone(), request);
                            None
                        }
                        Ok(MeshBridgeAction::StepUp(challenge)) => {
                            let approver = self.approver;
                            self.active.insert(
                                id.clone(),
                                Box::pin(async move {
                                    let wait = until_expiry(challenge.expires_at_ms);
                                    let nonce = challenge.nonce.clone();
                                    let approved = match approver {
                                        Some(approver) if !wait.is_zero() => {
                                            time::timeout(wait, approver.approve(challenge))
                                                .await
                                                .unwrap_or(false)
                                        }
                                        _ => false,
                                    };
                                    TaskOutcome::Approval { nonce, approved }
                                }),
                            );
                            None
                        }
                        Ok(MeshBridgeAction::EncryptedTask(task)) => {
                            self.bridge.encrypted.remove(&task.task_id);
                            Some(failure(
                                "The local host could not authenticate the encrypted task.",
                            ))
                        }
                        Err(MeshClientError::E2eeRequired) => {
                            Some(failure("Local policy requires authenticated E2EE."))
                        }
                        _ => Some(failure("The task was rejected by local policy.")),
                    }
                };
                Ok(output.map(|output| (id, output)))
            }
            MeshWireFrame::StepUpDecision { .. } => Ok(None),
            _ => match self.bridge.handle_inbound(frame, now)? {
                MeshBridgeAction::Cancel(id) if self.active.remove(&id).is_some() => Ok(Some((
                    id,
                    MeshTaskExecutionOutput {
                        status: MeshTaskStatus::Cancelled,
                        output: Value::Null,
                        error_message: Some("The mesh task was cancelled.".into()),
                    },
                ))),
                _ => Ok(None),
            },
        }
    }

    fn execute(&mut self, id: String, request: MeshControlRequest) {
        let executor = self.executor;
        self.active.insert(
            id,
            Box::pin(async move {
                let wait = until_expiry(request.expires_at_ms);
                let output = if wait.is_zero() {
                    failure("The mesh task expired.")
                } else {
                    tokio::select! {
                        biased;
                        () = time::sleep(wait) => failure("The mesh task expired."),
                        output = executor.execute(request) => output,
                    }
                };
                TaskOutcome::Execution(output)
            }),
        );
    }

    fn finish_task(&mut self, id: &str, outcome: TaskOutcome) -> Option<MeshTaskExecutionOutput> {
        drop(self.active.remove(id)?);
        match outcome {
            TaskOutcome::Execution(result) => Some(result),
            TaskOutcome::Approval { nonce, approved } => {
                match self.bridge.decide_step_up(id, &nonce, approved, unix_ms()) {
                    Ok(MeshBridgeAction::Dispatch(request)) => {
                        self.execute(id.into(), request);
                        None
                    }
                    _ => Some(failure("Local Step-Up did not authorize the task.")),
                }
            }
        }
    }
}

// Owning the bounded set of futures lets TaskCancel drop the matching work
// immediately, even when writing the cancellation acknowledgement stalls.
async fn next_task(
    tasks: &mut HashMap<String, BoxFuture<'_, TaskOutcome>>,
) -> (String, TaskOutcome) {
    poll_fn(|context| {
        for (id, job) in tasks.iter_mut() {
            if let Poll::Ready(outcome) = job.as_mut().poll(context) {
                return Poll::Ready((id.clone(), outcome));
            }
        }
        Poll::Pending
    })
    .await
}

async fn wait_heartbeat(at: Option<Instant>) {
    match at {
        Some(at) => time::sleep_until(at).await,
        None => pending().await,
    }
}

async fn bounded(
    wait: Duration,
    operation: impl Future<Output = Result<(), tokio_tungstenite::tungstenite::Error>>,
) -> Result<(), MeshClientError> {
    if wait.is_zero() {
        return Err(MeshClientError::Transport);
    }
    time::timeout(wait, operation)
        .await
        .map_err(|_| MeshClientError::Transport)?
        .map_err(|_| MeshClientError::Transport)
}

async fn send_result<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    id: String,
    result: MeshTaskExecutionOutput,
    wait: Duration,
    summary: &mut MeshSessionSummary,
) -> Result<(), MeshClientError> {
    let encode = |result: MeshTaskExecutionOutput| {
        // The Worker retains application output through stream_chunk before task_terminal.
        let output = (!result.output.is_null()).then_some(result.output);
        let chunk = output
            .as_ref()
            .map(|output| {
                encode_mesh_frame(&MeshWireFrame::StreamChunk {
                    task_id: id.clone(),
                    content: kiana_json::js_object::stringify(output),
                })
            })
            .transpose()?;
        let terminal = encode_mesh_frame(&MeshWireFrame::TaskResult {
            task_id: id.clone(),
            status: result.status,
            output,
            error_message: result.error_message,
        })?;
        Ok::<_, MeshClientError>((result.status, chunk, terminal))
    };
    let (status, chunk, terminal) =
        encode(result).or_else(|_| encode(failure("The mesh result exceeded the wire limit.")))?;
    bounded(wait, async {
        if let Some(chunk) = chunk {
            socket.send(Message::Text(chunk.into())).await?;
        }
        socket.send(Message::Text(terminal.into())).await
    })
    .await?;
    match status {
        MeshTaskStatus::Completed => summary.tasks_completed += 1,
        MeshTaskStatus::Failed => summary.tasks_failed += 1,
        MeshTaskStatus::Cancelled => summary.tasks_cancelled += 1,
    }
    Ok(())
}

fn failure(message: &str) -> MeshTaskExecutionOutput {
    MeshTaskExecutionOutput {
        status: MeshTaskStatus::Failed,
        output: Value::Null,
        error_message: Some(message.into()),
    }
}

fn until_expiry(expires_at_ms: u64) -> Duration {
    Duration::from_millis(expires_at_ms.saturating_sub(unix_ms()))
}

fn unix_ms() -> u64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    millis.min(u128::from(u64::MAX)) as u64
}
