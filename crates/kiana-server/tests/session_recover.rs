//! `session.recover` RPC、快照投影、CAS、并发与幂等契约（#257）。
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use kiana_ai::event_stream::AssistantMessageEventStream;
use kiana_ai::providers::faux::faux_assistant_message;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantMessageEvent, AssistantRole, DoneReason,
    Message, Model, ModelInputModality, StopReason, TextContent, ToolCall, ToolCallKind, Usage,
    UsageCost, UserContent, UserContentBlock, UserMessage, UserRole,
};
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_extensions::engine::JsEngine;
use kiana_server::v3_control::{Connection, LiveAdapter, V3Dispatcher};
use kiana_session::agent_session::AgentSession;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::{SessionEntry, SessionManager};
use serde_json::{Value, json};
use tokio::task::LocalSet;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const ORIGINAL: &str = "把季度总结写完";

fn user_message(text: &str, timestamp: i64) -> kiana_agent_core::AgentMessage {
    kiana_agent_core::AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text.into()),
        timestamp,
    }))
}

fn usage() -> Usage {
    Usage {
        input: 1,
        output: 1,
        cache_read: 0,
        cache_write: 0,
        total_tokens: 2,
        cost: UsageCost::default(),
        ..Default::default()
    }
}

fn assistant_call(id: &str) -> kiana_agent_core::AgentMessage {
    kiana_agent_core::AgentMessage::Standard(Message::Assistant(AssistantMessage {
        role: AssistantRole::Assistant,
        content: vec![AssistantContentBlock::ToolCall(ToolCall {
            kind_tool_call: ToolCallKind::ToolCall,
            id: id.into(),
            name: "bash".into(),
            arguments: json!({"command": "touch out.txt"})
                .as_object()
                .expect("tool arguments object")
                .clone()
                .into_iter()
                .collect(),
            ..Default::default()
        })],
        api: "openai-completions".into(),
        provider: "openai".into(),
        model: "fixture-model".into(),
        usage: usage(),
        stop_reason: StopReason::ToolUse,
        timestamp: 1_700_000_000_100,
        ..Default::default()
    }))
}

fn tool_result(id: &str) -> kiana_agent_core::AgentMessage {
    kiana_agent_core::AgentMessage::Standard(Message::ToolResult(
        kiana_ai::types::ToolResultMessage {
            role: kiana_ai::types::ToolResultRole::ToolResult,
            tool_call_id: id.into(),
            tool_name: "bash".into(),
            content: vec![UserContentBlock::Text(TextContent {
                kind_text: kiana_ai::types::TextKind::Text,
                text: "ok\nsecond line".into(),
                text_signature: None,
            })],
            details: None,
            usage: None,
            nested_calls: None,
            is_error: false,
            timestamp: 1_700_000_000_200,
            duration_ms: None,
        },
    ))
}

async fn handshake(
    dispatcher: &V3Dispatcher<LiveAdapter>,
    connection: &Connection,
    cancel: &CancellationToken,
) -> Value {
    let reply = dispatcher
        .dispatch(
            connection,
            json!({
                "v": 1,
                "schema_version": 3,
                "id": "hello",
                "method": "hello",
                "params": {
                    "protocol": {"min": 1, "max": 1},
                    "protocol_schema": {"min": 3, "max": 3},
                    "client": {"purpose": "desktop"},
                    "features": ["session.recover"],
                },
            }),
            cancel,
        )
        .await;
    assert_eq!(
        reply["result"]["schema_version"], 3,
        "hello failed: {reply}"
    );
    reply
}

/// A real turn dispatches extension events, so the engine has to exist before the model is asked.
fn install_extension_engine() -> Rc<JsEngine> {
    let engine = Rc::new(JsEngine::new().unwrap());
    {
        let _deadline = engine.deadline_guard(Duration::from_secs(2));
        kiana_extensions::engine::install(&engine).unwrap();
        kiana_extensions::runner::context::install(&engine).unwrap();
        kiana_extensions::runner::dispatch::install(Rc::clone(&engine)).unwrap();
    }
    engine
}

struct Fixture {
    _engine: Rc<JsEngine>,
    root: PathBuf,
    session: AgentSession,
    file: PathBuf,
    dispatcher: V3Dispatcher<LiveAdapter>,
    connection: Connection,
    hello: Value,
    cancel: CancellationToken,
    model_calls: Arc<AtomicUsize>,
    finish_turn: Arc<tokio::sync::Notify>,
}

