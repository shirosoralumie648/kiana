use std::sync::atomic::{AtomicU64, Ordering};
use std::{net::SocketAddr, path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use kiana_ai::{
    event_stream::AssistantMessageEventStream,
    providers::faux::faux_assistant_message,
    types::{
        AssistantMessageEvent, DoneReason, Message, Model, ModelInputModality, UserContent,
        UserContentBlock,
    },
};
use kiana_config::{
    auth::storage::AuthStorage,
    models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption},
    settings::SettingsManager,
};
use kiana_server::{
    EventFeed,
    daemon::{DaemonConfig, DaemonControlOptions, DaemonServer},
    v3_control::{
        LiveAdapter,
        traits::{Clock, SystemClock},
    },
};
use kiana_session::{
    agent_session::AgentSession,
    continuity::ContinuityOptions,
    sdk::{CreateAgentSessionOptions, NoTools, create_agent_session},
};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex},
    sync::{Notify, mpsc},
};
use tokio_util::sync::CancellationToken;

const IMAGE: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4//8/AAX+Av4N70a4AAAAAElFTkSuQmCC";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("kiana-prompt-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct DaemonClient {
    server: DaemonServer,
    address: SocketAddr,
    credentials: String,
}

impl DaemonClient {
    async fn new(session: &AgentSession) -> Self {
        Self::with_clock(session, Arc::new(SystemClock)).await
    }

    async fn with_clock(session: &AgentSession, clock: Arc<dyn Clock + Send + Sync>) -> Self {
        let server = DaemonServer::new(EventFeed::new(), DaemonConfig::default())
            .with_live_control(
                DaemonControlOptions {
                    serve_control: true,
                    ..Default::default()
                },
                clock,
                LiveAdapter::new(session.clone()),
            );
        let code = server.pairing_code().unwrap();
        let mut daemon = Self {
            server,
            address: ([127, 0, 0, 1], 32101).into(),
            credentials: String::new(),
        };
        let mut reply = String::new();
        daemon
            .request("/pair", json!({"code": code}))
            .await
            .read_to_string(&mut reply)
            .await
            .unwrap();
        let (headers, body) = reply.split_once("\r\n\r\n").unwrap();
        let cookie = headers
            .lines()
            .find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case("set-cookie")
                    .then(|| value.trim().split(';').next().unwrap())
            })
            .unwrap();
        let pair: Value = serde_json::from_str(body).unwrap();
        let id = pair["result"]["client_id"].as_str().unwrap();
        daemon.credentials = format!("Cookie: {cookie}\r\nX-Kiana-Client: {id}\r\n");
        daemon
    }

    async fn send(&self, method: &str, params: Value, streaming: bool) -> BufReader<DuplexStream> {
        let path = if streaming { "/rpc?stream=1" } else { "/rpc" };
        self.request(
            path,
            json!({
                "v": 1, "schema_version": 3, "id": method, "method": method, "params": params,
            }),
        )
        .await
    }

    async fn request(&self, path: &str, frame: Value) -> BufReader<DuplexStream> {
        let (mut client, stream) = duplex(128 * 1024);
        let server = self.server.clone();
        let address = self.address;
        tokio::spawn(async move { server.serve_test_connection_io(stream, address).await });
        let body = kiana_json::stringify(&frame);
        client.write_all(format!(
            "POST {path} HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\n{}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.credentials, body.len(),
        ).as_bytes()).await.unwrap();
        BufReader::new(client)
    }

    async fn rpc(&self, method: &str, params: Value) -> Value {
        let mut response = String::new();
        self.send(method, params, false)
            .await
            .read_to_string(&mut response)
            .await
            .unwrap();
        let (_, body) = response.split_once("\r\n\r\n").unwrap();
        serde_json::from_str(body).unwrap()
    }

    async fn subscribe(&self) -> BufReader<DuplexStream> {
        let mut response = self
            .send(
                "hello",
                json!({
                    "protocol": {"min": 1, "max": 1}, "protocol_schema": {"min": 3, "max": 3},
                    "client": {"purpose": "desktop"}, "features": ["session.prompt.image"],
                }),
                true,
            )
            .await;
        let mut line = String::new();
        response.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("HTTP/1.1 200"), "{line}");
        loop {
            line.clear();
            assert!(response.read_line(&mut line).await.unwrap() > 0);
            if line == "\r\n" {
                break;
            }
        }
        let hello = event(&mut response).await;
        assert!(
            hello["result"]["features"]
                .as_array()
                .unwrap()
                .contains(&json!("session.prompt.image"))
        );
        assert_eq!(event(&mut response).await["type"], "foreground.snapshot");
        response
    }
}

#[derive(Default)]
struct FakeClock(AtomicU64);

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

