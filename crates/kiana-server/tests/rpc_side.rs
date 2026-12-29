use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::compat::{ApiProvider, register_api_provider};
use kiana_ai::models::provider::ProviderStreams;
use kiana_ai::providers::faux::{
    FauxCore, FauxResponseStep, RegisterFauxProviderOptions, create_faux_core,
    faux_assistant_message,
};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::composer::{
    ProviderChatModelConfig, ProviderConfigInput, ProviderModelConfig, ProviderModelConfigBase,
};
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_ext_api::types::{ForkOptions, NewSessionOptions, SwitchSessionOptions};
use kiana_ext_api::{BoxFuture, LocalBoxFuture};
use kiana_server::RawStdout;
use kiana_server::rpc_mode::{AgentSessionFacade, RpcServer, RpcSessionHost};
use kiana_session::agent_session::AgentSession;
use kiana_session::agent_session::side::SIDE_CONCLUSION_TYPE;
use kiana_session::agent_session_runtime::{ForkSessionResult, SessionReplacementResult};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio::task::LocalSet;

#[derive(Default)]
struct CapturedOutput(Mutex<Vec<String>>);

impl RawStdout for CapturedOutput {
    fn write_raw(&self, text: &str) {
        self.0.lock().unwrap().push(text.to_string());
    }

