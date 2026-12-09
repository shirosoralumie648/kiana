use std::{
    fmt::Debug,
    fs,
    future::{Future, pending},
    io,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use kiana_server::{
    mesh_client::{
        MeshCapability, MeshClientError, MeshControlRequest, MeshLiveSessionConfig,
        MeshLocalCeiling, MeshOperation, MeshReconnectPolicy, MeshRelayEndpoint,
        MeshSessionSummary, MeshStepUpApprover, MeshStepUpChallenge, MeshTaskDispatch,
        MeshTaskExecutionOutput, MeshTaskExecutor, MeshTaskStatus, MeshWireFrame,
        decode_mesh_frame, encode_mesh_frame, run_mesh_live_session, run_mesh_live_stream,
    },
    rpc_types::RpcCommand,
};
use serde_json::{Map, Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite, DuplexStream, duplex},
    net::TcpListener,
    sync::Notify,
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async, client_async,
    tungstenite::{
        Error as WebSocketError, Message,
        client::IntoClientRequest,
        handshake::server::{Callback, ErrorResponse, Request, Response},
        http::header::AUTHORIZATION,
        protocol::frame::coding::CloseCode,
    },
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const DEVICE: &str = "live-test-device";
const TOKEN: &str = "test-device-bearer-secret";
const RELAY_PATH: &str = "/api/v1/mesh/connect";
const CASE_TIMEOUT: Duration = Duration::from_secs(8);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_millis(300);
const WRITE_PROMPT: &str = "private test write instruction";

#[derive(Clone, Copy, Debug)]
enum Scenario {
    ReadAndCeiling,
    StepUp,
    NoApprover,
    E2eeRequired,
    ActiveCancellation,
}

const SCENARIOS: [Scenario; 5] = [
    Scenario::ReadAndCeiling,
    Scenario::StepUp,
    Scenario::NoApprover,
    Scenario::E2eeRequired,
    Scenario::ActiveCancellation,
];

#[tokio::test]
async fn tcp_relay_runs_authenticated_mesh_flow() {
    for scenario in SCENARIOS {
        let Some(listener) = loopback_listener().await else {
            return;
        };
        let endpoint = format!("ws://{}{RELAY_PATH}", listener.local_addr().unwrap());
        let fixture = SessionFixture::new(scenario);
        complete_session(
            scenario,
            run_mesh_live_session(
                fixture.config(&endpoint),
                &fixture.executor,
                fixture.approver(),
                fixture.cancel.clone(),
            ),
            async {
                let (stream, _) = listener.accept().await.unwrap();
                fixture.serve(stream).await;
            },
        )
        .await;
    }
}

#[tokio::test]
async fn duplex_relay_runs_authenticated_mesh_flow() {
    for scenario in SCENARIOS {
        let (device, relay) = duplex(64 * 1024);
        let url = format!("ws://127.0.0.1:12345{RELAY_PATH}");
        let fixture = SessionFixture::new(scenario);
        complete_session(
            scenario,
            async {
                let socket = open_duplex_device(&url, device).await;
                run_mesh_live_stream(
                    fixture.config(&url),
                    socket,
                    &fixture.executor,
                    fixture.approver(),
                    fixture.cancel.clone(),
                )
                .await
            },
            fixture.serve(relay),
        )
        .await;
    }
}

#[tokio::test]
async fn duplex_times_out_without_heartbeat_ack() {
    let (device, relay) = duplex(64 * 1024);
    let fixture = SessionFixture::new(Scenario::ReadAndCeiling);
    let url = format!("ws://127.0.0.1:12345{RELAY_PATH}");
    let mut config = fixture.config(&url);
    config.reconnect.heartbeat_timeout = HEARTBEAT_TIMEOUT;
    let client = async {
        let socket = open_duplex_device(&url, device).await;
        run_mesh_live_stream(config, socket, &fixture.executor, None, fixture.cancel).await
    };
    let relay = async {
        let mut relay = Relay::accept(relay).await;
        relay.hello().await;
        relay.expect_heartbeat().await;
        while let Some(Ok(Message::Text(text))) = relay.0.next().await {
            assert_eq!(decode_mesh_frame(&text).unwrap(), MeshWireFrame::Heartbeat);
        }
    };
    let started = Instant::now();
    let (result, ()) = timeout(CASE_TIMEOUT, async { tokio::join!(client, relay) })
        .await
        .expect("device did not time out after missing heartbeat acknowledgements");
    assert!(matches!(result, Err(MeshClientError::Transport)));
    assert!(started.elapsed() >= HEARTBEAT_TIMEOUT - Duration::from_millis(10));
}

#[tokio::test]
async fn tcp_relay_reconnects_after_missing_heartbeat_ack() {
    let Some(listener) = loopback_listener().await else {
        return;
    };
    let endpoint = format!("ws://{}{RELAY_PATH}", listener.local_addr().unwrap());
    let fixture = SessionFixture::new(Scenario::ReadAndCeiling);
    let mut config = fixture.config(&endpoint);
    config.reconnect = MeshReconnectPolicy {
        initial_delay: Duration::from_millis(75),
        max_delay: Duration::from_millis(75),
        max_jitter: Duration::ZERO,
        heartbeat_timeout: HEARTBEAT_TIMEOUT,
    };
    config.max_reconnect_attempts = Some(1);
    let summary = complete_session(
        "heartbeat reconnect",
        run_mesh_live_session(config, &fixture.executor, None, fixture.cancel.clone()),
        async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut first = Relay::accept(stream).await;
            let started = Instant::now();
            first.hello().await;
            first.expect_heartbeat().await;
            let (stream, _) = listener.accept().await.unwrap();
            assert!(started.elapsed() >= HEARTBEAT_TIMEOUT + Duration::from_millis(65));
            let mut second = Relay::accept(stream).await;
            second.hello().await;
            second.heartbeat_round_trip().await;
            fixture.cancel.cancel();
            second.expect_close().await;
        },
    )
    .await;
    assert_eq!(summary.authenticated_connections, 2);
    assert_eq!(summary.reconnect_attempts, 1);
}

