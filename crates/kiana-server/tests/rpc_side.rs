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

struct Fixture {
    server: Arc<RpcServer>,
    session: AgentSession,
    output: Arc<CapturedOutput>,
    faux: FauxCore,
    model_id: String,
    _workspace: Workspace,
}

impl Fixture {
    async fn new() -> Self {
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
                records
                    .iter()
                    .any(|record| record["type"] == "side_event"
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