async fn event(stream: &mut BufReader<DuplexStream>) -> Value {
    let mut length = String::new();
    stream.read_line(&mut length).await.unwrap();
    let length = usize::from_str_radix(length.trim(), 16).unwrap();
    let mut chunk = vec![0; length + 2];
    stream.read_exact(&mut chunk).await.unwrap();
    let text = std::str::from_utf8(&chunk[..length]).unwrap();
    serde_json::from_str(text.strip_prefix("data: ").unwrap()).unwrap()
}

async fn event_by_type(stream: &mut BufReader<DuplexStream>, name: &str) -> Value {
    let mut latest = Value::Null;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            latest = event(stream).await;
            if latest["type"] == name {
                return latest.clone();
            }
            assert_ne!(latest["type"], "run.failed", "waiting for {name}: {latest}");
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {name}. Last event: {latest}"))
}

async fn wait_for_call(
    calls: &mut mpsc::UnboundedReceiver<(bool, CancellationToken)>,
    events: &mut BufReader<DuplexStream>,
) -> (bool, CancellationToken) {
    if let Ok(call) = tokio::time::timeout(Duration::from_secs(3), calls.recv()).await {
        return call.unwrap();
    }
    let failure = event_by_type(events, "run.failed").await;
    panic!("model stream was not called: {failure}");
}

async fn session(scratch: &Scratch) -> AgentSession {
    let cwd = scratch.0.to_str().unwrap();
    let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(AuthStorage::in_memory(
            [(
                "openai".into(),
                json!({"type":"api_key", "key":"fixture-only"}),
            )]
            .into_iter()
            .collect(),
        ))),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    let mut continuity = ContinuityOptions::new(scratch.0.join("state"));
    continuity.background = false;
    continuity.checkpoints = false;
    create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.into()),
        agent_dir: Some(scratch.0.join("agent").to_string_lossy().into_owned()),
        model_runtime: Some(model_runtime),
        model: Some(Model {
            id: "gpt-4o".into(),
            provider: "openai".into(),
            api: "openai-completions".into(),
            input: vec![ModelInputModality::Text, ModelInputModality::Image],
            ..Default::default()
        }),
        session_manager: Some(SessionManager::create(cwd, Some(cwd), None).unwrap()),
        settings_manager: Some(SettingsManager::in_memory(Default::default())),
        continuity: Some(continuity),
        no_tools: Some(NoTools::All),
        memory_enabled_override: Some(false),
        ..Default::default()
    })
    .await
    .unwrap()
    .session
}

fn run_sequence(turn: &Value, event: &Value) -> u64 {
    let seq = turn["result"]["accepted_seq"].as_u64().unwrap();
    assert_eq!(event["seq"], seq);
    assert_eq!(event["payload"]["turn_id"], turn["result"]["turn_id"]);
    seq
}

