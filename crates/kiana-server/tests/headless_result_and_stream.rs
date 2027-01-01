//! 验证 headless 结果、结构化提醒和双工输入的退出契约。

use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use kiana_agent_core::budget::{
    BudgetConfig, BudgetController, BudgetSnapshot, BudgetStatus, BudgetStopReason,
};
use kiana_agent_core::{Agent, AgentMessage, AgentOptions};
use kiana_ai::model_refusal::MODEL_REFUSAL_DIAGNOSTIC;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantMessageDiagnostic, Message, StopReason,
    TextContent, TextKind,
};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_ext_api::types::{ForkOptions, NewSessionOptions, SwitchSessionOptions};
use kiana_ext_api::{BoxFuture, LocalBoxFuture};
use kiana_protocol::permission::PermissionPromptRequest;
use kiana_protocol::result::{PermissionDenial, ResultObject};
use kiana_server::last_message::LastMessageWriter;
use kiana_server::stdio_control::StdioControl;
use kiana_server::{
    HeadlessStreamOptions, PrintErrorSink, PrintModeOptions, PrintOutputMode, PrintRuntimeHost,
    PrintSession, RawStdout, run_headless_stream_mode_with_host_and_error_sink,
    run_print_mode_with_host_and_last_message,
};
use kiana_session::agent_session::external_permission::ExternalPermissionHandler;
use kiana_session::agent_session::{
    AgentSession, AgentSessionError, AgentSessionEventListener, AgentSessionUnsubscribe,
    ExtensionBindings, PromptOptions, SessionStats, SessionStatsTokens,
};
use kiana_session::agent_session_runtime::{ForkSessionResult, SessionReplacementResult};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session::{AgentSessionEvent, panel_commands};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, DuplexStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

fn run(future: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(tokio::task::LocalSet::new().run_until(async {
        tokio::time::timeout(Duration::from_secs(10), future)
            .await
            .unwrap();
    }));
}

#[derive(Default)]
struct Output {
    lines: Mutex<Vec<String>>,
    errors: Mutex<Vec<String>>,
    changed: Notify,
}

impl Output {
    fn values(&self) -> Vec<Value> {
        self.lines
            .lock()
            .unwrap()
            .iter()
            .map(|line| {
                let line = line.strip_suffix('\n').unwrap();
                assert!(!line.contains('\n'));
                kiana_json::js_parse::parse(line).unwrap()
            })
            .collect()
    }

    fn results(&self) -> Vec<Value> {
        self.values()
            .into_iter()
            .filter(|value| value["type"] == "result")
            .collect()
    }

    async fn wait_for_lines(&self, count: usize) {
        while self.lines.lock().unwrap().len() < count {
            self.changed.notified().await;
        }
    }

    fn errors(&self) -> Vec<String> {
        self.errors.lock().unwrap().clone()
    }
}

impl RawStdout for Output {
    fn write_raw(&self, text: &str) {
        self.lines.lock().unwrap().push(text.to_owned());
        self.changed.notify_one();
    }

