use std::fs;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use kiana_ai::types::{Model, ModelInputModality};
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_ext_api::ui::{AskUserPromptAnswer, AskUserRequest};
use kiana_server::EventFeed;
use kiana_server::daemon::{DaemonConfig, DaemonServer};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, LocalSet};
use uuid::Uuid;

const AUTH: &str = "local-test-bearer";
const EVENT_TIMEOUT: Duration = Duration::from_secs(5);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("kiana-daemon-ui-pending-{}", Uuid::new_v4()));
        fs::create_dir_all(root.join("workspace")).unwrap();
        Self(root.canonicalize().unwrap())
    }

    fn workspace(&self) -> PathBuf {
        self.0.join("workspace")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Host {
    address: SocketAddr,
    session: kiana_session::agent_session::AgentSession,
    task: JoinHandle<std::io::Result<()>>,
}

impl Host {
    async fn start(scratch: &Scratch) -> Self {
        let workspace = scratch.workspace();
        let cwd = workspace.to_str().unwrap();
        let agent = scratch.0.join("agent");
        fs::create_dir_all(&agent).unwrap();
        let mut continuity = ContinuityOptions::new(scratch.0.join("state"));
        continuity.background = false;
        continuity.checkpoints = false;
        let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            auth_path: Some(agent.join("auth.json").to_string_lossy().into_owned()),
            models_path: ModelsPathOption::Path(
                agent.join("models.json").to_string_lossy().into_owned(),
            ),
            allow_model_network: false,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        let model = Model {
            id: "gpt-4o".into(),
            provider: "openai".into(),
            api: "openai-completions".into(),
            input: vec![ModelInputModality::Text],
            ..Default::default()
        };
        let session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.into()),
            agent_dir: Some(agent.to_string_lossy().into_owned()),
            model_runtime: Some(model_runtime),
            model: Some(model),
            session_manager: Some(SessionManager::create(cwd, agent.to_str(), None).unwrap()),
            settings_manager: Some(SettingsManager::create(cwd, agent.to_str().unwrap())),
            continuity: Some(continuity),
            no_tools: Some(NoTools::All),
            memory_enabled_override: Some(false),
            ..Default::default()
        })
        .await
        .unwrap()
        .session;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = DaemonServer::new(
            EventFeed::new(),
            DaemonConfig {
                auth_token: Some(AUTH.into()),
                ..DaemonConfig::default()
            },
        )
        .with_local_http(&workspace, session.clone())
        .unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(server.serve(listener));
        Self {
            address,
            session,
            task,
        }
    }

    async fn request(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let body = if body.is_null() {
            String::new()
        } else {
            kiana_json::stringify(&body)
        };
        let mut socket = TcpStream::connect(self.address).await.unwrap();
        socket
            .write_all(
                format!(
                    "{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {AUTH}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    self.address,
                    body.len(),
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut response = String::new();
        tokio::time::timeout(EVENT_TIMEOUT, socket.read_to_string(&mut response))
            .await
            .unwrap()
            .unwrap();
        let (headers, body) = response.split_once("\r\n\r\n").unwrap();
        let status = headers
            .split_ascii_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        (status, kiana_json::parse_native(body).unwrap())
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn pending_dialog(host: &Host) -> (String, Value) {
    tokio::time::timeout(EVENT_TIMEOUT, async {
        loop {
            let (status, body) = host
                .request("GET", "/extension/ui/pending", Value::Null)
                .await;
            assert_eq!(status, 200);
            if let Some(dialog) = body["requests"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["method"] == "ask_user")
            {
                return (
                    dialog["request_id"].as_str().unwrap().to_owned(),
                    dialog.clone(),
                );
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("expected a live pending ask_user dialog")
}

#[tokio::test]
async fn pending_ask_user_has_no_default_timeout_and_accepts_a_late_answer() {
    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let host = Host::start(&scratch).await;
            let ui = host.session.extension_runner().get_ui_context();
            let request: AskUserRequest = serde_json::from_value(json!({
                "questions": [{
                    "question": "Which target?", "header": "Tests",
                    "options": [{"label": "Unit"}, {"label": "Integration"}]
                }],
                "pending": true
            }))
            .unwrap();

            let ask = ui.ask_user(request, None);
            let respond = async {
                let (id, dialog) = pending_dialog(&host).await;
                assert_eq!(dialog["request"]["pending"], true);
                assert!(
                    dialog.get("timeout_ms").is_none(),
                    "pending ask_user must not get the daemon's 120s default timeout: {dialog}"
                );
                let body = json!({
                    "request_id": id,
                    "answers": [{"selectedIndices": [0], "other": null}],
                });
                assert_eq!(
                    host.request("POST", "/extension/ui/respond", body).await.0,
                    200
                );
            };
            let (result, ()) = tokio::join!(ask, respond);
            assert_eq!(
                result.unwrap(),
                vec![AskUserPromptAnswer {
                    selected_indices: vec![0],
                    other: None
                }]
            );
        })
        .await;
}