#[tokio::test]
async fn idle_http_daemon_publishes_focus_expiry() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let session = session(&scratch).await;
            let work = session
                .create_work("Exercise idle focus expiry", Vec::new())
                .await
                .unwrap();
            session.set_active_work(Some(work.work_id));
            let clock = Arc::new(FakeClock::default());
            let daemon = DaemonClient::with_clock(&session, clock.clone()).await;
            let mut events = daemon.subscribe().await;
            let focus = daemon
                .rpc(
                    "focus.use",
                    json!({"work_uid": work.work_uid, "expected_focus_epoch": 0}),
                )
                .await;
            let expiry = focus["result"]["lease_expires_at_ms"]
                .as_u64()
                .expect("acquired focus lease");
            let applied = event_by_type(&mut events, "foreground.delta").await;
            assert_eq!(applied["payload"]["events"][0]["type"], "focus_changed");

            clock.0.store(expiry, Ordering::SeqCst);
            let expired = event_by_type(&mut events, "foreground.delta").await;
            assert_eq!(expired["payload"]["events"][0]["type"], "focus_changed");
            assert_eq!(
                expired["payload"]["events"][0]["payload"]["focus"]["resolution"],
                "none"
            );
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn http_prompt_survives_response_and_streams_failures_and_interrupts() {
    let engine = Rc::new(kiana_extensions::engine::JsEngine::new().unwrap());
    {
        let _deadline = engine.deadline_guard(Duration::from_secs(2));
        kiana_extensions::engine::install(&engine).unwrap();
        kiana_extensions::runner::context::install(&engine).unwrap();
        kiana_extensions::runner::dispatch::install(Rc::clone(&engine)).unwrap();
    }
    tokio::task::LocalSet::new().run_until(async {
        tokio::time::timeout(Duration::from_secs(15), async {
            let scratch = Scratch::new();
            let session = session(&scratch).await;
            let work = session.create_work("Exercise HTTP controls", Vec::new()).await.unwrap();
            session.set_active_work(Some(work.work_id));
            let daemon = DaemonClient::new(&session).await;
            let mut events = daemon.subscribe().await;
            let focus = daemon.rpc("focus.use", json!({"work_uid":work.work_uid,"expected_focus_epoch":0})).await;
            let epoch = focus["result"]["focus_epoch"].as_u64().unwrap();
            let prompt = |name, attachments| json!({
                "session_id": session.session_id(), "text": name, "expected_focus_epoch": epoch,
                "idempotency_key": name, "attachments":attachments,
            });

            let (entered, mut calls) = mpsc::unbounded_channel();
            let finish = Arc::new(Notify::new());
            session.agent().set_stream_function(Arc::new({
                let finish = Arc::clone(&finish);
                move |_, context, options| {
                    let finish = Arc::clone(&finish);
                    let has_image = context.as_context().messages.iter().any(|message| {
                        matches!(message, Message::User(user) if matches!(&user.content,
                            UserContent::Blocks(blocks) if blocks.iter().any(|block|
                                matches!(block, UserContentBlock::Image(image) if image.mime_type == "image/png"))))
                    });
                    let signal = options.unwrap().base.signal.unwrap();
                    entered.send((has_image, signal)).unwrap();
                    Box::pin(async move {
                        finish.notified().await;
                        let message = faux_assistant_message("turn completed", Default::default());
                        let stream = AssistantMessageEventStream::new();
                        stream.push(AssistantMessageEvent::Done { reason: DoneReason::Stop, message: Box::new(message.clone()) }).unwrap();
                        stream.end(message);
                        Ok(stream)
                    })
                }
            }));

            let invalid = daemon.rpc("session.prompt", prompt("external", json!([{
                "attachment_ref":"file:///outside-workspace.png", "media_type":"image/png",
            }]))).await;
            assert_eq!(invalid["error"]["code"], "E_INVALID_PARAMS");
            let image = prompt("image", json!([{
                "attachment_ref":format!("data:image/png;base64,{IMAGE}"), "media_type":"image/png",
            }]));
            let accepted = daemon.rpc("session.prompt", image.clone()).await;
            assert!(accepted["result"].is_object(), "{accepted}");
            let first_seq = run_sequence(&accepted, &event_by_type(&mut events, "run.accepted").await);
            let (has_image, signal) = wait_for_call(&mut calls, &mut events).await;
            assert!(has_image, "the model input must carry the attachment");
            assert!(!signal.is_cancelled(), "the HTTP response and socket are closed");
            assert_eq!(daemon.rpc("session.prompt", image).await, accepted);
            finish.notify_one();
            assert_eq!(event_by_type(&mut events, "run.settled").await["payload"]["aborted"], false);

            let accepted = daemon.rpc("session.prompt", prompt("interrupt", json!([]))).await;
            assert!(accepted["result"].is_object(), "{accepted}");
            let second_seq = run_sequence(&accepted, &event_by_type(&mut events, "run.accepted").await);
            let (_, signal) = wait_for_call(&mut calls, &mut events).await;
            let target = json!({"kind":"work", "work_uid":work.work_uid});
            for (key, scope, turn) in [
                ("previous", target.clone(), json!("stale-turn")),
                ("other", json!({"kind":"pm_home"}), accepted["result"]["turn_id"].clone()),
            ] {
                let refused = daemon.rpc("session.interrupt", json!({
                    "session_id":session.session_id(),"idempotency_key":key,
                    "expected_turn_id":turn, "expected_scope":scope
                })).await;
                assert_eq!(refused["error"]["code"], "E_CONFLICT");
                assert!(!signal.is_cancelled());
            }
            let interrupt = daemon.rpc("session.interrupt", json!({
                "session_id":session.session_id(),"idempotency_key":"stop",
                "expected_turn_id":accepted["result"]["turn_id"],"expected_scope":target
            })).await;
            assert!(interrupt["result"].is_object(), "{interrupt}");
            let interrupt_seq = interrupt["result"]["interrupt_seq"].as_u64().unwrap();
            assert!(first_seq < second_seq && second_seq < interrupt_seq);
            assert_eq!(event_by_type(&mut events, "run.interrupt_requested").await["seq"], interrupt_seq);
            signal.cancelled().await;
            assert_eq!(event_by_type(&mut events, "run.settled").await["payload"]["aborted"], true);

            let mut unavailable = session.model().unwrap();
            unavailable.provider = "unconfigured-w18-test-provider".into();
            session.agent().set_model(unavailable);
            let accepted = daemon.rpc("session.prompt", prompt("failure", json!([]))).await;
            assert!(accepted["result"].is_object(), "{accepted}");
            let third_seq = run_sequence(&accepted, &event_by_type(&mut events, "run.accepted").await);
            let failure = event_by_type(&mut events, "run.failed").await;
            assert!(interrupt_seq < third_seq && third_seq < failure["seq"].as_u64().unwrap());
            assert_eq!(failure["payload"]["turn_id"], accepted["result"]["turn_id"]);
            assert_eq!(failure["payload"]["error"]["code"], "authentication_failed");
            session.dispose();
        }).await.unwrap();
    }).await;
}