async fn loopback_listener() -> Option<TcpListener> {
    match TcpListener::bind(("127.0.0.1", 0)).await {
        Ok(listener) => Some(listener),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            eprintln!(
                "loopback TcpListener denied by this environment ({error}); duplex tests cover WebSocket frames"
            );
            None
        }
        Err(error) => panic!("could not start loopback relay: {error}"),
    }
}

async fn open_duplex_device(url: &str, device: DuplexStream) -> WebSocketStream<DuplexStream> {
    let mut request = url.into_client_request().unwrap();
    request
        .headers_mut()
        .insert(AUTHORIZATION, format!("Bearer {TOKEN}").parse().unwrap());
    client_async(request, device).await.unwrap().0
}

async fn complete_session(
    scenario: impl Debug,
    client: impl Future<Output = Result<MeshSessionSummary, MeshClientError>>,
    relay: impl Future<Output = ()>,
) -> MeshSessionSummary {
    let (result, ()) = timeout(CASE_TIMEOUT, async { tokio::join!(client, relay) })
        .await
        .unwrap_or_else(|error| panic!("{scenario:?} exceeded its timeout: {error}"));
    result.unwrap_or_else(|error| panic!("{scenario:?} failed: {error}"))
}

struct SessionFixture {
    scenario: Scenario,
    workspace: Workspace,
    executor: RecordingExecutor,
    approver: RecordingApprover,
    cancel: CancellationToken,
}

impl SessionFixture {
    fn new(scenario: Scenario) -> Self {
        Self {
            scenario,
            workspace: Workspace::new(),
            executor: RecordingExecutor::default(),
            approver: RecordingApprover::default(),
            cancel: CancellationToken::new(),
        }
    }

