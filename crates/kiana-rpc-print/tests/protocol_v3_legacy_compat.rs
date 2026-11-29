use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kiana_config::{
    auth::storage::AuthStorage,
    models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption},
    settings::SettingsManager,
};
use kiana_ext_api::{
    BoxFuture, LocalBoxFuture,
    types::{ForkOptions, NewSessionOptions, SwitchSessionOptions},
};
use kiana_rpc_print::{
    RawStdout, RpcCommandType, RpcServer,
    rpc_mode::{AgentSessionFacade, RpcSessionHost},
    v3_control::legacy_projection::{deprecated_method, extension_ui_reply, is_legacy_method},
};
use kiana_session::{
    agent_session::AgentSession,
    agent_session_runtime::{ForkSessionResult, SessionReplacementResult},
    sdk::{CreateAgentSessionOptions, create_agent_session},
};
use kiana_session_core::{session_manager::SessionManager, work_protocol::manifest};
use serde_json::{Value, json};

#[derive(Default)]
struct Output(Mutex<Vec<String>>);

impl RawStdout for Output {
    fn write_raw(&self, text: &str) {
        self.0.lock().unwrap().push(text.into());
    }
    fn wait_for_backpressure(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
    fn flush(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
    fn take_over(&self) {}
}

struct Facade(AgentSession);

impl AgentSessionFacade for Facade {
    fn agent_session(&self) -> AgentSession {
        self.0.clone()
    }
}

#[async_trait(?Send)]
impl RpcSessionHost for Facade {
    fn session(&self) -> Arc<dyn AgentSessionFacade> {
        Arc::new(Self(self.0.clone()))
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
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.into()),
        agent_dir: Some(root.0.join("agent").to_str().unwrap().into()),
        session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
        settings_manager: Some(SettingsManager::in_memory(
            serde_json::from_value(json!({"continuity":true})).unwrap(),
        )),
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
    assert_eq!((typed.len(), work.len()), (33, 6));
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
                    && kiana_rpc_print::serialize_json_line(&parsed) == format!("{line}\n")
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
            kiana_rpc_print::serialize_json_line(&parsed),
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
        let server = RpcServer::new(Arc::new(Facade(session.clone())), stdout.clone());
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
async fn stdout_hello_dispatches_live_headers_and_archives_a_work() {
    tokio::task::LocalSet::new().run_until(async {
        let (_root, session) = session().await;
        let work = session.create_work("objective", Vec::new()).await.unwrap();
        let stdout = Arc::new(Output::default());
        let server = RpcServer::new(Arc::new(Facade(session.clone())), stdout.clone());
        async fn call(server: &Arc<RpcServer>, method: &str, params: Value) {
            server.handle_input_line(&kiana_json::js_object::stringify(&json!({
                "v":1,"id":"test","method":method,"params":params,
            }))).await;
        }
        call(&server, "hello", json!({
            "protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},"client":{"purpose":"test"}
        })).await;
        {
            let lines = stdout.0.lock().unwrap();
            assert_eq!(lines.len(), 2);
            let snapshot: Value = serde_json::from_str(&lines[1]).unwrap();
            assert_eq!(snapshot["type"], "foreground.snapshot");
            assert_eq!(snapshot["payload"]["work_views"][0]["work_uid"], work.work_uid);
        }
        call(&server, "work.header", json!({"work_uid":work.work_uid})).await;
        let line: Value = serde_json::from_str(stdout.0.lock().unwrap().last().unwrap()).unwrap();
        assert_eq!(line["result"]["view"]["goal_contract"]["objective"], "objective");
        call(&server, "work.command", json!({
            "work_uid":work.work_uid,"command":"work.archive","payload":{},
            "expected_revision":line["result"]["view"]["revision"],"idempotency_key":"archive",
        })).await;
        assert_eq!(session.work_headers().await.unwrap()[0].state.as_str(), "archived");
    }).await;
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