    fn wait_for_backpressure(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn flush(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn take_over(&self) {}
}

struct SessionFacade(AgentSession);

impl AgentSessionFacade for SessionFacade {
    fn agent_session(&self) -> AgentSession {
        self.0.clone()
    }
}

struct SessionHost(Arc<dyn AgentSessionFacade>);

#[async_trait(?Send)]
impl RpcSessionHost for SessionHost {
    fn session(&self) -> Arc<dyn AgentSessionFacade> {
        Arc::clone(&self.0)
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

    async fn switch_session(
        &self,
        _session_path: String,
        _options: Option<SwitchSessionOptions>,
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

    async fn dispose(&self) {
        self.0.agent_session().dispose();
    }
}

struct Workspace(PathBuf);

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn install_extension_engine() -> std::rc::Rc<kiana_extensions::engine::JsEngine> {
    let engine = std::rc::Rc::new(kiana_extensions::engine::JsEngine::new().unwrap());
    {
        let _deadline = engine.deadline_guard(Duration::from_secs(2));
        kiana_extensions::engine::install(&engine).unwrap();
        kiana_extensions::runner::context::install(&engine).unwrap();
        kiana_extensions::runner::dispatch::install(std::rc::Rc::clone(&engine)).unwrap();
    }
    engine
}

struct Fixture {
    _engine: std::rc::Rc<kiana_extensions::engine::JsEngine>,
    server: Arc<RpcServer>,
    session: AgentSession,
    output: Arc<CapturedOutput>,
    faux: FauxCore,
    model_id: String,
    _workspace: Workspace,
}

impl Fixture {
    async fn new() -> Self {
        let engine = install_extension_engine();
        let workspace =
            Workspace(std::env::temp_dir().join(format!("kiana-side-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&workspace.0).unwrap();
        let cwd = workspace.0.to_str().unwrap().to_owned();

        let faux = create_faux_core(RegisterFauxProviderOptions::default());
        let model = faux.get_model(None).unwrap().clone();
        let model_id = format!("{}/{}", model.provider, model.id);
        register_api_provider(
            ApiProvider::from_streams(faux.api(), Arc::new(faux.clone())),
            None,
        );
        let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
            models_path: ModelsPathOption::Disabled,
            allow_model_network: false,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        let streams = faux.clone();
        runtime
            .register_provider(
                faux.provider(),
                ProviderConfigInput {
                    base_url: Some(model.base_url.clone()),
                    api: Some(faux.api().into()),
                    api_key: Some("fixture-key".into()),
                    models: Some(vec![ProviderModelConfig::Chat(ProviderChatModelConfig {
                        base: ProviderModelConfigBase {
                            id: model.id.clone(),
                            name: model.name.clone(),
                            input: model.input.clone(),
                            ..Default::default()
                        },
                        context_window: model.context_window.unwrap_or(128000) as f64,
                        max_tokens: model.max_tokens.unwrap_or(4096) as f64,
                        ..Default::default()
                    })]),
                    stream_simple: Some(Arc::new(move |model, context, options| {
                        streams.stream_simple(model, context, options)
                    })),
                    ..Default::default()
                },
            )
            .unwrap();
        let session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.clone()),
            agent_dir: Some(cwd.clone()),
            model: Some(model),
            model_runtime: Some(runtime),
            settings_manager: Some(SettingsManager::in_memory(
                serde_json::from_value(json!({"permissions": {"mode": "default"}})).unwrap(),
            )),
            session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
            memory_enabled_override: Some(false),
            ..Default::default()
        })
        .await
        .unwrap()
        .session;

        let output = Arc::new(CapturedOutput::default());
        let server = RpcServer::new(
            Arc::new(SessionHost(Arc::new(SessionFacade(session.clone())))),
            output.clone(),
        );
        server.rebind_session().await;
        // rebind 期间的会话事件不算旁路的。
        output.0.lock().unwrap().clear();
        Self {
            _engine: engine,
            server,
            session,
            output,
            faux,
            model_id,
            _workspace: workspace,
        }
    }

    async fn call(&self, command: Value) -> Value {
        let mut command = command;
        let id = uuid::Uuid::new_v4().to_string();
        command["id"] = json!(id);
        self.server
            .handle_input_line(&kiana_json::stringify(&command))
            .await;
        self.output
            .0
            .lock()
            .unwrap()
            .iter()
            .rev()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|value| value["type"] == "response" && value["id"] == id)
            .expect("RPC response")
    }

    async fn state(&self) -> Value {
        let response = self.call(json!({"type": "side_state"})).await;
        assert_eq!(response["success"], true, "{response}");
        response["data"].clone()
    }

    async fn wait_for_answer(&self, text: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let state = self.state().await;
                if state["visibleAnswer"] == json!(text) {
                    return state;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("side answer")
    }

    fn records(&self) -> Vec<Value> {
        self.output
            .0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect()
    }
}

fn text_response(text: &str) -> FauxResponseStep {
    faux_assistant_message(text, Default::default()).into()
}

#[tokio::test]
async fn rpc_side_open_prompt_and_close_leave_the_main_session_untouched() {
    LocalSet::new()
        .run_until(async {
            let fixture = Fixture::new().await;
            assert_eq!(fixture.session.messages().len(), 0);

            let state = fixture.state().await;
            assert_eq!(state["open"], false);

            let response = fixture.call(json!({"type": "side_open"})).await;
            assert_eq!(response["success"], true, "{response}");
            let data = &response["data"];
            assert_eq!(data["open"], true);
            assert_eq!(data["running"], false);
            assert_eq!(data["readonlyTools"], false);
            assert_eq!(data["visibleAnswer"], Value::Null);
            assert_eq!(data["messages"], json!([]));
            assert_eq!(data["model"], json!(fixture.model_id));
            assert_ne!(
                data["sessionId"].as_str().unwrap(),
                fixture.session.session_id()
            );

            fixture
                .faux
                .set_responses(vec![text_response("Side answer")]);
            let response = fixture
                .call(json!({"type": "side_prompt", "message": "What does this do?"}))
                .await;
            assert_eq!(response["success"], true, "{response}");
            assert_eq!(response["data"]["accepted"], true);

            let state = fixture.wait_for_answer("Side answer").await;
            assert_eq!(
                state["messages"],
                json!([["user", "What does this do?"], ["assistant", "Side answer"],])
            );

            // 主会话没有旁路的文本，也没有多出消息。
            assert_eq!(fixture.session.messages().len(), 0);
            assert!(!format!("{:?}", fixture.session.messages()).contains("Side answer"));

            // 旁路事件用 side_event 信封，主会话事件一条都没有。
            let records = fixture.records();
            assert!(
                records.iter().any(|record| record["type"] == "side_event"
                    && record["sessionId"] == state["sessionId"]
                    && record["event"]["type"].is_string()),
                "{records:?}"
            );
            assert!(
                records
                    .iter()
                    .all(|record| record["type"] != "message_end" && record["type"] != "turn_end"),
                "{records:?}"
            );

            let response = fixture.call(json!({"type": "side_close"})).await;
            assert_eq!(response["success"], true, "{response}");
            assert_eq!(response["data"]["open"], false);
            assert_eq!(fixture.state().await["open"], false);

            let response = fixture
                .call(json!({"type": "side_prompt", "message": "again"}))
                .await;
            assert_eq!(response["success"], false, "{response}");

            fixture.server.shutdown_for_signal(None).await;
        })
        .await;
}

#[tokio::test]
async fn rpc_side_bring_back_adds_one_conclusion_message_to_the_main_session() {
    LocalSet::new()
        .run_until(async {
            let fixture = Fixture::new().await;
            fixture.call(json!({"type": "side_open"})).await;
            fixture
                .faux
                .set_responses(vec![text_response("Side answer")]);
            fixture
                .call(json!({"type": "side_prompt", "message": "Question"}))
                .await;
            fixture.wait_for_answer("Side answer").await;

            let response = fixture
                .call(json!({"type": "side_bring_back", "text": "Side answer"}))
                .await;
            assert_eq!(response["success"], true, "{response}");
            assert_eq!(response["data"]["delivered"], true);

            let messages = fixture.session.messages();
            assert_eq!(messages.len(), 1);
            let AgentMessage::Custom(object) = &messages[0] else {
                panic!("expected a custom message, got {:?}", messages[0]);
            };
            assert_eq!(
                object.get("customType").and_then(Value::as_str),
                Some(SIDE_CONCLUSION_TYPE)
            );
            assert_eq!(object.get("content"), Some(&json!("Side answer")));
            assert_eq!(object.get("display"), Some(&json!(true)));
            assert_eq!(
                object
                    .get("details")
                    .and_then(|details| details["source"].as_str()),
                Some("side")
            );
            // 旁路还开着，只多这一条。
            assert_eq!(fixture.state().await["open"], true);

            fixture.server.shutdown_for_signal(None).await;
        })
        .await;
}

#[tokio::test]
async fn rpc_side_set_tools_set_model_abort_report_state() {
    LocalSet::new()
        .run_until(async {
            let fixture = Fixture::new().await;
            let response = fixture.call(json!({"type": "side_open"})).await;
            assert_eq!(response["success"], true, "{response}");

            let response = fixture
                .call(json!({"type": "side_set_tools", "enabled": true}))
                .await;
            assert_eq!(response["success"], true, "{response}");
            assert_eq!(response["data"]["readonlyTools"], true);

            let response = fixture
                .call(json!({"type": "side_set_tools", "enabled": false}))
                .await;
            assert_eq!(response["success"], true, "{response}");
            assert_eq!(response["data"]["readonlyTools"], false);

            let response = fixture
                .call(json!({"type": "side_set_model", "model": fixture.model_id}))
                .await;
            assert_eq!(response["success"], true, "{response}");
            assert_eq!(response["data"]["model"], json!(fixture.model_id));

            let response = fixture
                .call(json!({"type": "side_set_model", "model": "nobody/nothing"}))
                .await;
            assert_eq!(response["success"], false, "{response}");

            let response = fixture.call(json!({"type": "side_abort"})).await;
            assert_eq!(response["success"], true, "{response}");
            assert_eq!(response["data"]["open"], true);

            let response = fixture.call(json!({"type": "side_close"})).await;
            assert_eq!(response["success"], true, "{response}");
            assert_eq!(response["data"]["open"], false);

            // 关掉以后带结论也没有旁路可写。
            let response = fixture
                .call(json!({"type": "side_bring_back", "text": "late"}))
                .await;
            assert_eq!(response["success"], false, "{response}");

            fixture.server.shutdown_for_signal(None).await;
        })
        .await;
}

// Two independent loopback endpoints observe the actual request, including the
// copied transcript. No external provider or credential is used.
struct CountingHttp {
    address: std::net::SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl CountingHttp {
    async fn start() -> Self {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);
        let task = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let captured = Arc::clone(&captured);
                tokio::spawn(async move {
                    let mut bytes = Vec::new();
                    let mut chunk = [0; 4096];
                    let header_end = loop {
                        let n = socket.read(&mut chunk).await.unwrap();
                        if n == 0 {
                            return;
                        }
                        bytes.extend_from_slice(&chunk[..n]);
                        if let Some(pos) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let header = String::from_utf8_lossy(&bytes[..header_end]);
                    let length: usize = header
                        .lines()
                        .find_map(|line| {
                            let (key, value) = line.split_once(':')?;
                            key.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse().ok())
                                .flatten()
                        })
                        .unwrap();
                    while bytes.len() < header_end + length {
                        let n = socket.read(&mut chunk).await.unwrap();
                        if n == 0 {
                            return;
                        }
                        bytes.extend_from_slice(&chunk[..n]);
                    }
                    captured.lock().unwrap().push(
                        String::from_utf8(bytes[header_end..header_end + length].to_vec()).unwrap(),
                    );
                    let first = kiana_json::stringify(
                        &json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":{"role":"assistant","content":"ok"},"finish_reason":null}]}),
                    );
                    let last = kiana_json::stringify(
                        &json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":1,"total_tokens":11}}),
                    );
                    let body = format!("data: {first}\n\ndata: {last}\n\ndata: [DONE]\n\n");
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                });
            }
        });
        Self {
            address,
            requests,
            task,
        }
    }
}

impl Drop for CountingHttp {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[tokio::test]
async fn rpc_side_default_keeps_transcript_with_main_provider_until_explicit_choice() {
    LocalSet::new().run_until(async {
        // The dispatch registry is thread-local and holds only a weak reference.
        let _engine = install_extension_engine();
        let a = CountingHttp::start().await;
        let b = CountingHttp::start().await;
        let workspace = Workspace(std::env::temp_dir().join(format!("kiana-side-providers-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&workspace.0).unwrap();
        let cwd = workspace.0.to_str().unwrap().to_owned();
        let path = workspace.0.join("models.json");
        let models = json!({"providers": {
            "work-co": {"api":"openai-completions", "baseUrl":format!("http://{}/v1",a.address), "apiKey":"fixture-a", "models":[{"id":"big","name":"big","input":["text"],"contextWindow":32000,"maxTokens":1024,"cost":{"input":3,"output":15,"cacheRead":0,"cacheWrite":0}}]},
            "other-co": {"api":"openai-completions", "baseUrl":format!("http://{}/v1",b.address), "apiKey":"fixture-b", "models":[{"id":"tiny","name":"tiny","input":["text"],"contextWindow":32000,"maxTokens":1024,"cost":{"input":0.01,"output":0.02,"cacheRead":0,"cacheWrite":0}}]}
        }});
        std::fs::write(&path, kiana_json::stringify(&models)).unwrap();
        let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(Arc::new(AuthStorage::in_memory(Default::default()))),
            models_path: ModelsPathOption::Path(path.to_str().unwrap().to_string()),
            allow_model_network: false,
            ..Default::default()
        }).await.unwrap();
        let main_model = runtime.get_model("work-co", "big").unwrap();
        let session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.clone()), agent_dir: Some(cwd.clone()), model: Some(main_model), model_runtime: Some(runtime.clone()),
            settings_manager: Some(SettingsManager::in_memory(Default::default())),
            session_manager: Some(SessionManager::in_memory(&cwd, None, None).unwrap()),
            memory_enabled_override: Some(false), ..Default::default()
        }).await.unwrap().session;
        session.prompt("FIXTURE MAIN TEXT".into(), Default::default()).await.unwrap();
        let output = Arc::new(CapturedOutput::default());
        let server = RpcServer::new(Arc::new(SessionHost(Arc::new(SessionFacade(session)))), output.clone());
        server.rebind_session().await;
        let call = |command: Value| {
            let server = Arc::clone(&server);
            async move { server.handle_input_line(&kiana_json::stringify(&command)).await; }
        };
        call(json!({"type":"side_open","id":"open","message":"question"})).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if a.requests.lock().unwrap().len() >= 2 { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("side request");
        assert!(a.requests.lock().unwrap().last().unwrap().contains("FIXTURE MAIN TEXT"));
        assert!(b.requests.lock().unwrap().is_empty());
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                call(json!({"type":"side_state","id":"finished"})).await;
                let finished = output.0.lock().unwrap().iter().filter_map(|line| serde_json::from_str::<Value>(line).ok()).any(|v| v["id"] == "finished" && v["data"]["visibleAnswer"] == "ok" && v["data"]["running"] == false);
                if finished { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("side answer");
        // The RPC selection is an explicit instruction to use the other provider.
        call(json!({"type":"side_set_model","id":"model","model":"other-co/tiny"})).await;
        let response = output.0.lock().unwrap().iter().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find(|v| v["id"] == "model").unwrap();
        assert_eq!(response["success"], true, "{response}");
        call(json!({"type":"side_prompt","id":"ask","message":"follow-up"})).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if !b.requests.lock().unwrap().is_empty() { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("explicit side request");
        assert!(b.requests.lock().unwrap()[0].contains("FIXTURE MAIN TEXT"));
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                call(json!({"type":"side_state","id":"finished-b"})).await;
                let finished = output.0.lock().unwrap().iter().filter_map(|line| serde_json::from_str::<Value>(line).ok()).any(|v| v["id"] == "finished-b" && v["data"]["running"] == false);
                if finished { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("explicit side answer");
        call(json!({"type":"side_close","id":"close"})).await;
        call(json!({"type":"side_open","id":"reopen"})).await;
        let reopened = output.0.lock().unwrap().iter().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find(|v| v["id"] == "reopen").unwrap();
        assert_eq!(reopened["data"]["model"], "other-co/tiny");
        let mut reduced = models.clone();
        reduced["providers"].as_object_mut().unwrap().remove("other-co");
        std::fs::write(&path, kiana_json::stringify(&reduced)).unwrap();
        runtime.refresh(Default::default()).await.unwrap();
        assert!(runtime.get_model("other-co", "tiny").is_none());
        let a_before = a.requests.lock().unwrap().len();
        let b_before = b.requests.lock().unwrap().len();
        call(json!({"type":"side_prompt","id":"removed-open","message":"must not send"})).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let failed = output.0.lock().unwrap().iter().filter_map(|line| serde_json::from_str::<Value>(line).ok()).any(|v| v["type"] == "side_event" && v["event"]["type"] == "side_error" && v["event"]["error"].as_str().is_some_and(|error| error.contains("unavailable")));
                if failed { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("removed open model must fail");
        assert_eq!(a.requests.lock().unwrap().len(), a_before);
        assert_eq!(b.requests.lock().unwrap().len(), b_before);
        call(json!({"type":"side_close","id":"close-again"})).await;
        output.0.lock().unwrap().clear();
        call(json!({"type":"side_open","id":"missing","message":"must not send"})).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let failed = output.0.lock().unwrap().iter().filter_map(|line| serde_json::from_str::<Value>(line).ok()).any(|v| v["type"] == "side_event" && v["event"]["type"] == "side_error" && v["event"]["error"].as_str().is_some_and(|error| error.contains("unavailable")));
                if failed { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("missing selection must fail");
        assert_eq!(a.requests.lock().unwrap().len(), a_before);
        assert_eq!(b.requests.lock().unwrap().len(), b_before);
        std::fs::write(&path, kiana_json::stringify(&models)).unwrap();
        runtime.refresh(Default::default()).await.unwrap();
        call(json!({"type":"side_set_model","id":"reselect","model":"other-co/tiny"})).await;
        let response = output.0.lock().unwrap().iter().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find(|v| v["id"] == "reselect").unwrap();
        assert_eq!(response["success"], true, "{response}");
        call(json!({"type":"side_prompt","id":"after-reselect","message":"send after selection"})).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if b.requests.lock().unwrap().len() > b_before { break; }
                tokio::task::yield_now().await;
            }
        }).await.expect("reselected provider request");
        assert_eq!(a.requests.lock().unwrap().len(), a_before);
        server.shutdown_for_signal(None).await;
    }).await;
}