    fn config(&self, url: &str) -> MeshLiveSessionConfig {
        let config = MeshLiveSessionConfig {
            endpoint: MeshRelayEndpoint::parse(url, true).unwrap(),
            device_id: DEVICE.into(),
            bearer_token: TOKEN.into(),
            ceiling: MeshLocalCeiling {
                allow_write: matches!(self.scenario, Scenario::StepUp | Scenario::NoApprover),
                allowed_workspace_roots: vec![self.workspace.root()],
                require_e2ee: matches!(self.scenario, Scenario::E2eeRequired),
                ..MeshLocalCeiling::default()
            },
            ephemeral_guest: false,
            reconnect: MeshReconnectPolicy::default(),
            max_reconnect_attempts: Some(0),
        };
        let debug = format!("{config:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains(TOKEN));
        config
    }

    fn approver(&self) -> Option<&dyn MeshStepUpApprover> {
        matches!(self.scenario, Scenario::StepUp)
            .then_some(&self.approver as &dyn MeshStepUpApprover)
    }

    async fn serve<S: AsyncRead + AsyncWrite + Unpin>(&self, stream: S) {
        let mut relay = Relay::accept(stream).await;
        relay.hello().await;
        relay.heartbeat_round_trip().await;
        match self.scenario {
            Scenario::ReadAndCeiling => self.read_and_check_ceiling(&mut relay).await,
            Scenario::StepUp => self.check_step_up(&mut relay).await,
            Scenario::NoApprover => self.check_default_denial(&mut relay).await,
            Scenario::E2eeRequired => self.check_e2ee(&mut relay).await,
            Scenario::ActiveCancellation => self.cancel_active_execution(&mut relay).await,
        }
        self.cancel.cancel();
        relay.expect_close().await;
    }

    async fn read_and_check_ceiling<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        relay: &mut Relay<S>,
    ) {
        let outside = self.workspace.0.join("outside-private.txt");
        relay
            .send(dispatch("outside", MeshOperation::Read, &outside))
            .await;
        relay.expect_denial("outside", "outside-private.txt").await;
        relay
            .send(dispatch(
                "write-not-granted",
                MeshOperation::Write,
                &self.workspace.notes(),
            ))
            .await;
        relay.expect_denial("write-not-granted", WRITE_PROMPT).await;
        assert_eq!(self.executor.count(), 0);

        relay
            .send(dispatch(
                "read",
                MeshOperation::Read,
                &self.workspace.notes(),
            ))
            .await;
        relay.expect_completion("read").await;
        let requests = self.executor.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].workspace_path, self.workspace.notes());
        assert!(!requests[0].access.write);
    }

    async fn check_step_up<S: AsyncRead + AsyncWrite + Unpin>(&self, relay: &mut Relay<S>) {
        relay
            .send(dispatch(
                "declined-write",
                MeshOperation::Write,
                &self.workspace.notes(),
            ))
            .await;
        self.approver.pending_denial.notified().await;
        let challenge = self.approver.challenges.lock().unwrap()[0].clone();
        relay
            .send(MeshWireFrame::StepUpDecision {
                task_id: challenge.task_id.clone(),
                approval_device_id: "relay-controlled".into(),
                action_digest: "relay-controlled-digest".into(),
                nonce: challenge.nonce.clone(),
                approved: true,
                signature_ed25519_hex: "ab".repeat(64),
            })
            .await;
        relay.ping_device().await;
        assert_eq!(self.executor.count(), 0);
        self.approver.release_denial.notify_one();
        relay.expect_denial("declined-write", WRITE_PROMPT).await;
        assert_eq!(self.executor.count(), 0);

        relay
            .send(dispatch(
                "approved-write",
                MeshOperation::Write,
                &self.workspace.notes(),
            ))
            .await;
        relay.expect_completion("approved-write").await;
        let requests = self.executor.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].workspace_path, self.workspace.notes());
        assert!(requests[0].access.write);
        let challenges = self.approver.challenges.lock().unwrap();
        assert_eq!(challenges.len(), 2);
        assert_eq!(challenges[1].task_id, "approved-write");
        assert!(!challenge.nonce.is_empty());
        assert!(!challenges[1].nonce.is_empty());
        assert_ne!(challenge.nonce, challenges[1].nonce);
    }

    async fn check_default_denial<S: AsyncRead + AsyncWrite + Unpin>(&self, relay: &mut Relay<S>) {
        relay
            .send(dispatch(
                "without-approver",
                MeshOperation::Write,
                &self.workspace.notes(),
            ))
            .await;
        relay.expect_denial("without-approver", WRITE_PROMPT).await;
        assert_eq!(self.executor.count(), 0);
    }

    async fn check_e2ee<S: AsyncRead + AsyncWrite + Unpin>(&self, relay: &mut Relay<S>) {
        relay
            .send(dispatch(
                "plaintext",
                MeshOperation::Read,
                &self.workspace.notes(),
            ))
            .await;
        relay.expect_denial("plaintext", "notes.txt").await;
        assert_eq!(self.executor.count(), 0);
    }

    async fn cancel_active_execution<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        relay: &mut Relay<S>,
    ) {
        relay
            .send(dispatch(
                "cancel-running",
                MeshOperation::Read,
                &self.workspace.notes(),
            ))
            .await;
        self.executor.running.notified().await;
        relay.ping_device().await;
        relay
            .send(MeshWireFrame::TaskCancel {
                task_id: "cancel-running".into(),
            })
            .await;
        let (output, _) = relay
            .expect_result("cancel-running", MeshTaskStatus::Cancelled)
            .await;
        self.executor.cancelled.notified().await;
        assert!(output.is_none());
        assert_eq!(self.executor.count(), 1);
    }
}