impl Fixture {
    async fn new(work_store: bool, interrupted: bool, with_steps: bool) -> Self {
        Self::with_continuity(false, work_store, interrupted, with_steps).await
    }

    async fn local_host(interrupted: bool, with_steps: bool) -> Self {
        Self::with_continuity(true, true, interrupted, with_steps).await
    }

    async fn with_continuity(
        local_host: bool,
        work_store: bool,
        interrupted: bool,
        with_steps: bool,
    ) -> Self {
        let engine = install_extension_engine();
        let root = std::env::temp_dir().join(format!("kiana-session-recover-{}", Uuid::new_v4()));
        let cwd = root.join("project");
        let agent = root.join("agent");
        let sessions = root.join("sessions");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&agent).unwrap();
        std::fs::create_dir_all(&sessions).unwrap();
        let root = root.canonicalize().unwrap();
        let cwd_str = root.join("project").to_string_lossy().into_owned();
        let agent_str = root.join("agent").to_string_lossy().into_owned();
        let sessions_str = root.join("sessions").to_string_lossy().into_owned();

        let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            auth_path: Some(root.join("agent/auth.json").to_string_lossy().into_owned()),
            models_path: ModelsPathOption::Path(
                root.join("agent/models.json")
                    .to_string_lossy()
                    .into_owned(),
            ),
            allow_model_network: false,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        model_runtime
            .set_runtime_api_key("openai", "fixture-only", Default::default())
            .await
            .unwrap();
        let continuity = if local_host {
            ContinuityOptions::local_host(root.join("state"))
        } else {
            let mut continuity = ContinuityOptions::new(root.join("state"));
            continuity.background = false;
            continuity.checkpoints = false;
            continuity.work = work_store;
            continuity
        };

        let session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd_str.clone()),
            agent_dir: Some(agent_str),
            model_runtime: Some(model_runtime),
            model: Some(Model {
                id: "fixture-model".into(),
                provider: "openai".into(),
                api: "openai-completions".into(),
                input: vec![ModelInputModality::Text],
                context_window: Some(32_768),
                max_tokens: Some(1_024),
                ..Default::default()
            }),
            session_manager: Some(
                SessionManager::create(&cwd_str, Some(&sessions_str), None).unwrap(),
            ),
            settings_manager: Some(SettingsManager::in_memory(Default::default())),
            continuity: Some(continuity),
            no_tools: Some(NoTools::All),
            memory_enabled_override: Some(false),
            ..Default::default()
        })
        .await
        .unwrap()
        .session;
        let file = PathBuf::from(session.session_file().unwrap());

        let model_calls = Arc::new(AtomicUsize::new(0));
        let finish_turn = Arc::new(tokio::sync::Notify::new());
        session.agent().set_stream_function(Arc::new({
            let model_calls = Arc::clone(&model_calls);
            let finish_turn = Arc::clone(&finish_turn);
            move |_, _, _| {
                model_calls.fetch_add(1, Ordering::SeqCst);
                let finish_turn = Arc::clone(&finish_turn);
                Box::pin(async move {
                    finish_turn.notified().await;
                    let message = faux_assistant_message("续跑完成", Default::default());
                    let stream = AssistantMessageEventStream::new();
                    stream
                        .push(AssistantMessageEvent::Done {
                            reason: DoneReason::Stop,
                            message: Box::new(message.clone()),
                        })
                        .unwrap();
                    stream.end(message);
                    Ok(stream)
                })
            }
        }));

        if interrupted {
            session.with_session_manager_mut(|manager| {
                manager
                    .append_message(user_message(ORIGINAL, 1_700_000_000_000))
                    .unwrap();
                if with_steps {
                    manager.append_message(assistant_call("c_ok")).unwrap();
                    manager.append_message(assistant_call("c_unk")).unwrap();
                    manager
                        .append_custom_entry(
                            "kiana.tool-dispatch",
                            Some(json!({"toolCallId": "c_ok"})),
                        )
                        .unwrap();
                    manager
                        .append_custom_entry(
                            "kiana.tool-dispatch",
                            Some(json!({"toolCallId": "c_unk"})),
                        )
                        .unwrap();
                    manager.append_message(tool_result("c_ok")).unwrap();
                }
            });
            assert!(
                session.interrupted_task().is_some(),
                "expected interrupted task"
            );
        }

        let dispatcher = V3Dispatcher::new(LiveAdapter::new(session.clone()));
        let cancel = CancellationToken::new();
        let connection = Connection::stdio(cancel.clone());
        let hello = handshake(&dispatcher, &connection, &cancel).await;
        Self {
            _engine: engine,
            root,
            session,
            file,
            dispatcher,
            connection,
            hello,
            cancel,
            model_calls,
            finish_turn,
        }
    }

    async fn rpc(&self, id: &str, method: &str, params: Value) -> Value {
        self.dispatcher
            .dispatch(
                &self.connection,
                json!({
                    "v": 1, "schema_version": 3, "id": id, "method": method, "params": params,
                }),
                &self.cancel,
            )
            .await
    }

    async fn recover(&self, action: &str, last: Option<&str>, key: &str) -> Value {
        let last_message = last.map(str::to_owned).unwrap_or_else(|| {
            self.session
                .interrupted_task()
                .map(|t| t.last_message)
                .unwrap_or_default()
        });
        self.rpc(
            &Uuid::new_v4().to_string(),
            "session.recover",
            recover_params(&self.session.session_id(), action, last_message, key),
        )
        .await
    }

    fn last_message(&self) -> String {
        self.session.interrupted_task().unwrap().last_message
    }

    async fn snapshot(&self) -> Value {
        self.rpc(
            &Uuid::new_v4().to_string(),
            "foreground.snapshot",
            json!({}),
        )
        .await
    }

    fn file_bytes(&self) -> Vec<u8> {
        std::fs::read(&self.file).unwrap()
    }
}