    fn wait_for_backpressure(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn flush(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn take_over(&self) {}
}

impl PrintErrorSink for Output {
    fn write_line(&self, text: &str) {
        self.errors.lock().unwrap().push(text.to_owned());
    }
}

#[derive(Default)]
enum Wait {
    #[default]
    None,
    Abort,
    Gate(Arc<Notify>),
    Permission,
}

struct Turn {
    reply: Option<&'static str>,
    stop: Option<StopReason>,
    error: bool,
    structured: Option<Value>,
    exhausted: bool,
    refused: bool,
    reply_prefix: Option<&'static str>,
    replace_history: bool,
    cost: f64,
    wait: Wait,
    denials: Vec<PermissionDenial>,
}

impl Default for Turn {
    fn default() -> Self {
        Self {
            reply: Some("  answer\u{feff}"),
            stop: Some(StopReason::Stop),
            error: false,
            structured: None,
            exhausted: false,
            refused: false,
            reply_prefix: None,
            replace_history: false,
            cost: 0.25,
            wait: Wait::None,
            denials: Vec::new(),
        }
    }
}

#[derive(Default)]
struct State {
    script: VecDeque<Turn>,
    prompts: Vec<String>,
    messages: Vec<AgentMessage>,
    cost: f64,
    turns: u64,
    starts: usize,
    aborts: usize,
    listener: Option<AgentSessionEventListener>,
    permission: Option<Arc<dyn ExternalPermissionHandler>>,
    denials: Vec<PermissionDenial>,
    structured: Option<Value>,
    exhausted: bool,
}

#[derive(Default)]
struct ScriptedSession {
    state: Mutex<State>,
    schema: bool,
    budget: Option<(Agent, BudgetSnapshot)>,
    real_session: Option<AgentSession>,
    prompt_started: Notify,
    aborted: Notify,
}

impl ScriptedSession {
    fn scripted(turns: impl IntoIterator<Item = Turn>) -> Self {
        Self {
            state: Mutex::new(State {
                script: turns.into_iter().collect(),
                turns: 7,
                cost: 0.75,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn prompts(&self) -> Vec<String> {
        self.state.lock().unwrap().prompts.clone()
    }
}

#[async_trait(?Send)]
impl PrintSession for ScriptedSession {
    fn agent_session(&self) -> AgentSession {
        self.real_session
            .as_ref()
            .expect("real panel session")
            .clone()
    }

    fn messages(&self) -> Vec<AgentMessage> {
        self.state.lock().unwrap().messages.clone()
    }

    fn session_id(&self) -> String {
        self.real_session
            .as_ref()
            .map_or_else(|| "headless-session".into(), AgentSession::session_id)
    }

    fn session_stats(&self) -> SessionStats {
        let state = self.state.lock().unwrap();
        let turns = state.turns as f64;
        SessionStats {
            session_file: None,
            session_id: self.session_id(),
            user_messages: 0,
            assistant_messages: state.turns,
            tool_calls: 0,
            tool_results: 0,
            total_messages: 0,
            tokens: SessionStatsTokens {
                input: 3.0 * turns,
                output: 5.0 * turns,
                cache_read: 7.0 * turns,
                cache_write: 11.0 * turns,
                total: 26.0 * turns,
                cache_read_evidence: None,
            },
            cost: state.cost,
            context_usage: None,
        }
    }

    fn agent(&self) -> Option<Agent> {
        self.budget.as_ref().map(|(agent, _)| agent.clone())
    }

    fn budget_snapshot(&self) -> Option<BudgetSnapshot> {
        self.budget.as_ref().map(|(_, snapshot)| snapshot.clone())
    }

    fn header_json(&self) -> Value {
        json!({"type": "session", "id": "headless-session"})
    }

    fn subscribe(&self, listener: AgentSessionEventListener) -> AgentSessionUnsubscribe {
        self.state.lock().unwrap().listener = Some(listener);
        Box::new(|| {})
    }

    async fn bind_extensions(&self, _bindings: ExtensionBindings) {}

    fn set_external_permission_handler(&self, handler: Arc<dyn ExternalPermissionHandler>) {
        self.state.lock().unwrap().permission = Some(handler);
    }

    fn begin_invocation(&self) {
        let mut state = self.state.lock().unwrap();
        state.starts += 1;
        state.denials.clear();
        state.structured = None;
        state.exhausted = false;
    }

    fn request_abort(&self) {
        self.state.lock().unwrap().aborts += 1;
        self.aborted.notify_one();
    }

    fn structured_output_enabled(&self) -> bool {
        self.schema
    }

    fn structured_output(&self) -> Option<Value> {
        self.state.lock().unwrap().structured.clone()
    }

    fn structured_output_max_retries_exceeded(&self) -> bool {
        self.state.lock().unwrap().exhausted
    }

    fn permission_denials(&self) -> Vec<PermissionDenial> {
        self.state.lock().unwrap().denials.clone()
    }

    async fn prompt(&self, text: String, _options: PromptOptions) -> Result<(), AgentSessionError> {
        let (mut turn, listener, permission) = {
            let mut state = self.state.lock().unwrap();
            state.prompts.push(text);
            (
                state.script.pop_front().expect("unexpected prompt"),
                state.listener.clone(),
                state.permission.clone(),
            )
        };
        if let Some(listener) = &listener {
            listener(&AgentSessionEvent::AgentStart);
        }
        self.prompt_started.notify_one();
        match turn.wait {
            Wait::None => {}
            Wait::Abort => self.aborted.notified().await,
            Wait::Gate(gate) => gate.notified().await,
            Wait::Permission => {
                let outcome = permission
                    .unwrap()
                    .decide(
                        PermissionPromptRequest {
                            tool_name: "Write".into(),
                            input: json!({}),
                            tool_use_id: None,
                            permission_suggestions: Vec::new(),
                            blocked_path: None,
                            decision_reason: None,
                            title: None,
                            display_name: None,
                            description: None,
                        },
                        CancellationToken::new(),
                    )
                    .await;
                if let Err(error) = outcome {
                    turn.denials.push(PermissionDenial {
                        tool_name: "Write".into(),
                        reason: error.to_string(),
                        target: String::new(),
                    });
                }
            }
        }
        let mut state = self.state.lock().unwrap();
        if turn.replace_history {
            state.messages.clear();
        }
        state.denials.extend(turn.denials);
        state.structured = turn.structured;
        state.exhausted = turn.exhausted;
        if let Some(stop_reason) = turn.stop {
            let content = turn
                .reply_prefix
                .into_iter()
                .chain(turn.reply)
                .map(|text| {
                    AssistantContentBlock::Text(TextContent {
                        kind_text: TextKind::Text,
                        text: text.into(),
                        text_signature: None,
                    })
                })
                .collect();
            let message = AgentMessage::Standard(Message::Assistant(AssistantMessage {
                content,
                stop_reason,
                diagnostics: turn.refused.then(|| {
                    vec![AssistantMessageDiagnostic {
                        kind: MODEL_REFUSAL_DIAGNOSTIC.into(),
                        details: Some(kiana_ai::types::JsonObject::from([(
                            "contentIndex".to_owned(),
                            json!(usize::from(turn.reply_prefix.is_some())),
                        )])),
                        ..Default::default()
                    }]
                }),
                error_message: turn.error.then(|| "provider secret error".into()),
                ..Default::default()
            }));
            state.messages.push(message.clone());
            state.turns += 1;
            state.cost += turn.cost;
            drop(state);
            if turn.refused
                && let Some(listener) = listener
            {
                listener(&AgentSessionEvent::MessageEnd { message });
            }
        }
        if turn.error {
            Err(AgentSessionError::Other("provider secret error".into()))
        } else {
            Ok(())
        }
    }
}

struct Host(Arc<ScriptedSession>);

#[async_trait(?Send)]
impl PrintRuntimeHost for Host {
    fn session(&self) -> Arc<dyn PrintSession> {
        self.0.clone()
    }

    fn set_rebind_session(
        &self,
        _callback: Arc<dyn Fn() -> LocalBoxFuture<'static, ()> + Send + Sync>,
    ) {
    }

    async fn new_session(
        &self,
        _options: Option<NewSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        unreachable!()
    }

    async fn fork(
        &self,
        _entry_id: String,
        _options: Option<ForkOptions>,
    ) -> Result<ForkSessionResult, String> {
        unreachable!()
    }

    async fn switch_session(
        &self,
        _session_path: String,
        _options: Option<SwitchSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        unreachable!()
    }

    async fn dispose(&self) {}
}

async fn print(
    session: Arc<ScriptedSession>,
    mode: PrintOutputMode,
    messages: &[&str],
    writer: Option<LastMessageWriter>,
) -> (i32, Arc<Output>) {
    let output = Arc::new(Output::default());
    let code = run_print_mode_with_host_and_last_message(
        Arc::new(Host(session)),
        PrintModeOptions {
            mode,
            messages: messages.iter().map(|text| (*text).to_owned()).collect(),
            ..Default::default()
        },
        output.clone(),
        output.clone(),
        writer,
    )
    .await;
    (code, output)
}

#[test]
fn result_success_and_error_exit_codes_for_json_and_json_result() {
    run(async {
        for mode in [PrintOutputMode::Json, PrintOutputMode::JsonResult] {
            for (stop, reason, error, code) in [
                (Some(StopReason::Stop), json!("stop"), false, 1),
                (Some(StopReason::Length), json!("length"), false, 1),
                (Some(StopReason::Aborted), json!("aborted"), false, 1),
                (Some(StopReason::Error), json!("error"), false, 1),
                (Some(StopReason::Pending), json!("pending"), false, 1),
                (Some(StopReason::ToolUse), json!("toolUse"), false, 0),
                (Some(StopReason::Deferred), json!("deferred"), false, 0),
                (None, Value::Null, true, 1),
                (None, Value::Null, false, 1),
            ] {
                let (exit, output) = print(
                    Arc::new(ScriptedSession::scripted([Turn {
                        stop,
                        error,
                        reply: None,
                        cost: f64::INFINITY,
                        ..Default::default()
                    }])),
                    mode,
                    &["prompt"],
                    None,
                )
                .await;
                assert_eq!(exit, code);
                let values = output.values();
                if mode == PrintOutputMode::Json {
                    let lines = output.lines.lock().unwrap();
                    assert_eq!(
                        &lines[..2],
                        [
                            "{\"type\":\"session\",\"id\":\"headless-session\"}\n",
                            "{\"type\":\"agent_start\"}\n",
                        ]
                    );
                    assert_eq!(values.len(), 3);
                } else {
                    assert_eq!(values.len(), 1);
                }
                let result = values.last().unwrap();
                ResultObject::from_json_value(result).unwrap();
                assert_eq!(result["type"], "result");
                assert_eq!(result["is_error"], code == 1);
                assert_eq!(
                    result["subtype"],
                    if code == 0 {
                        "success"
                    } else {
                        "error_during_execution"
                    }
                );
                assert_eq!(result["stop_reason"], reason);
                assert_eq!(
                    result["result"],
                    if stop == Some(StopReason::Stop) {
                        kiana_core::content_retry::no_answer_failure_message(0)
                    } else {
                        String::new()
                    }
                );
                assert_eq!(result["num_turns"], u64::from(stop.is_some()));
                assert_eq!(result["total_cost_usd"], 0);
                if mode == PrintOutputMode::JsonResult && stop == Some(StopReason::Length) {
                    assert_eq!(
                        output.errors(),
                        ["Response was truncated: the model reached its output token limit."]
                    );
                } else {
                    assert!(output.errors().is_empty());
                }
            }

            let denial = PermissionDenial {
                tool_name: "Write".into(),
                reason: "rule denied".into(),
                target: String::new(),
            };
            let session = Arc::new(ScriptedSession::scripted([
                Turn {
                    reply: None,
                    stop: Some(StopReason::Error),
                    denials: vec![denial.clone(), denial],
                    ..Default::default()
                },
                Turn::default(),
            ]));
            let (exit, output) = print(session.clone(), mode, &["first", "second"], None).await;
            assert_eq!(exit, 0);
            let results = output.results();
            assert_eq!(results.len(), 2);
            assert_eq!(results[0]["is_error"], true);
            assert_eq!(
                results[0]["permission_denials"],
                json!([{
                    "tool_name": "Write", "reason": "rule denied", "target": ""
                }])
            );
            assert_eq!(results[1]["permission_denials"], json!([]));
            assert_eq!(results[1]["result"], "answer");
            for result in results {
                assert_eq!(result["session_id"], "headless-session");
                assert_eq!(result["num_turns"], 1);
                assert_eq!(result["total_cost_usd"], 0.25);
                assert_eq!(
                    result["usage"],
                    json!({
                        "input": 3, "output": 5, "cacheRead": 7, "cacheWrite": 11,
                        "totalTokens": 26, "cost": 0.25
                    })
                );
            }
            assert_eq!(session.state.lock().unwrap().starts, 2);
        }

        let (exit, output) = print(
            Arc::new(ScriptedSession::scripted([Turn::default()])),
            PrintOutputMode::Text,
            &["prompt"],
            None,
        )
        .await;
        assert_eq!(exit, 0);
        assert_eq!(*output.lines.lock().unwrap(), ["  answer\u{feff}\n"]);
        assert!(output.errors().is_empty());
    });
}

#[test]
fn text_output_keeps_the_decisions_section_from_the_final_reply() {
    run(async {
        let reply =
            "做完了。\n\n我替你决定了什么\n- 用 SQLite：影响：无需安装数据库；不同意可改 config。";
        let (exit, output) = print(
            Arc::new(ScriptedSession::scripted([Turn {
                reply: Some(reply),
                ..Default::default()
            }])),
            PrintOutputMode::Text,
            &["prompt"],
            None,
        )
        .await;
        assert_eq!(exit, 0);
        assert_eq!(*output.lines.lock().unwrap(), [format!("{reply}\n")]);
        assert!(output.errors().is_empty());
    });
}

#[test]
fn result_budget_all_four_caps_mapping() {
    run(async {
        let model = kiana_ai::types::Model::default();
        for (reason, kind, limit, used) in [
            (BudgetStopReason::TurnCapped, "turn", 2.0, 3.0),
            (BudgetStopReason::TokenCapped, "token", 100.0, 110.0),
            (BudgetStopReason::CostCapped, "cost", 2.0, 2.25),
            (BudgetStopReason::TimeCapped, "wallClock", 900.0, 1000.0),
        ] {
            let agent = Agent::new(AgentOptions {
                stream_fn: Some(Arc::new(|_, _, _| {
                    unreachable!("budget fixture does not stream")
                })),
                ..Default::default()
            })
            .unwrap();
            agent.set_budget(Some(Arc::new(Mutex::new(BudgetController::new(
                BudgetConfig {
                    max_turns: Some(2),
                    max_tokens: Some(100),
                    max_cost_usd: Some(2.0),
                    max_wall_clock_ms: Some(900),
                    ..Default::default()
                },
                &model,
            )))));
            let snapshot = BudgetSnapshot {
                turns: 3,
                tokens: 110,
                cost_usd: 2.25,
                elapsed_ms: 1000,
                status: BudgetStatus::Capped { reason },
                cost_unknown: false,
                forced_final: None,
                stop_reason: Some(reason),
            };
            let mut session = ScriptedSession::scripted([Turn {
                stop: None,
                ..Default::default()
            }]);
            session.budget = Some((agent, snapshot));
            let (exit, output) = print(
                Arc::new(session),
                PrintOutputMode::JsonResult,
                &["prompt"],
                None,
            )
            .await;
            let values = output.values();
            let result = &values[0];
            assert_eq!(exit, 1);
            assert_eq!(result["subtype"], "error_budget");
            assert_eq!(result["is_error"], true);
            assert_eq!(result["stop_reason"], reason.as_str());
            assert_eq!(result["budget"]["kind"], kind);
            assert_eq!(result["budget"]["limit"].as_f64(), Some(limit));
            assert_eq!(result["budget"]["used"].as_f64(), Some(used));
            assert_eq!(
                result.as_object().unwrap().keys().next_back().unwrap(),
                "budget"
            );
        }
    });
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("kiana-headless-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn result_json_result_panel_command_without_model_call() {
    run(async {
        let scratch = Scratch::new();
        let cwd = scratch.0.to_str().unwrap().to_owned();
        let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
            models_path: ModelsPathOption::Disabled,
            allow_model_network: false,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        let real_session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.clone()),
            agent_dir: Some(cwd.clone()),
            model_runtime: Some(model_runtime),
            settings_manager: Some(SettingsManager::in_memory(Default::default())),
            session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
            memory_enabled_override: Some(false),
            ..Default::default()
        })
        .await
        .unwrap()
        .session;
        let expected = panel_commands::execute_headless(&real_session, "/permissions")
            .await
            .unwrap()
            .unwrap();
        let session_id = real_session.session_id();
        let session = Arc::new(ScriptedSession {
            real_session: Some(real_session),
            ..ScriptedSession::scripted([Turn::default()])
        });
        let (exit, output) = print(
            session.clone(),
            PrintOutputMode::JsonResult,
            &["/permissions"],
            None,
        )
        .await;
        let values = output.values();
        assert_eq!(exit, 0);
        assert!(session.prompts().is_empty());
        assert_eq!(values.len(), 1);
        assert_eq!(values[0]["subtype"], "success");
        assert_eq!(values[0]["result"], expected);
        assert_eq!(values[0]["session_id"], session_id);
        assert_eq!(values[0]["num_turns"], 0);
        assert!(values[0]["stop_reason"].is_null());

        let (exit, output) = print(
            session.clone(),
            PrintOutputMode::Json,
            &["/permissions"],
            None,
        )
        .await;
        assert_eq!(exit, 0);
        assert_eq!(session.prompts(), ["/permissions"]);
        assert_eq!(output.results()[0]["result"], "answer");
        session.agent_session().dispose();
    });
}

#[test]
fn structured_output_reminder_retry_and_exhaustion() {
    run(async {
        const REMINDER: &str =
            "You MUST call the StructuredOutput tool to complete this request. Call this tool now.";
        const EXHAUSTED: &str = "Error: Failed to provide valid structured output after 5 attempts";
        let structured = json!({"format": "valid"});
        for (script, prompts, code) in [
            (
                vec![
                    Turn::default(),
                    Turn {
                        structured: Some(structured.clone()),
                        ..Default::default()
                    },
                ],
                2,
                0,
            ),
            (
                vec![Turn {
                    structured: Some(structured.clone()),
                    ..Default::default()
                }],
                1,
                0,
            ),
            (
                vec![Turn {
                    exhausted: true,
                    ..Default::default()
                }],
                1,
                1,
            ),
            ((0..6).map(|_| Turn::default()).collect(), 6, 1),
        ] {
            let session = Arc::new(ScriptedSession {
                schema: true,
                ..ScriptedSession::scripted(script)
            });
            let (exit, output) = print(
                session.clone(),
                PrintOutputMode::JsonResult,
                &["prompt"],
                None,
            )
            .await;
            assert_eq!(exit, code);
            let mut expected = vec!["prompt"];
            expected.resize(prompts, REMINDER);
            assert_eq!(session.prompts(), expected);
            assert_eq!(session.state.lock().unwrap().starts, 1);
            let results = output.results();
            assert_eq!(results.len(), 1);
            assert_eq!(results[0]["num_turns"], prompts as u64);
            assert_eq!(results[0]["usage"]["input"], 3 * prompts as u64);
            if exit == 0 {
                assert_eq!(results[0]["subtype"], "success");
                assert_eq!(results[0]["structured_output"], structured);
                assert!(output.errors().is_empty());
            } else {
                assert_eq!(results[0]["subtype"], "error_max_structured_output_retries");
                assert!(results[0]["structured_output"].is_null());
                assert_eq!(output.errors(), [EXHAUSTED]);
            }
        }

        for stop in [
            StopReason::Error,
            StopReason::Aborted,
            StopReason::TurnCapped,
        ] {
            let session = Arc::new(ScriptedSession {
                schema: true,
                ..ScriptedSession::scripted([
                    Turn::default(),
                    Turn {
                        stop: Some(stop),
                        ..Default::default()
                    },
                ])
            });
            let (exit, output) = print(
                session.clone(),
                PrintOutputMode::JsonResult,
                &["prompt"],
                None,
            )
            .await;
            assert_eq!(exit, 1);
            assert_eq!(session.prompts(), ["prompt", REMINDER]);
            assert!(output.errors().is_empty());
        }
    });
}

#[test]
fn last_message_writes_on_success_structured_fallback_and_skips_on_error() {
    run(async {
        let scratch = Scratch::new();
        let path = scratch.0.join("out");
        for (mode, turn, expected, code) in [
            (PrintOutputMode::Text, Turn::default(), "answer", 0),
            (
                PrintOutputMode::JsonResult,
                Turn {
                    reply: None,
                    structured: Some(json!({"answer": 1.0})),
                    ..Default::default()
                },
                "{\"answer\":1}",
                0,
            ),
            (
                PrintOutputMode::JsonResult,
                Turn {
                    reply: None,
                    stop: Some(StopReason::Error),
                    ..Default::default()
                },
                "old",
                1,
            ),
            (
                PrintOutputMode::JsonResult,
                Turn {
                    reply: None,
                    stop: Some(StopReason::Aborted),
                    ..Default::default()
                },
                "old",
                1,
            ),
            (
                PrintOutputMode::JsonResult,
                Turn {
                    reply: None,
                    stop: Some(StopReason::CostCapped),
                    ..Default::default()
                },
                "old",
                1,
            ),
            (
                PrintOutputMode::JsonResult,
                Turn {
                    reply: None,
                    exhausted: true,
                    ..Default::default()
                },
                "old",
                1,
            ),
            (
                PrintOutputMode::JsonResult,
                Turn {
                    reply: None,
                    ..Default::default()
                },
                "old",
                1,
            ),
        ] {
            let exhausted = turn.exhausted;
            std::fs::write(&path, "old").unwrap();
            let writer = LastMessageWriter::open(&path).unwrap();
            let (exit, output) = print(
                Arc::new(ScriptedSession::scripted([turn])),
                mode,
                &["prompt"],
                Some(writer),
            )
            .await;
            assert_eq!(exit, code);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
            if expected.is_empty() {
                assert_eq!(
                    output.errors(),
                    [format!(
                        "Warning: no last agent message; wrote empty content to {}",
                        path.display()
                    )]
                );
            } else if !exhausted {
                assert!(output.errors().is_empty());
            }
        }

        #[cfg(unix)]
        {
            let writer = LastMessageWriter::open(&path).unwrap();
            let original = scratch.0.join("original");
            std::fs::rename(&path, &original).unwrap();
            std::fs::write(&path, "replacement").unwrap();
            let (exit, output) = print(
                Arc::new(ScriptedSession::scripted([Turn::default()])),
                PrintOutputMode::JsonResult,
                &["prompt"],
                Some(writer),
            )
            .await;
            assert_eq!(exit, 1);
            assert_eq!(output.results()[0]["subtype"], "success");
            assert_eq!(
                output.errors(),
                [format!(
                    "Error: Failed to write --output-last-message file {}: output path was replaced",
                    path.display(),
                )]
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "replacement");
        }
    });
}

fn stream(
    session: Arc<ScriptedSession>,
    output: Arc<Output>,
    stdio: bool,
    last_message: Option<LastMessageWriter>,
) -> (DuplexStream, JoinHandle<i32>) {
    let (writer, reader) = tokio::io::duplex(4096);
    let stdio_control = stdio.then(|| {
        let output = output.clone();
        StdioControl::new(Arc::new(move |text| {
            output.write_raw(&text);
            Ok(())
        }))
    });
    let task = tokio::task::spawn_local(run_headless_stream_mode_with_host_and_error_sink(
        Arc::new(Host(session)),
        HeadlessStreamOptions {
            mode: PrintOutputMode::JsonResult,
            auto_approve_ask: true,
            stdio_control,
            last_message,
        },
        reader,
        output.clone(),
        output,
    ));
    (writer, task)
}

async fn send(input: &mut DuplexStream, value: Value) {
    let line = kiana_protocol::jsonl::serialize_json_line(&value);
    input.write_all(line.as_bytes()).await.unwrap();
}

fn user(content: Value) -> Value {
    json!({"type": "user", "message": {"role": "user", "content": content}})
}

fn control(id: &str, subtype: &str) -> Value {
    json!({"type": "control_request", "requestId": id, "request": {"subtype": subtype}})
}

#[test]
fn stream_input_backpressures_fast_producer_while_host_turn_is_blocked() {
    run(async {
        let gate = Arc::new(Notify::new());
        let mut turns = vec![Turn {
            reply: Some("reply zero"),
            wait: Wait::Gate(gate.clone()),
            ..Default::default()
        }];
        turns.extend((1..1000).map(|_| Turn {
            reply: Some("reply rest"),
            ..Default::default()
        }));
        let session = Arc::new(ScriptedSession::scripted(turns));
        let output = Arc::new(Output::default());
        let (mut input, task) = stream(session.clone(), output.clone(), false, None);
        let written = Arc::new(AtomicUsize::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let writer = {
            let written = Arc::clone(&written);
            let done = Arc::clone(&done);
            tokio::task::spawn_local(async move {
                for index in 0..1000 {
                    send(&mut input, user(json!(index.to_string()))).await;
                    written.fetch_add(1, Ordering::SeqCst);
                }
                done.store(true, Ordering::SeqCst);
                input
            })
        };
        tokio::time::timeout(Duration::from_secs(5), session.prompt_started.notified())
            .await
            .expect("first prompt should start");
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(
            !done.load(Ordering::SeqCst),
            "fast producer should be backpressured while the host turn is blocked"
        );
        let written_before = written.load(Ordering::SeqCst);
        assert!(written_before > 0);
        assert!(
            written_before < 500,
            "input queues should bound accepted frames, got {written_before}"
        );

        gate.notify_one();
        let mut input = tokio::time::timeout(Duration::from_secs(5), writer)
            .await
            .expect("writer should finish after gate release")
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.prompts().len() < 1000 {
            assert!(
                Instant::now() < deadline,
                "accepted frames were not all processed, got {}",
                session.prompts().len()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            session.prompts(),
            (0..1000).map(|index| index.to_string()).collect::<Vec<_>>()
        );
        send(&mut input, control("end", "end_session")).await;
        assert_eq!(task.await.unwrap(), 0);
        assert_eq!(output.results().len(), 1000);
        assert!(output.errors().is_empty());
    });
}

#[test]
fn stream_input_replies_to_unsupported_control_requests_while_input_is_open() {
    run(async {
        let output = Arc::new(Output::default());
        let session = Arc::new(ScriptedSession::default());
        let (mut input, task) = stream(session, output.clone(), false, None);
        let mut permission = control("permission-2", "can_use_tool");
        permission["request"]["tool_name"] = json!("read");
        permission["request"]["input"] = json!({});

        for (index, (request, id, subtype)) in [
            (control("query-1", "get_status"), "query-1", "get_status"),
            (permission, "permission-2", "can_use_tool"),
        ]
        .into_iter()
        .enumerate()
        {
            send(&mut input, request).await;
            output.wait_for_lines(index + 1).await;
            let frames = output.values();
            let frame = &frames[index];
            assert_eq!(frame["type"], "control_response");
            assert_eq!(frame["response"]["request_id"], id);
            assert_eq!(frame["response"]["subtype"], "error");
            assert_eq!(frame["response"]["error_info"]["code"], "invalid_request");
            assert!(
                frame["response"]["error"]
                    .as_str()
                    .unwrap()
                    .contains(subtype)
            );
        }

        send(&mut input, control("end", "end_session")).await;
        assert_eq!(task.await.unwrap(), 0);
        assert!(output.errors().is_empty());
    });
}

#[test]
fn stream_input_fifo_multi_turn_interrupt_end_session_eof_and_invalid_lines() {
    run(async {
        let gate = Arc::new(Notify::new());
        let session = Arc::new(ScriptedSession::scripted([
            Turn {
                reply: Some("reply one"),
                wait: Wait::Gate(gate.clone()),
                ..Default::default()
            },
            Turn {
                reply: Some("reply two"),
                ..Default::default()
            },
            Turn {
                reply: Some("reply three"),
                ..Default::default()
            },
        ]));
        let scratch = Scratch::new();
        let last = scratch.0.join("last");
        let output = Arc::new(Output::default());
        let (mut input, task) = stream(
            session.clone(),
            output.clone(),
            false,
            Some(LastMessageWriter::open(&last).unwrap()),
        );
        input
            .write_all(b"\r\n{\"type\":\"keep_alive\"}\n{\"type\":\"unknown\"}\n")
            .await
            .unwrap();
        send(&mut input, user(json!("one"))).await;
        session.prompt_started.notified().await;
        send(
            &mut input,
            user(json!([{"type":"text","text":"t"},{"type":"text","text":"wo"}])),
        )
        .await;
        input
            .write_all(br#"{"type":"user","message":{"role":"user","content":"three"}}"#)
            .await
            .unwrap();
        input.shutdown().await.unwrap();
        assert_eq!(session.prompts(), ["one"]);
        gate.notify_one();
        assert_eq!(task.await.unwrap(), 0);
        assert_eq!(session.prompts(), ["one", "two", "three"]);
        let results = output.results();
        assert_eq!(results.len(), 3);
        for (result, expected) in results
            .iter()
            .zip(["reply one", "reply two", "reply three"])
        {
            assert_eq!(result["result"], expected);
            assert_eq!(result["num_turns"], 1);
        }
        assert_eq!(std::fs::read_to_string(&last).unwrap(), "reply three");

        for (subtype, code, active) in [
            ("interrupt", 0, true),
            ("end_session", 1, true),
            ("interrupt", 0, false),
            ("end_session", 0, false),
        ] {
            let session = Arc::new(ScriptedSession::scripted([
                Turn {
                    wait: Wait::Abort,
                    ..Default::default()
                },
                Turn::default(),
            ]));
            let output = Arc::new(Output::default());
            let (mut input, task) = stream(session.clone(), output.clone(), false, None);
            if active {
                send(&mut input, user(json!("active"))).await;
                session.prompt_started.notified().await;
                send(&mut input, user(json!("queued"))).await;
            }
            send(&mut input, control("ctrl", subtype)).await;
            if subtype == "interrupt" {
                input.shutdown().await.unwrap();
            }
            assert_eq!(task.await.unwrap(), code);
            let values = output.values();
            let ack_index = usize::from(active);
            let ack = &values[ack_index];
            assert_eq!(ack["type"], "control_response");
            assert_eq!(ack["response"]["request_id"], "ctrl");
            assert_eq!(ack["response"]["subtype"], "success");
            if active {
                assert_eq!(values[0]["subtype"], "error_during_execution");
                assert_eq!(values[0]["stop_reason"], "aborted");
                assert_eq!(session.state.lock().unwrap().aborts, 1);
                if subtype == "interrupt" {
                    assert_eq!(session.prompts(), ["active", "queued"]);
                    assert_eq!(values[2]["subtype"], "success");
                } else {
                    assert_eq!(session.prompts(), ["active"]);
                    assert_eq!(values.len(), 2);
                }
            } else {
                assert!(session.prompts().is_empty());
                assert_eq!(values.len(), 1);
            }
        }

        let session = Arc::new(ScriptedSession::default());
        let output = Arc::new(Output::default());
        let (mut input, task) = stream(session, output.clone(), false, None);
        input.shutdown().await.unwrap();
        assert_eq!(task.await.unwrap(), 0);
        assert!(output.values().is_empty());

        for (line, expected) in [
            (
                "no JSON",
                "Error parsing streaming input at line 1, column ",
            ),
            (
                r#"{"type":"user","message":{"role":"assistant"}}"#,
                "Error: Invalid field 'message.role': expected \"user\"",
            ),
            (
                r#"{"type":"control_request","request_id":"missing"}"#,
                "Error: Missing request on control_request (expected an object)",
            ),
            (
                r#"{"type":"user","message":{"role":"user","content":[{"type":"image"}]}}"#,
                "Error: Unsupported content block type at 'message.content[0].type': expected \"text\"",
            ),
        ] {
            let session = Arc::new(ScriptedSession::scripted([Turn::default()]));
            let output = Arc::new(Output::default());
            let (mut input, task) = stream(session, output.clone(), false, None);
            send(&mut input, user(json!("first"))).await;
            output.wait_for_lines(1).await;
            input
                .write_all(format!("{line}\n").as_bytes())
                .await
                .unwrap();
            assert_eq!(task.await.unwrap(), 1);
            assert_eq!(output.results().len(), 1);
            let errors = output.errors();
            assert_eq!(errors.len(), 1);
            if line == "no JSON" {
                assert!(errors[0].starts_with(expected), "{errors:?}");
                assert!(
                    errors[0].ends_with("Input preview (byte length 7): [redacted] [redacted]"),
                    "{errors:?}"
                );
                assert!(!errors[0].contains(line), "{errors:?}");
            } else {
                assert_eq!(errors[0], expected);
            }
        }
    });
}

#[test]
fn stream_permission_response_cancel_and_eof_wake_pending_requests() {
    run(async {
        for action in ["allow", "cancel", "cancel_alias", "eof"] {
            let turns = (0..2).map(|_| Turn {
                wait: Wait::Permission,
                ..Default::default()
            });
            let session = Arc::new(ScriptedSession::scripted(turns));
            let output = Arc::new(Output::default());
            let (mut input, task) = stream(session, output.clone(), true, None);
            send(&mut input, user(json!("first"))).await;
            output.wait_for_lines(1).await;
            let request = output.values().remove(0);
            assert_eq!(request["type"], "control_request");
            let id = request["request_id"].as_str().unwrap();
            match action {
                "allow" => send(&mut input, json!({
                    "type": "control_response",
                    "response": {"requestId": id, "subtype": "success", "response": {"behavior": "allow", "updatedInput": {}}}
                })).await,
                "cancel" => send(&mut input, json!({"type": "control_cancel_request", "request_id": id})).await,
                "cancel_alias" => send(&mut input, json!({"type": "control_cancel_request", "requestId": id})).await,
                _ => send(&mut input, user(json!("second"))).await,
            }
            if action.starts_with("cancel") {
                output.wait_for_lines(2).await;
            }
            input.shutdown().await.unwrap();
            assert_eq!(task.await.unwrap(), 0);
            let results = output.results();
            assert_eq!(results.len(), if action == "eof" { 2 } else { 1 });
            for result in results {
                let denials = &result["permission_denials"];
                if action == "allow" {
                    assert_eq!(denials, &json!([]));
                } else {
                    assert_eq!(denials[0]["reason"], "Permission prompt was aborted.");
                }
            }
            assert_eq!(
                output
                    .values()
                    .iter()
                    .filter(|value| value["type"] == "control_request")
                    .count(),
                1
            );
        }
    });
}

#[test]
fn refusal_remains_a_failure_with_structured_output_enabled() {
    run(async {
        const REFUSAL: &str = "模型拒答：无法完成这个虚构请求。";
        for stop_reason in [StopReason::Error, StopReason::Length] {
            let session = Arc::new(ScriptedSession {
                schema: true,
                ..ScriptedSession::scripted([Turn {
                    reply: Some(REFUSAL),
                    reply_prefix: Some("普通正文"),
                    stop: Some(stop_reason),
                    refused: true,
                    ..Default::default()
                }])
            });
            let (exit, output) = print(
                session.clone(),
                PrintOutputMode::JsonResult,
                &["prompt"],
                None,
            )
            .await;
            assert_eq!(exit, 1);
            assert_eq!(session.prompts(), ["prompt"]);
            let results = output.results();
            assert_eq!(results[0]["is_error"], true);
            assert!(results[0]["result"].as_str().unwrap().contains(REFUSAL));
            assert_eq!(
                results[0]["content_blocks"],
                json!([
                    {"kind": "text", "text": "普通正文"},
                    {"kind": "refusal", "text": REFUSAL}
                ])
            );
            assert!(results[0]["structured_output"].is_null());
        }
        let (exit, output) = print(
            Arc::new(ScriptedSession::scripted([Turn {
                reply: Some(REFUSAL),
                stop: Some(StopReason::Error),
                refused: true,
                ..Default::default()
            }])),
            PrintOutputMode::Json,
            &["prompt"],
            None,
        )
        .await;
        assert_eq!(exit, 1);
        let event = output
            .values()
            .into_iter()
            .find(|value| value["type"] == "message_end")
            .expect("stream-json assistant event");
        let message = &event["message"];
        assert_eq!(message["diagnostics"][0]["type"], MODEL_REFUSAL_DIAGNOSTIC);
        assert_eq!(message["diagnostics"][0]["details"]["contentIndex"], 0);
        assert_eq!(message["content"][0]["text"], REFUSAL);

        let (exit, output) = print(
            Arc::new(ScriptedSession::scripted([Turn {
                reply: Some(REFUSAL),
                stop: Some(StopReason::Error),
                refused: true,
                ..Default::default()
            }])),
            PrintOutputMode::Text,
            &["prompt"],
            None,
        )
        .await;
        assert_eq!(exit, 1);
        assert_eq!(*output.lines.lock().unwrap(), [format!("{REFUSAL}\n")]);
    });
}

#[test]
fn prior_refusal_is_not_reused_when_next_invocation_fails_before_assistant() {
    run(async {
        for mode in [PrintOutputMode::Json, PrintOutputMode::JsonResult] {
            let session = Arc::new(ScriptedSession::scripted([
                Turn {
                    reply: Some("模型拒答：first"),
                    refused: true,
                    ..Default::default()
                },
                Turn {
                    stop: None,
                    error: true,
                    ..Default::default()
                },
            ]));
            let (first_exit, _) = print(session.clone(), mode, &["first"], None).await;
            assert_eq!(first_exit, 1);
            let (exit, output) = print(session, mode, &["second"], None).await;
            assert_eq!(exit, 1);
            let result = &output.results()[0];
            assert_eq!(result["is_error"], true);
            assert_eq!(result["result"], "");
            assert!(result.get("content_blocks").is_none());
        }
    });
}

#[test]
fn prior_refusal_is_not_reused_after_empty_aborted_assistant() {
    run(async {
        for mode in [PrintOutputMode::Json, PrintOutputMode::JsonResult] {
            let session = Arc::new(ScriptedSession::scripted([
                Turn {
                    reply: Some("模型拒答：first"),
                    refused: true,
                    ..Default::default()
                },
                Turn {
                    reply: None,
                    stop: Some(StopReason::Aborted),
                    ..Default::default()
                },
            ]));
            let (first_exit, _) = print(session.clone(), mode, &["first"], None).await;
            assert_eq!(first_exit, 1);
            let (exit, output) = print(session, mode, &["second"], None).await;
            assert_eq!(exit, 1);
            let result = &output.results()[0];
            assert_eq!(result["result"], "");
            assert!(result.get("content_blocks").is_none());
        }
    });
}

#[test]
fn legacy_host_with_replaced_history_fails_closed() {
    run(async {
        for (answer, refused) in [("new", false), ("模型拒答：new", true)] {
            let session = Arc::new(ScriptedSession::scripted([
                Turn {
                    reply: Some("prior"),
                    ..Default::default()
                },
                Turn {
                    reply: Some(answer),
                    refused,
                    replace_history: true,
                    ..Default::default()
                },
            ]));
            let _ = print(
                session.clone(),
                PrintOutputMode::JsonResult,
                &["first"],
                None,
            )
            .await;
            let (exit, output) =
                print(session, PrintOutputMode::JsonResult, &["second"], None).await;
            assert_eq!(exit, 1);
            assert_eq!(output.results()[0]["is_error"], true);
            assert_eq!(output.results()[0]["result"], "");
        }
    });
}

#[test]
fn legacy_host_without_a_completed_assistant_cannot_report_success() {
    run(async {
        let session = Arc::new(ScriptedSession::scripted([Turn {
            stop: None,
            error: false,
            ..Default::default()
        }]));
        let (exit, output) = print(session, PrintOutputMode::JsonResult, &["prompt"], None).await;
        assert_eq!(exit, 1);
        assert_eq!(output.results()[0]["is_error"], true);
        assert_eq!(output.results()[0]["result"], "");
    });
}
