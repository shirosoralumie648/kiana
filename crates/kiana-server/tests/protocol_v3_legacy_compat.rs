use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{
    AssistantMessage, AssistantMessageEvent, Message, StopReason, UserContent, UserMessage,
    UserRole,
};
use kiana_config::{
    auth::storage::AuthStorage,
    models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption},
    settings::SettingsManager,
};
use kiana_ext_api::{
    BoxFuture, LocalBoxFuture,
    types::{ExtensionError, ForkOptions, NewSessionOptions, SwitchSessionOptions},
    ui::NotifyKind,
};
use kiana_server::{
    RawStdout, RpcCommandType, RpcServer,
    rpc_mode::{AgentSessionFacade, RpcSessionHost},
    v3_control::legacy_projection::{deprecated_method, extension_ui_reply, is_legacy_method},
};
use kiana_session::{
    agent_session::{
        AgentSession, AgentSessionEvent, AgentSessionEventListener, AgentSessionUnsubscribe,
        ExtensionBindings,
    },
    agent_session_runtime::{ForkSessionResult, SessionReplacementResult},
    continuity::ContinuityOptions,
    sdk::{CreateAgentSessionOptions, create_agent_session},
};
use kiana_session_core::{session_manager::SessionManager, work_protocol::manifest};
use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt, sync::Notify};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Output(Mutex<Vec<String>>, Notify, AtomicBool);

impl Output {
    async fn wait_for_lines(&self, minimum: usize) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let changed = self.1.notified();
                if self.0.lock().unwrap().len() >= minimum {
                    break;
                }
                changed.await;
            }
        })
        .await
        .expect("protocol records arrived");
    }
}