fn recover_params(session_id: &str, action: &str, last_message: String, key: &str) -> Value {
    json!({
        "session_id": session_id,
        "action": action,
        "expected_focus_epoch": 0,
        "expected_last_message": last_message,
        "idempotency_key": key,
    })
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.finish_turn.notify_waiters();
        self.session.dispose();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[tokio::test]
async fn session_recover_restart_writes_draft_and_dismissed_without_model() {
    LocalSet::new()
        .run_until(async {
            let fx = Fixture::new(false, true, false).await;
            let before = fx.file_bytes();
            let last = fx.last_message();
            let reply = fx.recover("restart", Some(&last), "restart-1").await;
            let result = &reply["result"];
            assert_eq!(result["accepted"], true, "restart failed: {reply}");
            assert_eq!(result["applied"], true);
            assert_eq!(result["draft"], ORIGINAL);
            assert_eq!(fx.model_calls.load(Ordering::SeqCst), 0);

            let branch = fx.session.session_manager().get_branch(None);
            let tail: Vec<_> = branch.iter().rev().take(2).collect();
            assert!(matches!(tail[1], SessionEntry::Custom(c) if c.custom_type == "kiana.interruption-restart"));
            assert!(matches!(tail[0], SessionEntry::Custom(c) if c.custom_type == "kiana.interruption-dismissed" && c.data.as_ref() == Some(&Value::String(last.clone()))));
            let bytes_after = fx.file_bytes();
            assert!(bytes_after.len() > before.len());
            assert!(fx.session.interrupted_task().is_none());

            let second = fx.recover("restart", Some(&last), "restart-2").await;
            assert_eq!(second["error"]["code"], "E_CONFLICT", "{second}");
            assert_eq!(fx.file_bytes(), bytes_after, "second restart must not append");
            assert_eq!(fx.model_calls.load(Ordering::SeqCst), 0);
        })
        .await;
}

#[tokio::test]
async fn session_recover_discard_is_idempotent_and_byte_preserving() {
    LocalSet::new()
        .run_until(async {
            let fx = Fixture::new(false, true, false).await;
            let last = fx.last_message();
            let first = fx.recover("discard", Some(&last), "discard-1").await;
            assert_eq!(first["result"]["accepted"], true, "{first}");
            assert_eq!(first["result"]["applied"], true);
            assert_eq!(fx.session.interrupted_task(), None);
            let bytes_after_first = fx.file_bytes();

            let second = fx.recover("discard", Some(&last), "discard-2").await;
            assert_eq!(second["result"]["accepted"], true, "{second}");
            assert_eq!(second["result"]["applied"], false);
            assert_eq!(
                fx.file_bytes(),
                bytes_after_first,
                "second discard changed jsonl"
            );

            let clean = Fixture::new(false, false, false).await;
            // A session without messages has no file yet, and a no-op discard must not create one.
            let clean_bytes = std::fs::read(&clean.file).ok();
            let noop = clean
                .recover("discard", Some("none"), "discard-clean")
                .await;
            assert_eq!(noop["result"]["applied"], false, "{noop}");
            assert_eq!(std::fs::read(&clean.file).ok(), clean_bytes);
        })
        .await;
}

#[tokio::test]
async fn session_recover_work_session_is_rejected_and_snapshot_is_null() {
    LocalSet::new()
        .run_until(async {
            let fx = Fixture::new(true, true, false).await;
            assert!(fx.session.durable_work_store().is_some());
            fx.session.work_engine().open_pm_home().unwrap();
            assert!(
                fx.session.is_work_session(),
                "PM Home is a Work conversation"
            );
            let snap = fx.snapshot().await;
            assert_eq!(snap["result"]["interruption"], Value::Null, "{snap}");

            let reply = fx.recover("continue", None, "work-continue").await;
            assert_eq!(reply["error"]["code"], "E_INVALID_PARAMS", "{reply}");
            let restart = fx.recover("restart", None, "work-restart").await;
            assert_eq!(restart["error"]["code"], "E_INVALID_PARAMS");
            let discard = fx.recover("discard", None, "work-discard").await;
            assert_eq!(discard["error"]["code"], "E_INVALID_PARAMS");
            assert_eq!(fx.model_calls.load(Ordering::SeqCst), 0);
        })
        .await;
}

#[tokio::test]
async fn session_recover_local_host_agent_session_is_visible_and_recoverable() {
    LocalSet::new()
        .run_until(async {
            let fx = Fixture::local_host(true, false).await;
            assert!(
                fx.session.durable_work_store().is_some(),
                "local Host configures a durable Work store"
            );
            assert!(
                !fx.session.is_work_session(),
                "an ordinary Agent conversation is not a Work session"
            );

            let snap = fx.snapshot().await;
            let interruption = &snap["result"]["interruption"];
            assert_eq!(interruption["v"], 1, "{snap}");
            assert_eq!(interruption["original"], ORIGINAL);
            let last = fx.last_message();
            assert_eq!(interruption["last_message"], last);

            let reply = fx
                .recover("continue", Some(&last), "local-agent-continue")
                .await;
            assert_eq!(reply["result"]["accepted"], true, "{reply}");
            assert_eq!(reply["result"]["applied"], true);
            assert!(
                reply["result"]["turn_id"]
                    .as_str()
                    .is_some_and(|turn| !turn.is_empty()),
                "{reply}"
            );
            tokio::time::timeout(Duration::from_secs(5), async {
                while fx.model_calls.load(Ordering::SeqCst) == 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("model stream function should be entered once");
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(fx.model_calls.load(Ordering::SeqCst), 1);

            fx.finish_turn.notify_waiters();
            tokio::task::yield_now().await;
        })
        .await;
}

#[tokio::test]
async fn session_recover_features_snapshot_and_parameter_errors() {
    LocalSet::new()
        .run_until(async {
            let fx = Fixture::new(false, true, true).await;
            let features = fx.hello["result"]["features"]
                .as_array()
                .expect("hello features");
            assert!(
                features.iter().any(|f| f == "session.recover"),
                "features missing session.recover: {features:?}"
            );

            let snap = fx.snapshot().await;
            let interruption = &snap["result"]["interruption"];
            assert_eq!(interruption["v"], 1, "{interruption}");
            assert_eq!(interruption["original"], ORIGINAL);
            assert_eq!(interruption["last_message"], fx.last_message());
            assert!(interruption["has_images"].is_boolean());
            assert!(interruption["partial"].is_null() || interruption["partial"].is_string());
            let steps = interruption["steps"].as_array().expect("steps array");
            assert!(
                !steps.is_empty(),
                "expected non-empty steps: {interruption}"
            );
            for step in steps {
                assert!(
                    step["tool"].is_string() && step["summary"].is_string(),
                    "{step}"
                );
                let state = step["state"].as_str().unwrap();
                assert!(
                    matches!(state, "completed" | "failed" | "not_executed" | "unknown"),
                    "unexpected step state: {state}"
                );
                assert!(!step["summary"].as_str().unwrap().contains('\n'));
            }

            let sid = fx.session.session_id();
            let last = fx.last_message();
            let bad_last = fx
                .recover("discard", Some("wrong-last"), "k-bad-last")
                .await;
            assert_eq!(bad_last["error"]["code"], "E_CONFLICT");

            let mut wrong_session =
                recover_params("other-session", "discard", last.clone(), "k-other");
            wrong_session["expected_focus_epoch"] = json!(0);
            let other = fx.rpc("rpc-other", "session.recover", wrong_session).await;
            assert_eq!(other["error"]["code"], "E_NOT_FOUND", "{other}");

            let mut wrong_epoch = recover_params(&sid, "discard", last.clone(), "k-epoch");
            wrong_epoch["expected_focus_epoch"] = json!(99);
            let epoch = fx.rpc("rpc-epoch", "session.recover", wrong_epoch).await;
            assert_eq!(epoch["error"]["code"], "E_CONFLICT", "{epoch}");
            assert_eq!(
                epoch["error"]["data"]["reason"],
                json!("focus_epoch_mismatch"),
                "{epoch}"
            );

            for bad in [
                recover_params(&sid, "bogus", last.clone(), "k-a1"),
                recover_params(&sid, "continue", "".into(), "k-a2"),
                recover_params(&sid, "continue", last.clone(), "   "),
            ] {
                let invalid = fx
                    .rpc(&Uuid::new_v4().to_string(), "session.recover", bad)
                    .await;
                assert_eq!(invalid["error"]["code"], "E_INVALID_PARAMS", "{invalid}");
            }

            let discarded = fx.recover("discard", Some(&last), "k-clean").await;
            assert_eq!(discarded["result"]["applied"], true, "{discarded}");
            let snap_after = fx.snapshot().await;
            assert_eq!(snap_after["result"]["interruption"], Value::Null);
            assert_eq!(fx.model_calls.load(Ordering::SeqCst), 0);
        })
        .await;
}

#[tokio::test]
async fn session_recover_concurrent_continue_and_idempotency_cache() {
    LocalSet::new()
        .run_until(async {
            let fx = Fixture::new(false, true, false).await;
            let sid = fx.session.session_id();
            let last = fx.last_message();
            let conn_a = Connection::stdio(fx.cancel.clone());
            let conn_b = Connection::stdio(fx.cancel.clone());
            handshake(&fx.dispatcher, &conn_a, &fx.cancel).await;
            handshake(&fx.dispatcher, &conn_b, &fx.cancel).await;
            let p1 = fx.dispatcher.dispatch(
                &conn_a,
                json!({"v":1,"schema_version":3,"id":"c-a","method":"session.recover",
                    "params": recover_params(&sid, "continue", last.clone(), "same-key")}),
                &fx.cancel,
            );
            let p2 = fx.dispatcher.dispatch(
                &conn_b,
                json!({"v":1,"schema_version":3,"id":"c-b","method":"session.recover",
                    "params": recover_params(&sid, "continue", last.clone(), "other-key")}),
                &fx.cancel,
            );
            let (r1, r2) = tokio::join!(p1, p2);
            let accepted = [&r1, &r2]
                .iter()
                .filter(|r| r["result"]["accepted"] == true)
                .count();
            assert_eq!(accepted, 1, "expected one accepted continue: {r1} {r2}");
            let loser_code = if r1["result"]["accepted"] == true {
                &r2["error"]["code"]
            } else {
                &r1["error"]["code"]
            };
            assert!(
                loser_code == "E_SESSION_BUSY" || loser_code == "E_CONFLICT",
                "unexpected loser error: {r1} {r2}"
            );
            let winner = if r1["result"]["accepted"] == true {
                &r1
            } else {
                &r2
            };
            assert!(
                winner["result"]["turn_id"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty()),
                "{winner}"
            );

            // 两个连接的 principal_id 都是 "local"：winner 的 key 命中缓存直接回放，不重跑模型。
            let winner_key = if r1["result"]["accepted"] == true {
                "same-key"
            } else {
                "other-key"
            };
            let replay = fx
                .rpc(
                    "retry-1",
                    "session.recover",
                    recover_params(&sid, "continue", last.clone(), winner_key),
                )
                .await;
            assert_eq!(
                replay["result"], winner["result"],
                "same key + same params must replay: {replay}"
            );
            let mismatch = fx
                .rpc(
                    "retry-2",
                    "session.recover",
                    recover_params(&sid, "discard", last.clone(), winner_key),
                )
                .await;
            assert_eq!(
                mismatch["error"]["code"], "E_IDEMPOTENCY_MISMATCH",
                "{mismatch}"
            );

            tokio::time::timeout(Duration::from_secs(5), async {
                while fx.model_calls.load(Ordering::SeqCst) == 0 {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("model stream function should be entered once");
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(fx.model_calls.load(Ordering::SeqCst), 1);

            fx.finish_turn.notify_waiters();
            tokio::task::yield_now().await;
        })
        .await;
}