struct VerifyDeviceHeaders;

impl Callback for VerifyDeviceHeaders {
    fn on_request(self, request: &Request, response: Response) -> Result<Response, ErrorResponse> {
        assert_eq!(request.uri().path(), RELAY_PATH);
        let authorization = request.headers().get(AUTHORIZATION).unwrap();
        assert_eq!(authorization.to_str().unwrap(), format!("Bearer {TOKEN}"));
        Ok(response)
    }
}

struct Relay<S>(WebSocketStream<S>);

impl<S: AsyncRead + AsyncWrite + Unpin> Relay<S> {
    async fn accept(stream: S) -> Self {
        Self(accept_hdr_async(stream, VerifyDeviceHeaders).await.unwrap())
    }

    async fn hello(&mut self) {
        self.send(MeshWireFrame::DeviceHello {
            device_id: DEVICE.into(),
            heartbeat_interval_ms: 25,
            expires_at: now_ms() + 60_000,
        })
        .await;
    }

    async fn send(&mut self, frame: MeshWireFrame) {
        self.0
            .send(Message::Text(encode_mesh_frame(&frame).unwrap().into()))
            .await
            .unwrap();
    }

    async fn receive(&mut self) -> Message {
        self.0.next().await.expect("relay socket ended").unwrap()
    }

    async fn heartbeat_round_trip(&mut self) {
        self.expect_heartbeat().await;
        self.ack_heartbeat().await;
    }

    async fn expect_heartbeat(&mut self) {
        let message = self.receive().await;
        assert!(matches!(
            message,
            Message::Text(text) if decode_mesh_frame(&text).unwrap() == MeshWireFrame::Heartbeat
        ));
    }

    async fn ack_heartbeat(&mut self) {
        self.send(MeshWireFrame::HeartbeatAck { at: now_ms() })
            .await;
    }

    async fn next_frame(&mut self) -> MeshWireFrame {
        loop {
            let Message::Text(text) = self.receive().await else {
                panic!("expected a mesh text frame");
            };
            let frame = decode_mesh_frame(&text).unwrap();
            if frame == MeshWireFrame::Heartbeat {
                self.ack_heartbeat().await;
            } else {
                return frame;
            }
        }
    }

    async fn ping_device(&mut self) {
        let payload = b"relay-progress".to_vec();
        self.0
            .send(Message::Ping(payload.clone().into()))
            .await
            .unwrap();
        loop {
            match self.receive().await {
                Message::Pong(pong) => {
                    assert_eq!(pong.as_ref(), payload);
                    return;
                }
                Message::Text(text)
                    if decode_mesh_frame(&text).unwrap() == MeshWireFrame::Heartbeat =>
                {
                    self.ack_heartbeat().await;
                }
                other => panic!("expected a pong or heartbeat, received {other:?}"),
            }
        }
    }

    async fn expect_result(
        &mut self,
        id: &str,
        expected_status: MeshTaskStatus,
    ) -> (Option<Value>, Option<String>) {
        let frame = self.next_frame().await;
        let MeshWireFrame::TaskResult {
            task_id,
            status,
            output,
            error_message,
        } = frame
        else {
            panic!("expected terminal result for {id}, received {frame:?}");
        };
        assert_eq!(task_id, id);
        assert_eq!(status, expected_status);
        (output, error_message)
    }