impl RawStdout for Output {
    fn write_raw(&self, text: &str) {
        self.0.lock().unwrap().push(text.into());
        self.1.notify_one();
    }
    fn wait_for_backpressure(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
    fn flush(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
    fn take_over(&self) {
        self.2.store(true, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct SessionHooks {
    listener: Mutex<Option<AgentSessionEventListener>>,
    bindings: Mutex<Option<ExtensionBindings>>,
    disposed: AtomicBool,
}

#[derive(Clone)]
struct Facade(AgentSession, Option<Arc<SessionHooks>>);

#[async_trait(?Send)]
impl AgentSessionFacade for Facade {
    fn agent_session(&self) -> AgentSession {
        self.0.clone()
    }

    async fn bind_extensions(&self, bindings: ExtensionBindings) {
        if let Some(hooks) = &self.1 {
            *hooks.bindings.lock().unwrap() = Some(bindings);
        } else {
            self.0.bind_extensions(bindings).await;
        }
    }

    fn subscribe(&self, listener: AgentSessionEventListener) -> AgentSessionUnsubscribe {
        if let Some(hooks) = &self.1 {
            *hooks.listener.lock().unwrap() = Some(listener);
            let hooks = Arc::clone(hooks);
            Box::new(move || {
                hooks.listener.lock().unwrap().take();
            })
        } else {
            self.0.subscribe(listener)
        }
    }
}

#[async_trait(?Send)]
impl RpcSessionHost for Facade {
    fn session(&self) -> Arc<dyn AgentSessionFacade> {
        Arc::new(self.clone())
    }

    fn set_rebind_session(&self, _: Arc<dyn Fn() -> LocalBoxFuture<'static, ()> + Send + Sync>) {}

    async fn new_session(
        &self,
        _: Option<NewSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        Err("session replacement not supported by fixture".into())
    }

    async fn switch_session(
        &self,
        _: String,
        _: Option<SwitchSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        Err("session replacement not supported by fixture".into())
    }

    async fn fork(&self, _: String, _: Option<ForkOptions>) -> Result<ForkSessionResult, String> {
        Err("session replacement not supported by fixture".into())
    }

    async fn dispose(&self) {
        self.0.dispose();
        if let Some(hooks) = &self.1 {
            hooks.disposed.store(true, Ordering::SeqCst);
        }
    }
}

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn session() -> (Temp, AgentSession) {
    let root = Temp(std::env::temp_dir().join(format!("kiana-v3-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&root.0).unwrap();
    let cwd = root.0.to_str().unwrap();
    let models = ModelRuntime::create(CreateModelRuntimeOptions {
        credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
        models_path: ModelsPathOption::Disabled,
        allow_model_network: false,
        refresh_on_create: Some(false),
        ..Default::default()
    })
    .await
    .unwrap();
    let mut continuity = ContinuityOptions::new(root.0.join("state"));
    continuity.background = false;
    continuity.checkpoints = false;
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.into()),
        agent_dir: Some(root.0.join("agent").to_str().unwrap().into()),
        session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
        settings_manager: Some(SettingsManager::in_memory(Default::default())),
        continuity: Some(continuity),
        model_runtime: Some(models),
        memory_enabled_override: Some(false),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    (root, session)
}

#[test]
fn export_surface_only_grows_and_existing_jsonl_fixtures_keep_their_bytes() {
    let surface = &manifest()["legacy_surface"];
    let typed = surface["typed_methods"].as_array().unwrap();
    let work = surface["work_dispatch"].as_array().unwrap();
    assert_eq!((typed.len(), work.len()), (36, 6));
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/rpc_client/command_bodies.json")).unwrap();
    assert_eq!(RpcCommandType::ALL.len(), typed.len());
    for command in RpcCommandType::ALL {
        let name = command.as_str();
        assert!(typed.contains(&json!(name)), "{name}");
        assert!(
            fixture.as_object().unwrap().values().any(|line| {
                let line = line.as_str().unwrap();
                let parsed: Value = serde_json::from_str(line).unwrap();
                parsed["type"] == name
                    && kiana_server::serialize_json_line(&parsed) == format!("{line}\n")
            }),
            "{name}"
        );
    }
    for name in work {
        assert!(is_legacy_method(name.as_str().unwrap()), "{name}");
    }
    let responses: Value =
        serde_json::from_str(include_str!("fixtures/rpc_server/records.json")).unwrap();
    for line in responses
        .as_object()
        .unwrap()
        .values()
        .filter_map(Value::as_str)
    {
        let parsed: Value = serde_json::from_str(line).unwrap();
        assert_eq!(
            kiana_server::serialize_json_line(&parsed),
            format!("{line}\n")
        );
    }
}

#[tokio::test]
async fn legacy_dispatch_keeps_bytes_and_deprecated_methods_never_touch_the_live_work() {
    tokio::task::LocalSet::new().run_until(async {
        let (_root, session) = session().await;
        let work = session.create_work("objective", Vec::new()).await.unwrap();
        let stdout = Arc::new(Output::default());
        let server = RpcServer::new(Arc::new(Facade(session.clone(), None)), stdout.clone());
        server.handle_input_line(r#"{"type":"clear_queue","id":"legacy"}"#).await;
        assert_eq!(stdout.0.lock().unwrap().last().unwrap(),
            "{\"id\":\"legacy\",\"type\":\"response\",\"command\":\"clear_queue\",\"success\":true,\"data\":{\"steering\":[],\"followUp\":[]}}\n");
        for name in ["work.accept", "work.reject", "work.verify", "work.graph", "work.graph.walk"] {
            let deprecated = deprecated_method(name).unwrap();
            let replaced_by = deprecated.data.as_ref().unwrap()["replaced_by"].as_str().unwrap();
            server.handle_input_line(&kiana_json::js_object::stringify(&json!({
                "type":name,"id":"test","workId":work.work_id.0,"force":true,"reason":"explicit request",
            }))).await;
            let line: Value = serde_json::from_str(stdout.0.lock().unwrap().last().unwrap()).unwrap();
            assert_eq!(line["success"], false);
            assert!(line["error"].as_str().unwrap().contains("E_DEPRECATED_METHOD"));
            assert!(line["error"].as_str().unwrap().contains(replaced_by));
        }
        assert_eq!(session.work_headers().await.unwrap().as_slice(), &[work]);
    }).await;
}

#[tokio::test]
async fn checkpoint_requests_reject_stale_pickers_and_never_guess_a_turn() {
    tokio::task::LocalSet::new().run_until(async {
        let (_root, session) = session().await;
        let stdout = Arc::new(Output::default());
        let server = RpcServer::new(Arc::new(Facade(session.clone(), None)), stdout.clone());
        for (command, reason) in [
            (json!({"type":"list_checkpoints"}), ""),
            (json!({"type":"restore_checkpoint","entryId":"a","mode":"conversation","sessionId":"stale"}), "已经变化"),
            (json!({"type":"restore_checkpoint","entryId":"a","mode":"both","expectedLeafId":"stale"}), "已经变化"),
            (json!({"type":"restore_checkpoint","entryId":"a","mode":"invalid"}), "回退范围"),
            (json!({"type":"preview_checkpoint","entryId":"a"}), "没有代码检查点"),
            (json!({"type":"restore_checkpoint","entryId":"a","mode":"code"}), "没有代码检查点"),
        ] {
            server.handle_input_line(&kiana_json::js_object::stringify(&command)).await;
            let line = kiana_json::parse(stdout.0.lock().unwrap().last().unwrap()).unwrap();
            if reason.is_empty() {
                assert_eq!(line["success"], true, "{line}");
                assert_eq!(line["data"]["points"], json!([]));
                assert_eq!(line["data"]["sessionId"], session.session_id());
            } else {
                assert_eq!(line["success"], false);
                assert!(line["error"].as_str().unwrap().contains(reason), "{line}");
            }
        }
    }).await;
}

#[tokio::test]
async fn restore_checkpoint_conversation_undo_restores_previous_leaf() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (_root, session) = session().await;
            let (parent, turn, leaf) = session.with_session_manager_mut(|manager| {
                let assistant = |timestamp| {
                    AgentMessage::Standard(Message::Assistant(AssistantMessage {
                        timestamp,
                        stop_reason: StopReason::Stop,
                        ..Default::default()
                    }))
                };
                let user = |text: &str, timestamp| {
                    AgentMessage::Standard(Message::User(UserMessage {
                        role: UserRole::User,
                        content: UserContent::Text(text.into()),
                        timestamp,
                    }))
                };
                manager.append_message(user("Earlier question", 1)).unwrap();
                let parent = manager.append_message(assistant(2)).unwrap();
                let turn = manager
                    .append_message(user("Rewind to this question", 3))
                    .unwrap();
                let leaf = manager.append_message(assistant(4)).unwrap();
                (parent, turn, leaf)
            });
            assert_eq!(session.session_manager().get_leaf_id(), Some(leaf.as_str()));
            let stdout = Arc::new(Output::default());
            let server = RpcServer::new(Arc::new(Facade(session.clone(), None)), stdout.clone());
            server
                .handle_input_line(&kiana_json::js_object::stringify(&json!({
                    "type": "restore_checkpoint",
                    "entryId": turn,
                    "mode": "conversation",
                })))
                .await;
            let restored = kiana_json::parse(stdout.0.lock().unwrap().last().unwrap()).unwrap();
            assert_eq!(restored["success"], true, "{restored}");
            assert_eq!(restored["data"]["conversation"], true, "{restored}");
            assert_eq!(restored["data"]["canUndo"], true, "{restored}");
            assert_eq!(
                session.session_manager().get_leaf_id(),
                Some(parent.as_str())
            );
            let undo_id = restored["data"]["undoId"].as_str().unwrap().to_owned();
            server
                .handle_input_line(&kiana_json::js_object::stringify(&json!({
                    "type": "undo_checkpoint",
                    "undoId": undo_id,
                })))
                .await;
            let undone = kiana_json::parse(stdout.0.lock().unwrap().last().unwrap()).unwrap();
            assert_eq!(undone["success"], true, "{undone}");
            assert_eq!(undone["data"]["conversation"], true, "{undone}");
            assert_eq!(undone["data"]["code"], false, "{undone}");
            assert_eq!(session.session_manager().get_leaf_id(), Some(leaf.as_str()));
        })
        .await;
}

#[tokio::test]
async fn stdout_hello_dispatches_live_headers_and_archives_a_work() {
    async fn call(
        server: &Arc<RpcServer>,
        stdout: &Output,
        id: &str,
        method: &str,
        params: Value,
    ) -> Value {
        server
            .handle_input_line(&kiana_json::js_object::stringify(&json!({
                "v": 1, "id": id, "method": method, "params": params,
            })))
            .await;
        stdout
            .0
            .lock()
            .unwrap()
            .iter()
            .rev()
            .map(|line| kiana_json::parse_native(line).unwrap())
            .find(|frame| frame["id"] == id)
            .unwrap_or_else(|| panic!("no reply for {id}"))
    }

    tokio::task::LocalSet::new()
        .run_until(async {
            let (_root, session) = session().await;
            let work = session.create_work("objective", Vec::new()).await.unwrap();
            let stdout = Arc::new(Output::default());
            let server = RpcServer::new(Arc::new(Facade(session.clone(), None)), stdout.clone());
            let hello = call(
                &server,
                &stdout,
                "hello",
                "hello",
                json!({
                    "protocol": {"min": 1, "max": 1},
                    "protocol_schema": {"min": 3, "max": 3},
                    "client": {"purpose": "test"},
                }),
            )
            .await;
            assert_eq!(hello["result"]["schema_version"], 3, "{hello}");
            {
                let lines = stdout.0.lock().unwrap();
                assert_eq!(lines.len(), 2);
                let snapshot: Value = serde_json::from_str(&lines[1]).unwrap();
                assert_eq!(snapshot["type"], "foreground.snapshot");
                assert_eq!(
                    snapshot["payload"]["work_views"][0]["work_uid"],
                    work.work_uid
                );
            }
            let target = json!({"work_uid": work.work_uid});
            let reply = call(&server, &stdout, "header", "work.header", target.clone()).await;
            let header = &reply["result"]["view"];
            assert_eq!(header["goal_contract"]["objective"], "objective");
            let mut command = json!({
                "work_uid": work.work_uid,
                "command": "work.archive",
                "payload": {},
                "expected_revision": header["revision"],
                "expected_owner_epoch": header["owner_epoch"],
                "idempotency_key": "archive-unconfirmed",
            });
            let rejected = call(
                &server,
                &stdout,
                "unconfirmed",
                "work.command",
                command.clone(),
            )
            .await;
            assert_eq!(rejected["error"]["code"], "E_INVALID_PARAMS", "{rejected}");
            assert_eq!(
                session.work_headers().await.unwrap()[0].state.as_str(),
                "open"
            );

            command["payload"]["confirm"] = json!(true);
            command["idempotency_key"] = json!("archive-confirmed");
            let archived = call(&server, &stdout, "confirmed", "work.command", command).await;
            assert_eq!(archived["result"]["state"], "committed", "{archived}");
            assert_eq!(
                session.work_headers().await.unwrap()[0].state.as_str(),
                "archived"
            );
            let latest = call(&server, &stdout, "archived-header", "work.header", target).await;
            let latest = &latest["result"]["view"];
            assert_eq!(latest["lifecycle"], "Archived", "{latest}");
            assert_eq!(latest["revision"], header["revision"].as_u64().unwrap() + 1);
        })
        .await;
}

#[tokio::test]
async fn negotiated_v3_projects_session_events_and_keeps_stdio_free_of_legacy_frames() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let (_root, session) = session().await;
            let session_id = session.session_id();
            let stdout = Arc::new(Output::default());
            let hooks = Arc::new(SessionHooks::default());
            let host = Arc::new(Facade(session, Some(hooks.clone())));
            let server =
                RpcServer::new_with_stdio_token(host, stdout.clone(), Some("fixture-token".into()));
            let (mut input, reader) = tokio::io::duplex(4096);
            let cancel = CancellationToken::new();
            let run = tokio::task::spawn_local(server.run_with_input_options(
                reader,
                cancel.clone(),
                false,
            ));
            input
                .write_all(b"{\"type\":\"get_state\",\"id\":\"preauth\"}\n")
                .await
                .unwrap();
            stdout.wait_for_lines(1).await;
            input.write_all(concat!(
                r#"{"v":1,"id":"hello","method":"hello","params":{"protocol":{"min":1,"max":1},"#,
                r#""protocol_schema":{"min":3,"max":3},"client":{"purpose":"test"},"token":"fixture-token"}}"#,
                "\n",
            ).as_bytes()).await.unwrap();
            stdout.wait_for_lines(3).await;

            let emit = hooks.listener.lock().unwrap().clone().unwrap();
            let assistant = AssistantMessage {
                timestamp: 1234,
                stop_reason: StopReason::Stop,
                ..Default::default()
            };
            let message = AgentMessage::Standard(Message::Assistant(assistant.clone()));
            let delta = "first\n\t\u{1b}[31msecond password=\tfixture-value";
            for event in [
                AgentSessionEvent::AgentStart,
                AgentSessionEvent::TurnStart,
                AgentSessionEvent::MessageStart {
                    message: message.clone(),
                },
                AgentSessionEvent::MessageUpdate {
                    message: message.clone(),
                    assistant_message_event: AssistantMessageEvent::TextDelta {
                        content_index: 0,
                        delta: delta.into(),
                        partial: Box::new(assistant),
                    },
                },
                AgentSessionEvent::ToolExecutionStart {
                    tool_call_id: "tool-1".into(),
                    tool_name: "read".into(),
                    args: json!({"private": "omitted"}),
                    parent_tool_call_id: None,
                },
                AgentSessionEvent::PermissionRequested {
                    tool_name: "read".into(),
                    action: "read".into(),
                    summary: "read summary".into(),
                    target: "README.md".into(),
                    reason: "policy".into(),
                    approval_id: Some("approval-1".into()),
                },
                AgentSessionEvent::ToolExecutionUpdate {
                    tool_call_id: "tool-1".into(),
                    tool_name: "read".into(),
                    args: json!({}),
                    partial_result: json!({"content": [{"type":"text","text":"chunk\nnext"}]}),
                    parent_tool_call_id: None,
                },
                AgentSessionEvent::ToolExecutionEnd {
                    tool_call_id: "tool-1".into(),
                    tool_name: "read".into(),
                    result: json!("finished"),
                    is_error: false,
                    duration_ms: Some(4.0),
                    parent_tool_call_id: None,
                },
                AgentSessionEvent::MessageEnd {
                    message: message.clone(),
                },
                AgentSessionEvent::TurnEnd {
                    message: message.clone(),
                    tool_results: vec![],
                },
                AgentSessionEvent::AgentEnd {
                    messages: vec![message],
                    will_retry: false,
                },
                AgentSessionEvent::AgentSettled { aborted: false },
            ] {
                emit(&event);
            }
            let bindings = hooks.bindings.lock().unwrap().clone().unwrap();
            (bindings.on_error.unwrap())(ExtensionError {
                extension_path: "example.ts".into(),
                event: "turn_end".into(),
                error: "test diagnostic".into(),
                stack: None,
            });
            let ui = bindings.ui_context.unwrap();
            ui.notify("test notice", Some(NotifyKind::Info));
            let confirmation =
                tokio::time::timeout(Duration::from_secs(1), ui.confirm("title", "confirm", None))
                    .await
                    .unwrap();
            assert!(!confirmation);
            input
                .write_all(b"{\"type\":\"get_state\",\"id\":\"legacy\"}\n")
                .await
                .unwrap();

            stdout.wait_for_lines(19).await;
            let frames: Vec<Value> = stdout
                .0
                .lock()
                .unwrap()
                .iter()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            for frame in &frames {
                kiana_session_core::work_protocol::envelope::Frame::decode(frame.clone()).unwrap();
            }
            let (preauth, frames) = frames.split_first().unwrap();
            assert_eq!(preauth["id"], "preauth");
            assert_eq!(preauth["error"]["code"], "E_TOKEN_INVALID");
            assert_eq!(frames[0]["result"]["protocol_schema"], 3);
            assert_eq!(frames[1]["type"], "foreground.snapshot");
            let events: Vec<&Value> = frames[2..]
                .iter()
                .filter(|frame| frame["kind"] == "event")
                .collect();
            assert_eq!(
                events
                    .iter()
                    .map(|frame| frame["type"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                [
                    "run.started",
                    "turn.started",
                    "message.started",
                    "message.delta",
                    "tool.started",
                    "attention",
                    "tool.updated",
                    "tool.finished",
                    "message.finished",
                    "turn.finished",
                    "run.finished",
                    "run.settled",
                    "attention",
                    "attention",
                    "attention",
                ]
            );
            let first_seq = frames[1]["seq"].as_u64().unwrap() + 1;
            for (offset, event) in events.iter().enumerate() {
                assert_eq!(event["seq"], first_seq + offset as u64);
                assert_eq!(event["payload"]["session_id"], session_id);
            }
            assert_eq!(events[3]["payload"]["delta"], "first\n\tsecond [redacted]");
            assert!(events[3]["payload"].get("partial").is_none());
            assert_eq!(events[5]["payload"]["approval_id"], "approval-1");
            assert_eq!(events[6]["payload"]["output"], "chunk\nnext");
            assert_eq!(events[12]["payload"]["kind"], "extension_error");
            assert_eq!(events[13]["payload"]["method"], "notify");
            assert_eq!(events[14]["payload"]["method"], "confirm");
            let rejected = frames.iter().find(|frame| frame["id"] == "legacy").unwrap();
            assert!(rejected["error"]["code"].is_string());
            assert!(!stdout.2.load(Ordering::SeqCst));

            cancel.cancel();
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), run)
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
            assert!(hooks.disposed.load(Ordering::SeqCst));
            assert!(hooks.listener.lock().unwrap().is_none());
        })
        .await;
}

#[test]
fn low_fidelity_ui_reply_preserves_existing_options_and_cancellation() {
    for value in [
        json!({"confirmed":true}),
        json!({"value":"deny"}),
        json!({"cancelled":true}),
    ] {
        let mut event = json!({"type":"extension_ui_response","id":"srv-1"});
        event
            .as_object_mut()
            .unwrap()
            .extend(value.as_object().unwrap().clone());
        assert_eq!(extension_ui_reply(&event), Some(("srv-1", &event)));
    }
    assert!(extension_ui_reply(&json!({"type":"extension_ui_response","id":42})).is_none());
}