    async fn expect_denial(&mut self, id: &str, private_text: &str) {
        let (output, error_message) = self.expect_result(id, MeshTaskStatus::Failed).await;
        assert!(output.is_none());
        let error = error_message.expect("expected a redacted denial reason");
        assert!(!error.is_empty());
        assert!(!error.contains(private_text));
        assert!(!error.contains(TOKEN));
    }

    async fn expect_completion(&mut self, id: &str) {
        let output = test_output();
        let frame = self.next_frame().await;
        let MeshWireFrame::StreamChunk { task_id, content } = frame else {
            panic!("expected Worker-compatible result stream for {id}, received {frame:?}");
        };
        assert_eq!(task_id, id);
        assert_eq!(serde_json::from_str::<Value>(&content).unwrap(), output);
        assert_eq!(
            self.expect_result(id, MeshTaskStatus::Completed).await,
            (Some(output), None)
        );
    }

    async fn expect_close(&mut self) {
        loop {
            match self.receive().await {
                Message::Close(Some(frame)) => {
                    assert_eq!(frame.code, CloseCode::Normal);
                    match self.0.flush().await {
                        Ok(()) | Err(WebSocketError::ConnectionClosed) => {}
                        Err(error) => panic!("could not finish close handshake: {error}"),
                    }
                    return;
                }
                Message::Text(text)
                    if decode_mesh_frame(&text).unwrap() == MeshWireFrame::Heartbeat => {}
                other => panic!("expected a close frame, received {other:?}"),
            }
        }
    }
}

#[derive(Default)]
struct RecordingExecutor {
    requests: Mutex<Vec<MeshControlRequest>>,
    running: Notify,
    cancelled: Notify,
}

impl RecordingExecutor {
    fn count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

#[async_trait]
impl MeshTaskExecutor for RecordingExecutor {
    async fn execute(&self, request: MeshControlRequest) -> MeshTaskExecutionOutput {
        let hold = matches!(
            request.command,
            RpcCommand::Prompt { ref id, .. } if id.as_deref() == Some("cancel-running")
        );
        self.requests.lock().unwrap().push(request);
        if hold {
            let _on_drop = NotifyOnDrop(&self.cancelled);
            self.running.notify_one();
            pending::<()>().await;
        }
        MeshTaskExecutionOutput {
            status: MeshTaskStatus::Completed,
            output: test_output(),
            error_message: None,
        }
    }
}

struct NotifyOnDrop<'a>(&'a Notify);

impl Drop for NotifyOnDrop<'_> {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

#[derive(Default)]
struct RecordingApprover {
    challenges: Mutex<Vec<MeshStepUpChallenge>>,
    pending_denial: Notify,
    release_denial: Notify,
}

#[async_trait]
impl MeshStepUpApprover for RecordingApprover {
    async fn approve(&self, challenge: MeshStepUpChallenge) -> bool {
        let approved = challenge.task_id == "approved-write";
        self.challenges.lock().unwrap().push(challenge);
        if !approved {
            self.pending_denial.notify_one();
            self.release_denial.notified().await;
        }
        approved
    }
}

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Self {
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kiana-mesh-live-{}", Uuid::new_v4()));
        let workspace = Self(path);
        fs::create_dir_all(workspace.root()).unwrap();
        fs::write(workspace.notes(), "fixture notes").unwrap();
        fs::write(workspace.0.join("outside-private.txt"), "private").unwrap();
        workspace
    }

    fn root(&self) -> PathBuf {
        self.0.join("allowed")
    }

    fn notes(&self) -> PathBuf {
        self.root().join("notes.txt")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn dispatch(id: &str, operation: MeshOperation, path: &Path) -> MeshWireFrame {
    let mut payload = Map::from_iter([("path".into(), path.to_str().unwrap().into())]);
    if operation == MeshOperation::Write {
        payload.insert("message".into(), WRITE_PROMPT.into());
    }
    MeshWireFrame::TaskDispatch(MeshTaskDispatch {
        task_id: id.into(),
        device_id: DEVICE.into(),
        expires_at: now_ms() + 60_000,
        ephemeral: false,
        capability: MeshCapability::Filesystem,
        required_capabilities: vec![MeshCapability::Filesystem],
        operation,
        summary: "fixture task".into(),
        payload: Some(payload),
        envelope: None,
    })
}

fn test_output() -> Value {
    json!({"notes":"fixture notes"})
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .try_into()
        .unwrap()
}
