use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use kiana_ai::types::{Model, ModelInputModality};
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime, ModelsPathOption};
use kiana_config::settings::SettingsManager;
use kiana_ext_api::ui::{ExtensionUIDialogOptions, NotifyKind};
use kiana_server::EventFeed;
use kiana_server::daemon::{DaemonConfig, DaemonServer};
use kiana_session::agent_session::AgentSession;
use kiana_session::continuity::ContinuityOptions;
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, LocalSet};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const AUTH: &str = "local-test-bearer";
const EVENT_TIMEOUT: Duration = Duration::from_secs(5);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("kiana-local-http-{}", Uuid::new_v4()));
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
    session: AgentSession,
    task: JoinHandle<std::io::Result<()>>,
}

impl Host {
    async fn start(scratch: &Scratch, workspace: &Path) -> Self {
        Self::start_with_feed(scratch, workspace, EventFeed::new()).await
    }

    async fn start_with_feed(scratch: &Scratch, workspace: &Path, feed: EventFeed) -> Self {
        Self::start_with_models(scratch, workspace, feed, None, None, None).await
    }

    async fn start_with_models(
        scratch: &Scratch,
        workspace: &Path,
        feed: EventFeed,
        models_json: Option<String>,
        initial_model: Option<Model>,
        register_models: Option<Vec<kiana_config::models::composer::ProviderModelConfig>>,
    ) -> Self {
        let cwd = workspace.to_str().unwrap();
        let agent = scratch.0.join("agent");
        fs::create_dir_all(&agent).unwrap();
        let has_fixture_models = models_json.is_some();
        if let Some(raw) = models_json {
            fs::write(agent.join("models.json"), raw).unwrap();
        }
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
        if has_fixture_models {
            model_runtime
                .set_runtime_api_key("local-fixture", "fixture-local-key", Default::default())
                .await
                .unwrap();
        }
        if let Some(models) = register_models {
            let base_url = models
                .iter()
                .find_map(|entry| match entry {
                    kiana_config::models::composer::ProviderModelConfig::Chat(chat) => {
                        chat.base.base_url.clone()
                    }
                    _ => None,
                })
                .unwrap_or_else(|| "http://127.0.0.1:9/v1".into());
            model_runtime
                .register_provider(
                    "local-fixture",
                    kiana_config::models::composer::ProviderConfigInput {
                        base_url: Some(base_url),
                        api: Some("openai-completions".into()),
                        models: Some(models),
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        let model = initial_model.unwrap_or(Model {
            id: "gpt-4o".into(),
            provider: "openai".into(),
            api: "openai-completions".into(),
            input: vec![ModelInputModality::Text],
            ..Default::default()
        });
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
            feed,
            DaemonConfig {
                auth_token: Some(AUTH.into()),
                ..DaemonConfig::default()
            },
        )
        .with_local_http(workspace, session.clone())
        .unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(server.serve(listener));
        Self {
            address,
            session,
            task,
        }
    }

    async fn request(&self, method: &str, path: &str, auth: bool, body: Value) -> (u16, Value) {
        let auth = auth
            .then_some(format!("Authorization: Bearer {AUTH}\r\n"))
            .unwrap_or_default();
        let body = if body.is_null() {
            String::new()
        } else {
            kiana_json::stringify(&body)
        };
        let mut socket = TcpStream::connect(self.address).await.unwrap();
        socket.write_all(format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\n{auth}Content-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            self.address, body.len(),
        ).as_bytes()).await.unwrap();
        let mut response = String::new();
        // Model switch requests may intentionally wait for the five-second host ACK deadline.
        let timeout = if path == "/api/v1/models/active" && method == "PUT" {
            EVENT_TIMEOUT * 2
        } else {
            EVENT_TIMEOUT
        };
        tokio::time::timeout(timeout, socket.read_to_string(&mut response))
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

    async fn sse(&self) -> BufReader<TcpStream> {
        let mut socket = TcpStream::connect(self.address).await.unwrap();
        socket.write_all(format!(
            "GET /events HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {AUTH}\r\nAccept: text/event-stream\r\n\r\n",
            self.address,
        ).as_bytes()).await.unwrap();
        let mut socket = BufReader::new(socket);
        event(&mut socket, "server.connected").await;
        socket
    }

    async fn session_events(&self, session_id: &Value) -> BufReader<TcpStream> {
        let body = kiana_json::stringify(&json!({
            "v": 1, "schema_version": 3, "id": "session-events", "method": "sessions.subscribe",
            "params": {"session_id": session_id, "since": 0},
        }));
        let mut socket = TcpStream::connect(self.address).await.unwrap();
        socket.write_all(format!(
            "POST /rpc?stream=1 HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {AUTH}\r\nAccept: text/event-stream\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            self.address, body.len(),
        ).as_bytes()).await.unwrap();
        let mut reader = BufReader::new(socket);
        tokio::time::timeout(EVENT_TIMEOUT, async {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("HTTP/1.1 200"), "{line}");
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
        })
        .await
        .unwrap();
        reader
    }

    async fn websocket(&self) -> WebSocketStream<TcpStream> {
        self.websocket_path("/events").await
    }

    async fn websocket_path(&self, path: &str) -> WebSocketStream<TcpStream> {
        let request = format!("ws://{}{path}", self.address);
        let mut request = request.into_client_request().unwrap();
        request
            .headers_mut()
            .insert("authorization", format!("Bearer {AUTH}").parse().unwrap());
        let socket = TcpStream::connect(self.address).await.unwrap();
        let (mut ws, _) = tokio_tungstenite::client_async(request, socket)
            .await
            .unwrap();
        ws_event(&mut ws, "server.connected").await;
        ws
    }

    async fn space_id(&self) -> Value {
        let (status, spaces) = self
            .request("GET", "/api/v1/spaces", true, Value::Null)
            .await;
        assert_eq!(status, 200, "{spaces}");
        spaces[0]["space_id"].clone()
    }

    async fn v3(&self, method: &str, params: Value) -> Value {
        self.request(
            "POST",
            "/rpc",
            true,
            json!({
                "v": 1, "schema_version": 3, "id": Uuid::new_v4().to_string(),
                "method": method, "params": params,
            }),
        )
        .await
        .1
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn event(socket: &mut BufReader<TcpStream>, kind: &str) -> Value {
    tokio::time::timeout(EVENT_TIMEOUT, async {
        let mut line = String::new();
        loop {
            assert!(socket.read_line(&mut line).await.unwrap() > 0);
            if let Some(data) = line.strip_prefix("data: ") {
                let value = kiana_json::parse_native(data.trim()).unwrap();
                if value["type"] == kind {
                    return value;
                }
            }
            line.clear();
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no SSE {kind}"))
}

async fn ws_event(socket: &mut WebSocketStream<TcpStream>, kind: &str) -> Value {
    tokio::time::timeout(EVENT_TIMEOUT, async {
        while let Some(message) = socket.next().await {
            let message = message.unwrap();
            if let Ok(text) = message.to_text() {
                let value = kiana_json::parse_native(text).unwrap();
                if value["type"] == kind {
                    return value;
                }
            }
        }
        panic!("WebSocket closed before {kind}");
    })
    .await
    .unwrap_or_else(|_| panic!("no WebSocket {kind}"))
}

#[tokio::test]
async fn local_http_does_not_print_a_pairing_code_with_a_bearer() {
    const CHILD: &str = "KIANA_TEST_LOCAL_HTTP_STDERR_CHILD";
    if std::env::var_os(CHILD).is_some() {
        LocalSet::new()
            .run_until(async {
                let scratch = Scratch::new();
                let host = Host::start(&scratch, &scratch.workspace()).await;
                host.task.abort();
            })
            .await;
        return;
    }

    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            test_name!("local_http_does_not_print_a_pairing_code_with_a_bearer"),
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !String::from_utf8_lossy(&output.stderr)
            .to_ascii_lowercase()
            .contains("pairing code")
    );
}

#[tokio::test]
async fn file_watcher_delivers_external_edits_over_both_transports() {
    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let root = scratch.workspace();
            for ignored in [".git/objects", "target", "node_modules", "data"] {
                fs::create_dir_all(root.join(ignored)).unwrap();
            }
            let host = Host::start(&scratch, &root).await;
            let mut sse = host.sse().await;
            let mut ws = host.websocket().await;
            for ignored in [".git/objects", "target", "node_modules"] {
                fs::write(root.join(ignored).join("hidden"), "ignore").unwrap();
            }
            fs::write(root.join("source.rs"), "first").unwrap();
            fs::write(root.join("source.rs"), "second").unwrap();
            let changed = event(&mut sse, "workspace.files.changed").await;
            assert_eq!(changed["space_id"], host.space_id().await);
            assert_eq!(changed["paths"], json!(["source.rs"]));
            assert_eq!(changed["rescan"], false);
            let ws_changed = ws_event(&mut ws, "workspace.files.changed").await;
            assert_eq!(changed, ws_changed);

            fs::write(root.join("data/notes.txt"), "user workspace data").unwrap();
            assert_eq!(
                event(&mut sse, "workspace.files.changed").await["paths"],
                json!(["data/notes.txt"])
            );

            fs::create_dir(root.join("nested")).unwrap();
            assert_eq!(
                event(&mut sse, "workspace.files.changed").await["paths"],
                json!(["nested"])
            );
            fs::write(root.join("nested/file.txt"), "new subtree").unwrap();
            assert_eq!(
                event(&mut sse, "workspace.files.changed").await["paths"],
                json!(["nested/file.txt"])
            );
        })
        .await;
}

#[tokio::test]
async fn extension_dialogs_round_trip_and_expired_responses_are_rejected() {
    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let host = Host::start(&scratch, &scratch.workspace()).await;
            let mut sse = host.sse().await;
            let mut ws = host.websocket().await;
            assert!(host.session.extension_runner().has_ui());
            let ui = host.session.extension_runner().get_ui_context();
            ui.notify("visible", Some(NotifyKind::Warning));
            ui.set_status("key", None);
            let notify = event(&mut sse, "extension.ui.request").await;
            assert_eq!(notify["method"], "notify");
            assert_eq!(notify["level"], "warning");
            assert_eq!(ws_event(&mut ws, "extension.ui.request").await, notify);
            let status = event(&mut sse, "extension.ui.request").await;
            assert_eq!(status["method"], "set_status");
            assert_eq!(status["text"], Value::Null);
            assert_eq!(ws_event(&mut ws, "extension.ui.request").await, status);

            let confirm = ui.confirm("Confirm", "Proceed?", None);
            let respond = async {
                let request = event(&mut sse, "extension.ui.request").await;
                assert_eq!(request["method"], "confirm");
                assert_eq!(request["channel"], "volatile");
                assert_eq!(request["session_id"], host.session.session_id());
                assert_eq!(ws_event(&mut ws, "extension.ui.request").await, request);
                let body = json!({"request_id": request["request_id"], "confirmed": true});
                let path = "/extension/ui/respond";
                assert_eq!(host.request("POST", path, false, body.clone()).await.0, 401);
                let invalid = json!({"request_id": request["request_id"], "value": "wrong"});
                assert_eq!(host.request("POST", path, true, invalid).await.0, 400);
                assert_eq!(
                    host.request("POST", path, true, body.clone()).await,
                    (200, json!({"ok": true}))
                );
                let closed = event(&mut sse, "extension.ui.closed").await;
                assert_eq!(closed["request_id"], request["request_id"]);
                assert_eq!(ws_event(&mut ws, "extension.ui.closed").await, closed);
                assert_eq!(host.request("POST", path, true, body).await.0, 404);
            };
            assert!(tokio::join!(confirm, respond).0);

            let options = [String::from("yes"), String::from("no")];
            let select = ui.select("Select", &options, None);
            let respond = async {
                let request = event(&mut sse, "extension.ui.request").await;
                assert_eq!(request["options"], json!(options));
                let reply = json!({"request_id": request["request_id"], "value": "no"});
                assert_eq!(
                    host.request("POST", "/extension/ui/respond", true, reply)
                        .await
                        .0,
                    200
                );
            };
            assert_eq!(tokio::join!(select, respond).0.as_deref(), Some("no"));
            event(&mut sse, "extension.ui.closed").await;

            let cancel = CancellationToken::new();
            let input = ui.input(
                "Input",
                Some("placeholder"),
                Some(ExtensionUIDialogOptions {
                    signal: Some(cancel.clone()),
                    timeout: None,
                }),
            );
            let cancel_input = async {
                let request = event(&mut sse, "extension.ui.request").await;
                assert_eq!(request["placeholder"], "placeholder");
                cancel.cancel();
                let closed = event(&mut sse, "extension.ui.closed").await;
                assert_eq!(closed["request_id"], request["request_id"]);
            };
            assert!(tokio::join!(input, cancel_input).0.is_none());

            let timeout = ui.confirm(
                "Timeout",
                "No response",
                Some(ExtensionUIDialogOptions {
                    signal: None,
                    timeout: Some(30.0),
                }),
            );
            let watch = async {
                let request = event(&mut sse, "extension.ui.request").await;
                assert_eq!(request["timeout_ms"], 30);
                let closed = event(&mut sse, "extension.ui.closed").await;
                assert_eq!(closed["request_id"], request["request_id"]);
            };
            assert!(!tokio::join!(timeout, watch).0);

            let editor = ui.editor("Editor", Some("first line\nsecond line"));
            let respond = async {
                let request = event(&mut sse, "extension.ui.request").await;
                assert_eq!(request["prefill"], "first line\nsecond line");
                let body = json!({"request_id": request["request_id"], "value": "changed\ntext"});
                assert_eq!(
                    host.request("POST", "/extension/ui/respond", true, body)
                        .await
                        .0,
                    200
                );
            };
            assert_eq!(
                tokio::join!(editor, respond).0.as_deref(),
                Some("changed\ntext")
            );
        })
        .await;
}

#[tokio::test]
async fn planning_dialogs_restore_without_a_subscriber_and_accept_one_reply() {
    use kiana_ext_api::ui::{
        AskUserPromptAnswer, AskUserRequest, PlanApprovalChoice, PlanApprovalRequest,
    };

    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let host = Host::start(&scratch, &scratch.workspace()).await;
            let ui = host.session.extension_runner().get_ui_context();
            let ask: AskUserRequest = serde_json::from_value(json!({"questions": [{
                "question": "Which targets?", "header": "Tests", "multiSelect": true,
                "options": [{"label": "Unit"}, {"label": "Integration"}]
            }]})).unwrap();
            let respond = async {
                let id = pending_dialog(&host, "ask_user").await;
                assert_eq!(host.request("GET", "/extension/ui/pending", false, Value::Null).await.0, 401);
                let path = "/extension/ui/respond";
                let wrong = json!({"request_id": id, "answers": [{"selectedIndices": [2], "other": null}]});
                assert_eq!(host.request("POST", path, true, wrong).await.0, 400);
                let correct = json!({"request_id": id, "answers": [{"selectedIndices": [0,1], "other": "Smoke"}]});
                let (first, second) = tokio::join!(
                    host.request("POST", path, true, correct.clone()),
                    host.request("POST", path, true, correct)
                );
                let mut codes = [first.0, second.0];
                codes.sort_unstable();
                assert_eq!(codes, [200, 404]);
            };
            assert_eq!(
                tokio::join!(ui.ask_user(ask, None), respond).0.unwrap(),
                vec![AskUserPromptAnswer { selected_indices: vec![0, 1], other: Some("Smoke".into()) }]
            );

            let decide = async {
                let id = pending_dialog(&host, "plan_approval").await;
                let path = "/extension/ui/respond";
                let auto = json!({"request_id": id, "value": "accept_auto"});
                assert_eq!(host.request("POST", path, true, auto).await.0, 400);
                let revise = json!({"request_id": id, "value": "keep_planning", "feedback": "Check the caller"});
                assert_eq!(host.request("POST", path, true, revise).await.0, 200);
                assert_eq!(
                    host.request("GET", "/extension/ui/pending", true, Value::Null).await.1,
                    json!({"requests":[]})
                );
            };
            let request = PlanApprovalRequest { strict: true, default_choice: PlanApprovalChoice::KeepPlanning };
            let (review, ()) = tokio::join!(ui.review_plan(request, None), decide);
            let review = review.unwrap();
            assert_eq!(review.choice, PlanApprovalChoice::KeepPlanning);
            assert_eq!(review.feedback.as_deref(), Some("Check the caller"));
        })
        .await;
}

async fn pending_dialog(host: &Host, method: &str) -> String {
    tokio::time::timeout(EVENT_TIMEOUT, async {
        loop {
            let (status, body) = host
                .request("GET", "/extension/ui/pending", true, Value::Null)
                .await;
            assert_eq!(status, 200);
            if let Some(dialog) = body["requests"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["method"] == method)
            {
                assert_eq!(dialog["session_id"], host.session.session_id());
                return dialog["request_id"].as_str().unwrap().to_owned();
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("expected a live recoverable dialog")
}

#[tokio::test]
async fn local_planning_controls_guard_session_and_revision() {
    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let host = Host::start(&scratch, &scratch.workspace()).await;
            let hello = host.v3("hello", v3_hello()).await;
            let session_id = &hello["result"]["session_id"];
            let original = host
                .v3("session.planning.get", json!({"session_id":session_id}))
                .await;
            let revision = &original["result"]["revision"];
            let enter = host
                .v3(
                    "session.planning.update",
                    json!({
                        "session_id": session_id, "revision": revision, "action": "enter"
                    }),
                )
                .await;
            assert_eq!(enter["result"]["permission"], "read-only", "{enter}");
            let active = &enter["result"]["revision"];
            assert_ne!(revision, active);
            let stale = host.v3("session.planning.update", json!({
                "session_id": session_id, "revision": revision, "action": "save", "content": "Stale"
            })).await;
            assert_eq!(stale["error"]["code"], "E_CONFLICT");
            let edit = host.v3("session.planning.update", json!({
                "session_id": session_id, "revision": active, "action": "save", "content": "First

Second"
            })).await;
            assert_eq!(
                edit["result"]["document"]["text"],
                "First

Second",
                "{edit}"
            );
            let fresh = host
                .v3("session.planning.get", json!({"session_id":session_id}))
                .await;
            assert_eq!(fresh["result"], edit["result"]);
            let leave = host.v3("session.planning.update", json!({
                "session_id": session_id, "revision": edit["result"]["revision"], "action": "leave"
            })).await;
            assert_eq!(leave["result"]["mode"], "normal", "{leave}");
        })
        .await;
}

#[tokio::test]
async fn local_http_binds_session_start_once_with_ui_available() {
    LocalSet::new()
        .run_until(async {
            let _extension_runtime = kiana_extensions::ensure_extension_runtime().unwrap();
            let scratch = Scratch::new();
            let extensions = scratch.0.join("agent/extensions");
            fs::create_dir_all(&extensions).unwrap();
            fs::write(
                extensions.join("startup.js"),
                r#"export default function(kiana) {
                    kiana.on("session_start", async (event, ctx) => {
                        const previous = kiana.getSessionName() || "";
                        const confirmed = await ctx.ui.confirm("Startup", "Proceed?");
                        kiana.setSessionName(previous + event.reason + ":" + ctx.mode + ":" + ctx.hasUI + ":" + confirmed);
                    });
                }"#,
            )
            .unwrap();
            let host = Host::start(&scratch, &scratch.workspace()).await;
            assert!(
                host.session.extension_runner().has_handlers("session_start"),
                "{:?}",
                host.session.resource_loader().get_extensions().errors,
            );
            let hello = host.request("POST", "/rpc", true, json!({
                "v": 1, "schema_version": 3, "id": "hello", "method": "hello",
                "params": {"protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},"client":{"purpose":"desktop"}}
            }));
            let (_, hello) = tokio::time::timeout(EVENT_TIMEOUT, hello).await.unwrap();
            assert_eq!(hello["result"]["schema_version"], 3, "{hello}");
            assert_eq!(host.session.session_name().as_deref(), Some("startup:rpc:true:false"));
            assert_eq!(host.request("GET", "/work", true, Value::Null).await.0, 200);
            assert_eq!(host.session.session_name().as_deref(), Some("startup:rpc:true:false"));
        })
        .await;
}

#[tokio::test]
async fn work_http_uses_the_live_session_and_dispatcher() {
    LocalSet::new().run_until(async {
        let scratch = Scratch::new();
        let host = Host::start(&scratch, &scratch.workspace()).await;
        let mut events = host.sse().await;
        let space_id = host.space_id().await;
        let (status, home) = host.request("POST", "/work/home", true, json!({"space_id":space_id})).await;
        assert_eq!(status, 200, "{home}");
        assert_eq!(home["pm_home"], true);
        assert_eq!(home["prompt_mode"], "WorkMasterPm");
        assert!(home["active_work_id"].is_null());
        let (_, empty) = host.request("GET", "/work", true, Value::Null).await;
        assert_eq!(empty["works"], json!([]));
        assert_eq!(empty["pm_home"], true);
        let (_, agent) = host.request("POST", "/work/unfocus", true, json!({})).await;
        assert_eq!(agent["pm_home"], false);
        assert_eq!(agent["prompt_mode"], "AgentPrecision");
        assert_eq!(host.request("POST", "/work/home", true, json!({"work_id":1})).await.0, 400);
        let (status, result) = host.request("POST", "/work", true, json!({
            "space_id": space_id, "objective": "Ship the release", "acceptance_criteria": ["Tests pass"]
        })).await;
        assert_eq!(status, 200, "{result}");
        assert_eq!(result["active_work_id"], Value::Null);
        let work = &result["work"];
        let id = work["workId"].clone();
        let (status, listed) = host.request("GET", "/work", true, Value::Null).await;
        assert_eq!(status, 200, "{listed}");
        assert_eq!(&listed["works"][0], work);

        let (status, focused) = host.request("POST", "/work/focus", true, json!({"work_id": id})).await;
        assert_eq!(status, 200, "{focused}");
        assert_eq!(focused["active_work_id"], id);
        assert_eq!(host.session.work_engine().active_work().unwrap().0, id.as_i64().unwrap());
        let (_, legacy) = host.request("GET", "/api/v1/work-focus", true, Value::Null).await;
        assert_eq!(legacy["work_id"], id);
        let (status, unfocused) = host.request("POST", "/work/unfocus", true, json!({})).await;
        assert_eq!(status, 200, "{unfocused}");
        assert_eq!(unfocused["active_work_id"], Value::Null);
        assert_eq!(event(&mut events, "work.updated").await["space_id"], space_id);

        let (_, hello) = host.request("POST", "/rpc", true, json!({
            "v": 1, "schema_version": 3, "id": "hello", "method": "hello",
            "params": {"protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},"client":{"purpose":"desktop"}}
        })).await;
        assert_eq!(hello["result"]["schema_version"], 3, "{hello}");
        let mut command = json!({
            "work_uid": work["workUid"], "command": "work.archive", "expected_revision": 9,
            "expected_owner_epoch": work["ownerEpoch"], "idempotency_key": "archive-fixture", "payload": {"confirm":true}
        });
        let (status, conflict) = host.request("POST", "/work/command", true, command.clone()).await;
        assert_eq!(status, 409, "{conflict}");
        assert_eq!(conflict["code"], "E_CONFLICT");
        command["expected_revision"] = work["revision"].clone();
        let (status, archived) = host.request("POST", "/work/command", true, command).await;
        assert_eq!(status, 200, "{archived}");
        assert_eq!(host.session.work_engine().list().await.unwrap()[0].state.as_str(), "archived");
    }).await;
}

#[tokio::test]
async fn diagnostics_preview_requires_bearer_and_masks_the_daemon_credential() {
    LocalSet::new()
        .run_until(async {
            const PREVIEW: &str = "/api/v1/diagnostics/bundle/preview";
            let scratch = Scratch::new();
            let host = Host::start(&scratch, &scratch.workspace()).await;
            let log = kiana_config::logging::log_path(scratch.0.join("agent"));
            fs::create_dir_all(log.parent().unwrap()).unwrap();
            fs::write(&log, format!("diagnostic runtime credential {AUTH}\n")).unwrap();

            assert_eq!(
                host.request("GET", PREVIEW, false, Value::Null).await.0,
                401
            );
            let (status, preview) = host.request("GET", PREVIEW, true, Value::Null).await;
            assert_eq!(status, 200, "{preview}");
            assert_eq!(preview["format"], "zip");
            assert_eq!(
                preview["entries"],
                json!([
                    "manifest.json",
                    "doctor_checks.json",
                    "logs/recent.log",
                    "redaction_report.json"
                ])
            );
            assert!(preview["redaction"]["total"].as_u64().unwrap() >= 1);
            assert_eq!(preview["redaction"]["log"]["lines"], 1);
            assert!(!kiana_json::stringify(&preview).contains(AUTH));
            assert_eq!(
                fs::read_to_string(log).unwrap(),
                format!("diagnostic runtime credential {AUTH}\n")
            );
        })
        .await;
}

#[tokio::test]
async fn session_handoff_with_active_work_uses_the_work_evidence_partition() {
    LocalSet::new().run_until(async {
        let scratch = Scratch::new();
        let host = Host::start(&scratch, &scratch.workspace()).await;
        let space = host.space_id().await;
        let (status, created) = host.request("POST", "/work", true, json!({
            "space_id": space, "objective": "Review migration evidence", "acceptance_criteria": ["Tests pass"]
        })).await;
        assert_eq!(status, 200, "{created}");
        let work = &created["work"];
        let (status, focused) = host.request("POST", "/work/focus", true, json!({"work_id": work["workId"]})).await;
        assert_eq!(status, 200, "{focused}");
        let hello = host.v3("hello", v3_hello()).await;
        let session_id = &hello["result"]["session_id"];
        let requested = host.v3("session.handoff", json!({
            "session_id": session_id, "expected_focus_epoch": 0, "idempotency_key": "focused-handoff",
        })).await;
        let direct = host.v3("handoff.get", json!({"work_uid": work["workUid"]})).await;
        assert_eq!(direct["result"]["view"]["summary"], "Review migration evidence", "{direct}");
        assert_eq!(requested["result"]["handoff"], direct["result"]["view"], "{requested}");
    }).await;
}

#[tokio::test]
async fn context_commands_run_locally_in_an_unfocused_session() {
    use kiana_session::agent_session::AgentSessionEvent;
    use std::sync::Arc;

    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let host = Host::start(&scratch, &scratch.workspace()).await;
            let hello = host.v3("hello", v3_hello()).await;
            let session_id = &hello["result"]["session_id"];
            assert!(session_id.is_string(), "{hello}");
            let (events, mut observed) = tokio::sync::mpsc::unbounded_channel();
            let _unsubscribe = host.session.subscribe(Arc::new(move |event| {
                let marker = match event {
                    AgentSessionEvent::CompactionStart { .. } => "compaction",
                    AgentSessionEvent::AgentStart => "model",
                    _ => return,
                };
                let _ = events.send(marker);
            }));
            let explicit = host.v3("session.compact", json!({
                "session_id": session_id, "expected_focus_epoch": 0, "idempotency_key": "empty-compact",
            })).await;
            assert_eq!(explicit["error"]["data"]["reason"], "nothing_to_compact", "{explicit}");
            assert_eq!(observed.try_recv().unwrap(), "compaction");
            let handoff = host.v3("session.handoff", json!({
                "session_id": session_id, "expected_focus_epoch": 0, "idempotency_key": "empty-handoff",
            })).await;
            assert_eq!(handoff["result"]["handoff"]["state"], "session", "{handoff}");
            assert!(handoff["result"]["handoff"]["summary"].is_string(), "{handoff}");
            let mut stream = host.session_events(session_id).await;
            for (text, key) in [("  /compact\tKeep the tests", "raw-compact"), ("/handoff", "raw-handoff")] {
                let result = host.v3("session.prompt", json!({
                    "session_id": session_id, "expected_focus_epoch": 0, "idempotency_key": key,
                    "attachments": [], "text": text,
                })).await;
                assert!(result["result"]["turn_id"].is_string(), "{result}");
                let settled = event(&mut stream, "run.settled").await;
                assert_eq!(settled["payload"]["turn_id"], result["result"]["turn_id"], "{settled}");
                assert_eq!(settled["payload"]["aborted"], false, "{settled}");
                if key == "raw-compact" {
                    assert_eq!(tokio::time::timeout(EVENT_TIMEOUT, observed.recv()).await.unwrap(), Some("compaction"));
                    tokio::time::timeout(EVENT_TIMEOUT, host.session.wait_for_idle()).await.unwrap();
                }
            }
            assert!(host.session.session_manager().get_branch(None).iter().all(|entry| entry.kind() != "message"));
            assert!(observed.try_recv().is_err());
        })
        .await;
}

#[tokio::test]
async fn manual_compaction_commits_once_and_replays_its_typed_result() {
    use kiana_agent_core::AgentMessage;
    use kiana_ai::types::{
        AssistantContentBlock, AssistantMessage, Message, StopReason, TextContent, UserContent,
        UserMessage,
    };

    LocalSet::new()
        .run_until(async {
            let _extension_runtime = kiana_extensions::ensure_extension_runtime().unwrap();
            let scratch = Scratch::new();
            let agent = scratch.0.join("agent");
            fs::create_dir_all(agent.join("extensions")).unwrap();
            fs::write(
                agent.join("settings.json"),
                r#"{"compaction":{"keepRecentTokens":1}}"#,
            )
            .unwrap();
            fs::write(
                agent.join("extensions/compact.js"),
                r#"export default function(kiana) {
                    kiana.on("session_before_compact", async (event) => ({ compaction: {
                        summary: event.customInstructions,
                        firstKeptEntryId: event.preparation.firstKeptEntryId,
                        tokensBefore: event.preparation.tokensBefore,
                    } }));
                }"#,
            )
            .unwrap();
            let host = Host::start(&scratch, &scratch.workspace()).await;
            assert!(
                host.session
                    .extension_runner()
                    .has_handlers("session_before_compact")
            );
            host.session.with_session_manager_mut(|manager| {
                for timestamp in [1, 2, 3] {
                    manager
                        .append_message(AgentMessage::Standard(Message::User(UserMessage {
                            role: Default::default(),
                            content: UserContent::Text(
                                "Keep this old context available to compaction.".repeat(12),
                            ),
                            timestamp,
                        })))
                        .unwrap();
                    manager
                        .append_message(AgentMessage::Standard(Message::Assistant(
                            AssistantMessage {
                                content: vec![AssistantContentBlock::Text(TextContent {
                                    text: "The response has been recorded.".into(),
                                    ..Default::default()
                                })],
                                stop_reason: StopReason::Stop,
                                ..Default::default()
                            },
                        )))
                        .unwrap();
                }
            });
            let hello = host.v3("hello", v3_hello()).await;
            let request = json!({
                "session_id": hello["result"]["session_id"],
                "expected_focus_epoch": 0,
                "idempotency_key": "compaction-replay",
                "custom_instructions": "Preserve the existing test conclusions.",
            });
            let applied = host.v3("session.compact", request.clone()).await;
            assert_eq!(
                applied["result"]["summary"], request["custom_instructions"],
                "{applied}"
            );
            assert!(applied["result"]["tokens_before"].as_u64().unwrap() > 0);
            assert!(applied["result"]["estimated_tokens_after"].is_u64());
            let repeated = host.v3("session.compact", request).await;
            assert_eq!(repeated["result"], applied["result"]);
            let entries = host.session.session_manager().get_branch(None);
            assert_eq!(
                entries
                    .iter()
                    .filter(|entry| entry.kind() == "compaction")
                    .count(),
                1
            );
        })
        .await;
}

#[tokio::test]
async fn config_rpc_updates_the_whitelisted_scope_with_a_version_guard() {
    use kiana_server::v3_control::{Connection, LiveAdapter, V3Dispatcher};

    LocalSet::new().run_until(async {
        let scratch = Scratch::new();
        let host = Host::start(&scratch, &scratch.workspace()).await;
        let cancel = CancellationToken::new();
        let connection = Connection::stdio(cancel.clone());
        let dispatcher = V3Dispatcher::new(LiveAdapter::new(host.session.clone()));
        let rpc = |method: &str, params| dispatcher.dispatch(&connection, json!({
            "v": 1, "id": Uuid::new_v4().to_string(), "method": method, "params": params,
        }), &cancel);
        let hello = rpc("hello", v3_hello()).await;
        assert_eq!(hello["result"]["schema_version"], 3, "{hello}");
        let events = dispatcher.fanout().subscribe(connection.client_id(), 16, dispatcher.fanout().watermark(), 0).unwrap();
        let before = rpc("config.get", json!({"scope": "global"})).await;
        let version = &before["result"]["version"];
        assert!(version.is_u64(), "{before}");
        let request = json!({"scope": "global", "key": "auto_retry", "value": false, "expected_version": version});
        let applied = rpc("config.set", request.clone()).await;
        let new_version = &applied["result"]["version"];
        assert!(new_version.is_u64(), "{applied}");
        assert_ne!(new_version, version);
        let fact = events.try_recv().expect("config change fact");
        assert_eq!(fact.event_type, "config.changed");
        assert_eq!(fact.payload, json!({"scope": "global", "key": "auto_retry", "version": new_version}));
        assert_eq!(rpc("config.set", request).await["error"]["code"], "E_CONFLICT");

        let read = rpc("config.get", json!({"scope": "global", "key": "auto_retry"})).await;
        assert_eq!(read["result"]["values"], json!({"auto_retry": false}));
        assert_eq!(read["result"]["version"], *new_version);
        assert_eq!(rpc("config.set", json!({
            "scope": "global", "key": "api_key", "value": "blocked", "expected_version": new_version,
        })).await["error"]["code"], "E_INVALID_PARAMS");
        assert!(events.try_recv().is_none());
    }).await;
}

#[tokio::test]
async fn live_read_partitions_project_committed_v3_outcomes_and_decisions() {
    use kiana_session::subagent::work::RunId;
    use kiana_session::work_d0::control::WorkControlChange;
    use kiana_session::work_d0::ledger::{
        DurableWorkLedgerV3, LedgerChange, LedgerRequest, RunTerminalOutcome, RunTerminalProjection,
    };
    use kiana_session::work_d0::{ConversationId, WorkRevision, WorkUid};
    use kiana_session_core::work_protocol::commands::WorkCommand;

    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let host = Host::start(&scratch, &scratch.workspace()).await;
            let store = host.session.durable_work_store().unwrap();
            let slot = host.session.session_id();
            let ledger = DurableWorkLedgerV3::new(store.root(), &slot);
            let uid = WorkUid("work-ledger-projections".into());
            let owner = ConversationId(slot);
            let request = |revision| LedgerRequest {
                work_uid: uid.clone(),
                caller: owner.clone(),
                expected: WorkRevision(revision),
            };
            ledger
                .commit_async(
                    WorkRevision(0),
                    LedgerChange::CreateWork {
                        request: request(0),
                        owner: owner.clone(),
                        detached: false,
                    },
                )
                .await
                .unwrap();
            for (index, (command, payload)) in [
                (
                    WorkCommand::PlanChangeGoal,
                    json!({"confirm": true, "objective": "Ship the release"}),
                ),
                (WorkCommand::PlanApprove, json!({})),
            ]
            .into_iter()
            .enumerate()
            {
                let revision = index as u64 + 1;
                ledger
                    .commit_async(
                        WorkRevision(revision),
                        LedgerChange::ApplyControl {
                            request: request(revision),
                            change: Box::new(WorkControlChange {
                                command,
                                payload,
                                actor: "fixture".into(),
                                at_ms: revision,
                                command_id: format!("decision-{revision}"),
                                submission: None,
                            }),
                        },
                    )
                    .await
                    .unwrap();
            }
            let run_id = RunId("run-committed".into());
            ledger
                .commit_async(
                    WorkRevision(3),
                    LedgerChange::BeginTopLevelRun {
                        request: request(3),
                        run_id: run_id.clone(),
                    },
                )
                .await
                .unwrap();
            ledger
                .commit_async(
                    WorkRevision(4),
                    LedgerChange::FinishTopLevelRun {
                        request: request(4),
                        terminal: RunTerminalProjection {
                            run_id,
                            outcome: RunTerminalOutcome::Success,
                        },
                    },
                )
                .await
                .unwrap();

            let hello = host.v3("hello", v3_hello()).await;
            assert_eq!(hello["result"]["schema_version"], 3, "{hello}");
            let decisions = host.v3("decisions.list", json!({"work_uid": uid.0})).await;
            let items = decisions["result"]["items"]
                .as_array()
                .unwrap_or_else(|| panic!("{decisions}"));
            assert_eq!(items.len(), 2);
            assert_eq!(items[1]["decision_id"], "decision-2");
            let receipts = host
                .v3(
                    "receipts.list",
                    json!({"work_uid": uid.0, "status": "Completed"}),
                )
                .await;
            let receipt = &receipts["result"]["items"][0];
            assert_eq!(receipt["status"], "Completed", "{receipts}");
            let read = host
                .v3(
                    "receipts.get",
                    json!({"work_uid": uid.0, "receipt_id": receipt["receipt_id"]}),
                )
                .await;
            assert_eq!(&read["result"]["view"], receipt, "{read}");
            let handoff = host.v3("handoff.get", json!({"work_uid": uid.0})).await;
            assert_eq!(
                handoff["result"]["view"]["summary"], "Ship the release",
                "{handoff}"
            );
            assert_eq!(handoff["result"]["view"]["state"], "Submitted");
            let requested = host.v3("session.handoff", json!({
                "work_uid": uid.0, "expected_focus_epoch": 0, "idempotency_key": "handoff-v3",
            })).await;
            assert_eq!(
                requested["result"]["handoff"], handoff["result"]["view"],
                "{requested}"
            );
            let foreground = host.v3("foreground.snapshot", json!({})).await;
            assert_eq!(
                foreground["result"]["work_views"][0]["last_receipt_status"], "Completed",
                "{foreground}"
            );
            let proof =
                prove_work(&host, &uid.0, json!(["made-up-evidence"]), "forged-proof").await;
            assert_eq!(proof["error"]["code"], "E_CONFLICT", "{proof}");
            let proof = prove_work(&host, &uid.0, Value::Null, "missing-proof").await;
            assert_eq!(proof["result"]["verdict"], "unverified", "{proof}");
            let snapshot = ledger.snapshot().await.unwrap().unwrap();
            assert_eq!(snapshot.works[&uid].lifecycle.as_str(), "submitted");
            assert!(
                snapshot.works[&uid]
                    .control
                    .acceptance
                    .evidence_refs
                    .is_empty()
            );
        })
        .await;
}

async fn prove_work(host: &Host, uid: &str, refs: Value, key: &str) -> Value {
    let acceptance = host.v3("acceptance.get", json!({"work_uid": uid})).await;
    let binding = &acceptance["result"]["view"]["acceptance_key"];
    assert!(binding.is_object(), "{acceptance}");
    host.v3(
        "work.command",
        json!({
            "work_uid": uid,
            "command": "acceptance.prove",
            "acceptance_key": binding,
            "idempotency_key": key,
            "payload": {"evidence_refs": refs},
        }),
    )
    .await
}

#[tokio::test]
async fn live_v3_acceptance_checks_adopted_signatures_and_rejects_unsigned_references() {
    use kiana_session::receipt::{ReceiptContext, ReceiptSigner, WorkReceiptScope};
    use kiana_session::subagent::result::sha256_json;
    use kiana_session::subagent::work::{
        RunId, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval, WorkEvidence, WorkMode,
        WorkRecovery, WorkRequest, WorkResult, WorkStore, WorkTerminal,
    };
    use kiana_session::subagent::work_store::WorkRecord;
    use kiana_session::work_d0::WorkUid;
    use kiana_session::work_d0::ledger::DurableWorkLedgerV3;
    use kiana_session::work_d0::migration::adopt_v2_to_v3;
    use kiana_session::work_ops::work_evidence_id;

    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let cwd = scratch.workspace();
            for args in [
                vec!["init", "-q"],
                vec![
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                    "commit",
                    "--allow-empty",
                    "-qm",
                    "fixture",
                ],
            ] {
                assert!(
                    std::process::Command::new("git")
                        .current_dir(&cwd)
                        .args(args)
                        .status()
                        .unwrap()
                        .success()
                );
            }
            fs::write(cwd.join("report.md"), "report").unwrap();
            let host = Host::start(&scratch, &cwd).await;
            let store = host.session.durable_work_store().unwrap();
            let slot = host.session.session_id();
            let work_id = store.allocate_work_id(&slot).await.unwrap();
            let run_id = RunId::new("signed-adopted-run");
            let request = WorkRequest {
                protocol: WORK_PROTOCOL_VERSION,
                work_id,
                run_id: run_id.clone(),
                plan_id: None,
                profile: "general-purpose".into(),
                prompt: "Write a report".into(),
                mode: WorkMode::Task,
                approval: WorkApproval::Headless,
                recovery: WorkRecovery::Fail,
                acceptance_policy: WorkAcceptancePolicy::ReportOnly,
                acceptance_criteria: vec!["file:report.md".into()],
                workdir: Some(cwd.display().to_string()),
                isolation: None,
                depth: 1,
                max_turns: None,
                token_budget: None,
                timeout_seconds: None,
                max_calls: None,
                read_only: false,
                resumable: false,
                profile_hash: None,
            };
            store
                .begin(WorkRecord::new(request.clone(), &slot, None, None, 100))
                .await
                .unwrap();
            let uid = store.work_uid(&slot, work_id).await.unwrap();
            let mut result = WorkResult::failure(&request, "fixture", 100, 200);
            result.terminal = WorkTerminal::Success { output: None };
            let signer =
                ReceiptSigner::load_or_create(&host.session.settings_manager().agent_dir())
                    .unwrap();
            let mut context = ReceiptContext::for_session(&slot, "worker-session", &cwd);
            context.bind_work(&uid, work_id.0, &run_id.0);
            for seq in 1..=2 {
                let args = json!({"path": "report.md"});
                let output = json!("report");
                let mut item = WorkEvidence {
                    seq,
                    tool: "read".into(),
                    tool_call_id: Some(format!("call-{seq}")),
                    args_sha256: sha256_json(&args),
                    output_sha256: sha256_json(&output),
                    arguments: Some(args),
                    output: Some(output),
                    args_artifact: None,
                    output_artifact: None,
                    status: "succeeded".into(),
                    failure_stage: None,
                    host_builtin: Some(true),
                    signed_receipt: None,
                };
                if seq == 1 {
                    item.signed_receipt = Some(signer.sign(&item.binding(&context)));
                }
                result.evidence.push(item);
            }
            result.receipt_scopes.push(WorkReceiptScope {
                first_seq: 1,
                last_seq: 2,
                context,
            });
            store.finish(&slot, &result).await.unwrap();
            let ledger = DurableWorkLedgerV3::new(store.root(), &slot);
            adopt_v2_to_v3(&ledger, &scratch.0.join("backup"), "live-adoption", |_| {
                false
            })
            .await
            .unwrap();
            assert_eq!(
                host.v3("hello", v3_hello()).await["result"]["schema_version"],
                3
            );
            let unsigned = work_evidence_id(&run_id.0, 2);
            let proof = prove_work(&host, &uid, json!([unsigned]), "unsigned-proof").await;
            assert_eq!(proof["error"]["code"], "E_CONFLICT", "{proof}");
            let signed = work_evidence_id(&run_id.0, 1);
            let proof = prove_work(&host, &uid, json!([signed]), "verified-proof").await;
            assert_eq!(proof["result"]["verdict"], "accepted", "{proof}");
            let snapshot = ledger.snapshot().await.unwrap().unwrap();
            let committed = &snapshot.works[&WorkUid(uid)];
            assert_eq!(committed.lifecycle.as_str(), "accepted");
            assert_eq!(
                committed.control.acceptance.evidence_refs.as_slice(),
                &[signed]
            );
        })
        .await;
}

fn record_approval(
    session: &AgentSession,
    id: &str,
    work: Option<(String, i64)>,
    expires_at_ms: u64,
    standing_grant: bool,
) {
    use kiana_session::approval_broker::{
        APPROVAL_DECISION_CUSTOM_TYPE, APPROVAL_REQUEST_CUSTOM_TYPE, ApprovalDecisionKind,
        ApprovalDecisionRecord, ApprovalRecord, decision_data, request_data,
    };

    let (work_uid, work_id) = work.map_or((None, 0), |(uid, id)| (Some(uid), id));
    let approval = ApprovalRecord {
        approval_id: id.into(),
        work_uid,
        work_id,
        run_id: "run-a".into(),
        tool_call_id: "read-a".into(),
        tool: "read".into(),
        prompt: "Read a.txt".into(),
        reason: "workspace policy".into(),
        args_digest: "digest".into(),
        resource_scope: json!({"paths": ["a.txt"]}),
        policy_version: 1,
        profile_hash: None,
        permission_mode: "default".into(),
        created_at_ms: 1,
        expires_at_ms,
    };
    session.with_session_manager_mut(|manager| {
        manager
            .append_custom_entry(APPROVAL_REQUEST_CUSTOM_TYPE, Some(request_data(&approval)))
            .unwrap();
        if standing_grant {
            let decision = ApprovalDecisionRecord {
                approval_id: approval.approval_id,
                decision: ApprovalDecisionKind::ApprovedAlways,
                decided_by: "user".into(),
                decided_at_ms: 1,
                reason: None,
            };
            manager
                .append_custom_entry(
                    APPROVAL_DECISION_CUSTOM_TYPE,
                    Some(decision_data(&decision)),
                )
                .unwrap();
        }
    });
}

#[tokio::test]
async fn local_revoke_grants_emit_work_and_session_facts_and_replay_the_effective_time() {
    use kiana_session::approval_broker::APPROVAL_GRANT_REVOKED_CUSTOM_TYPE;

    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let host = Host::start(&scratch, &scratch.workspace()).await;
            let work = host
                .session
                .create_work("Standing grant", Vec::new())
                .await
                .unwrap();
            let hello = host.v3("hello", v3_hello()).await;
            assert_eq!(hello["result"]["schema_version"], 3, "{hello}");
            let mut events = host.session_events(&hello["result"]["session_id"]).await;
            let work_uid = work.work_uid.clone();
            for (grant, work, expected_uid) in [
                (
                    "work-grant",
                    Some((work.work_uid, work.work_id.0)),
                    work_uid.as_str(),
                ),
                ("session-grant", None, ""),
            ] {
                record_approval(&host.session, grant, work, 2, true);
                let params = json!({"grant_id": grant});
                let first = host.v3("approval.revoke_grant", params.clone()).await;
                let effective = &first["result"]["effective_at_ms"];
                assert!(effective.is_u64(), "{first}");
                let fact = event(&mut events, "approval.grant_revoked").await;
                assert_eq!(fact["work_uid"], expected_uid);
                assert_eq!(
                    fact["payload"],
                    json!({"grant_id": grant, "effective_at_ms": effective})
                );
                let second = host.v3("approval.revoke_grant", params).await;
                assert_eq!(second["result"], first["result"]);
            }
            let persisted = host
                .session
                .session_manager()
                .get_entries()
                .iter()
                .filter(|entry| {
                    matches!(entry, kiana_session_core::session_manager::SessionEntry::Custom(entry)
                    if entry.custom_type == APPROVAL_GRANT_REVOKED_CUSTOM_TYPE)
                })
                .count();
            assert_eq!(persisted, 2);
        })
        .await;
}

#[tokio::test]
async fn local_daemon_emits_session_decision_and_idle_expiry_facts() {
    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let host = Host::start(&scratch, &scratch.workspace()).await;
            let hello = host.v3("hello", v3_hello()).await;
            assert_eq!(hello["result"]["schema_version"], 3, "{hello}");
            let mut events = host.session_events(&hello["result"]["session_id"]).await;
            let deadline = kiana_session::approval_broker::now_ms() + 60_000;
            record_approval(&host.session, "session-pending", None, deadline, false);
            let decision = host
                .v3(
                    "approval.decide",
                    json!({
                        "approval_id": "session-pending", "decision_seq": 0, "decision": "deny",
                    }),
                )
                .await;
            assert_eq!(decision["result"]["status"], "Denied", "{decision}");
            let decided = event(&mut events, "approval.decided").await;
            assert_eq!(decided["work_uid"], "");
            assert_eq!(decided["payload"]["approval_id"], "session-pending");
            assert_eq!(decided["payload"]["decision"], "deny");

            record_approval(&host.session, "session-expired", None, 2, false);
            // The gateway may emit this while the HTTP client is idle.
            let expired = event(&mut events, "approval.expired").await;
            assert_eq!(expired["work_uid"], "");
            assert_eq!(
                expired["payload"],
                json!({
                    "approval_id": "session-expired", "status": "Expired", "decision_seq": 1,
                })
            );
        })
        .await;
}

fn v3_hello() -> Value {
    json!({"protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},"client":{"purpose":"desktop"}})
}

#[tokio::test]
async fn rejected_or_unacknowledged_model_switch_never_writes_defaults_or_reports_applied() {
    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let feed = EventFeed::new();
            let host = Host::start_with_feed(&scratch, &scratch.workspace(), feed.clone()).await;
            host.session.settings_manager().set_project_trusted(true);
            host.session.model_runtime().set_runtime_api_key("openai", "fixture-only", Default::default()).await.unwrap();
            let settings = scratch.0.join("agent/settings.json");
            let before = fs::read(&settings).ok();
            let subscription = feed.subscribe(None).subscription;
            let active = json!({"provider":"openai", "model_id":"gpt-4o", "thinking_level":"off"});
            let reject = async {
                while let Some(event) = subscription.recv().await {
                    if event.event_type() == "model.active_apply" {
                        let envelope = event.payload().unwrap();
                        feed.publish(kiana_server::event_feed::EventChannel::Volatile, "model.active_applied", &json!({
                            "request_id": envelope["data"]["request_id"], "ok": false, "error": "space unavailable",
                        })).unwrap();
                        return;
                    }
                }
            };
            let ((status, result), rejected) = tokio::join!(
                host.request("PUT", "/api/v1/models/active", true, active.clone()),
                tokio::time::timeout(EVENT_TIMEOUT, reject)
            );
            rejected.unwrap();
            assert_eq!(status, 400, "{result}");
            assert_eq!(result["code"], "E_MODEL_APPLY", "{result}");
            assert_eq!(fs::read(&settings).ok(), before);

            // Keep the subscriber alive but silent. A missing ACK must not count as success.
            let (status, result) = host.request("PUT", "/api/v1/models/active", true, active).await;
            drop(subscription);
            assert_eq!(status, 504, "{result}");
            assert_eq!(result["code"], "E_MODEL_SYNC_TIMEOUT", "{result}");
            assert_eq!(fs::read(&settings).ok(), before);
            let (status, page) = host.request("GET", "/events/latest", true, Value::Null).await;
            assert_eq!(status, 200, "{page}");
            assert!(page["events"].as_array().unwrap().iter().all(|event| event["type"] != "model.effort_applied"));
        })
        .await;
}

#[tokio::test]
async fn local_ide_schema_accepts_live_http_responses_and_flat_events() {
    use kiana_ai::utils::validation::{check_json_schema, collect_json_schema_errors};

    let schema: Value =
        kiana_json::parse_native(include_str!("../../../protocol/ide-local-v1.schema.json"))
            .unwrap();
    let schema_for = |name: &str| {
        let mut schema = schema.clone();
        schema["$ref"] = json!(format!("#/$defs/{name}"));
        assert!(schema["$defs"].get(name).is_some(), "unknown schema {name}");
        schema
    };
    let validate = |name, body: &Value| {
        let schema = schema_for(name);
        assert!(
            check_json_schema(&schema, body),
            "{name} rejected {body}: {:?}",
            collect_json_schema_errors(&schema, body)
        );
    };

    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let feed = EventFeed::new();
            let host = Host::start_with_feed(&scratch, &scratch.workspace(), feed.clone()).await;
            host.session.settings_manager().set_project_trusted(true);

            let preflight = json!({"provider": "openai", "model": "gpt-4o", "requested_thinking": "off"});
            validate("PreflightRequest", &preflight);
            let (status, result) = host.request("POST", "/api/v1/models/preflight", true, preflight).await;
            assert_eq!(status, 200, "{result}");
            validate("PreflightResult", &result);

            host.session.model_runtime().set_runtime_api_key("openai", "fixture-only", Default::default()).await.unwrap();
            let active = json!({"provider": "openai", "model_id": "gpt-4o", "thinking_level": "off"});
            let (status, result) = host.request("PUT", "/api/v1/models/active", true, active.clone()).await;
            assert_eq!(status, 200, "{result}");
            assert_eq!(result["live_applied"], false);
            let subscription = feed.subscribe(None).subscription;
            let acknowledge = async {
                while let Some(event) = subscription.recv().await {
                    if event.event_type() == "model.active_apply" {
                        let envelope = event.payload().unwrap();
                        feed.publish(kiana_server::event_feed::EventChannel::Volatile, "model.active_applied", &json!({
                            "request_id": envelope["data"]["request_id"], "ok": true, "effective_thinking": "off",
                        })).unwrap();
                        break;
                    }
                }
            };
            let ((status, result), _) = tokio::join!(
                host.request("PUT", "/api/v1/models/active", true, active),
                tokio::time::timeout(EVENT_TIMEOUT, acknowledge)
            );
            assert_eq!(status, 200, "{result}");
            assert_eq!(result["live_applied"], true);
            let (status, page) = host.request("GET", "/events/latest", true, Value::Null).await;
            assert_eq!(status, 200, "{page}");
            let applied = page["events"].as_array().unwrap().iter()
                .find(|event| event["type"] == "model.effort_applied").expect("live effort event");
            validate("LocalIdeAgentEvent", applied);

            let mut events = host.websocket_path("/events?since=0").await;

            let (status, tree) = host.request("GET", "/api/v1/fleet/tree", true, Value::Null).await;
            assert_eq!(status, 200, "{tree}");
            validate("FleetTreeResponse", &tree);
            let updated = ws_event(&mut events, "fleet.tree_updated").await;
            validate("LocalIdeAgentEvent", &updated);
            let mut no_channel = updated;
            no_channel.as_object_mut().unwrap().remove("channel");
            assert!(!check_json_schema(&schema_for("LocalIdeAgentEvent"), &no_channel));

            let task = json!({"id": "review", "description": "Review the result"});
            validate("TaskMutationRequest", &task);
            let (status, tasks) = host.request("POST", "/api/v1/tasks", true, task).await;
            assert_eq!(status, 200, "{tasks}");
            validate("TaskListResponse", &tasks);

            let charter = json!({
                "charter_id": "ide-contract", "issued_by": "master-pm", "base_template": "builder",
                "domain_expertise": "Rust", "mission": "Review the result", "project_standards": [],
                "watch_outs": [], "frozen_interfaces": [],
                "deliverable_and_checks": {"artifacts": [], "required_checks": []},
            });
            validate("RoleCharter", &charter);
            let (status, result) = host.request("PUT", "/api/v1/charters/ide-contract", true, charter).await;
            assert_eq!(status, 200, "{result}");
            validate("CharterDocument", &result);
            let issued = ws_event(&mut events, "charter.issued").await;
            validate("LocalIdeAgentEvent", &issued);

            let workflow = json!({"definition": {
                "schema_version": 1, "id": "review", "entry": "approve",
                "nodes": [{"id": "approve", "type": "human_gate", "end": "passed", "note": "Preserve annotations"}],
            }});
            validate("WorkflowDocumentRequest", &workflow);
            let (status, document) = host.request("PUT", "/api/v1/workflows/review", true, workflow).await;
            assert_eq!(status, 200, "{document}");
            validate("WorkflowDocumentResponse", &document);
            let (status, run) = host.request("POST", "/api/v1/workflows/review/run", true, json!({})).await;
            assert_eq!(status, 200, "{run}");
            validate("WorkflowRunResponse", &run);
            let node = ws_event(&mut events, "workflow.node_updated").await;
            validate("LocalIdeAgentEvent", &node);

            let mut sse = host.sse().await;
            let space = host.space_id().await;
            let path = format!("/api/v1/spaces/{}/file-ops", space.as_str().unwrap());
            let (status, result) = host.request("POST", &path, true, json!({"op": "mkdir", "path": "notes"})).await;
            assert_eq!(status, 200, "{result}");
            let changed = ws_event(&mut events, "workspace.fs_changed").await;
            validate("LocalIdeAgentEvent", &changed);
            let sse_changed = event(&mut sse, "workspace.fs_changed").await;
            validate("LocalIdeAgentEvent", &sse_changed);
            assert_eq!(sse_changed, changed);
        })
        .await;
}

#[tokio::test]
async fn local_events_latest_keeps_the_cursor_when_only_volatile_events_exist() {
    let scratch = Scratch::new();
    let feed = EventFeed::new();
    let heartbeat = feed.publish_heartbeat(1).unwrap();
    let local = LocalSet::new();
    let host = local
        .run_until(Host::start_with_feed(
            &scratch,
            &scratch.workspace(),
            feed.clone(),
        ))
        .await;
    // The HTTP listener can serve replay without driving the local Fleet publisher.
    let (status, body) = host
        .request("GET", "/events/latest", true, Value::Null)
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        body,
        json!({"events": [], "since": heartbeat.seq(), "has_more": false})
    );
}

fn local_fixture_models_json(base_url: &str) -> String {
    let value = json!({
        "schemaVersion": 2,
        "providers": {
            "local-fixture": {
                "baseUrl": base_url,
                "api": "openai-completions",
                "models": [
                    {"id": "local-text", "mode": "define", "input": ["text"], "contextWindow": 32768, "maxTokens": 1024},
                    {"id": "local-vision", "mode": "define", "input": ["text", "image"], "contextWindow": 32768, "maxTokens": 1024}
                ]
            }
        }
    });
    kiana_json::stringify(&value)
}

async fn start_local_fixture_host(
    scratch: &Scratch,
    base_url: &str,
    extra_models: Vec<kiana_config::models::composer::ProviderModelConfig>,
) -> Host {
    use kiana_config::models::composer::{
        ProviderChatModelConfig, ProviderModelConfig, ProviderModelConfigBase,
    };
    let mut models = vec![
        ProviderModelConfig::Chat(ProviderChatModelConfig {
            base: ProviderModelConfigBase {
                id: "local-text".into(),
                name: "Local Text".into(),
                api: Some("openai-completions".into()),
                base_url: Some(base_url.to_string()),
                input: vec![ModelInputModality::Text],
                ..Default::default()
            },
            context_window: 32768.0,
            max_tokens: 1024.0,
            ..Default::default()
        }),
        ProviderModelConfig::Chat(ProviderChatModelConfig {
            base: ProviderModelConfigBase {
                id: "local-vision".into(),
                name: "Local Vision".into(),
                api: Some("openai-completions".into()),
                base_url: Some(base_url.to_string()),
                input: vec![ModelInputModality::Text, ModelInputModality::Image],
                ..Default::default()
            },
            context_window: 32768.0,
            max_tokens: 1024.0,
            ..Default::default()
        }),
    ];
    models.extend(extra_models);
    let initial_model = Model {
        id: "local-text".into(),
        name: "Local Text".into(),
        provider: "local-fixture".into(),
        api: "openai-completions".into(),
        base_url: base_url.into(),
        input: vec![ModelInputModality::Text],
        context_window: Some(32768),
        max_tokens: Some(1024),
        ..Default::default()
    };
    let host = Host::start_with_models(
        scratch,
        &scratch.workspace(),
        EventFeed::new(),
        Some(local_fixture_models_json(base_url)),
        Some(initial_model),
        Some(models),
    )
    .await;
    let hello = host.v3("hello", v3_hello()).await;
    assert!(hello["result"]["session_id"].is_string(), "{hello}");
    host
}

async fn raw_rpc(host: &Host, method: &str, params: Value) -> (u16, Value) {
    host.request(
        "POST",
        "/rpc",
        true,
        json!({
            "v": 1, "schema_version": 3, "id": Uuid::new_v4().to_string(),
            "method": method, "params": params,
        }),
    )
    .await
}

#[tokio::test]
async fn local_session_model_get_and_set_switch_only_this_session() {
    use kiana_config::models::composer::{ProviderImageModelConfig, ProviderModelConfig};
    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let image_model = ProviderModelConfig::Image(ProviderImageModelConfig {
                base: kiana_config::models::composer::ProviderModelConfigBase {
                    id: "local-img-gen".into(),
                    name: "Local Image Generator".into(),
                    api: Some("openai-completions".into()),
                    base_url: Some("http://127.0.0.1:9/v1".into()),
                    input: vec![ModelInputModality::Text],
                    ..Default::default()
                },
                output: vec![ModelInputModality::Image],
            });
            let host =
                start_local_fixture_host(&scratch, "http://127.0.0.1:9/v1", vec![image_model])
                    .await;
            let sid = host.session.session_id();
            let settings_path = scratch.0.join("agent/settings.json");
            let settings_before = fs::read(&settings_path).ok();
            let model_changes_before = host
                .session
                .foreground_entries()
                .into_iter()
                .filter(|entry| entry.kind() == "model_change")
                .count();

            let got = host
                .v3("session.model.get", json!({"session_id": sid}))
                .await;
            assert_eq!(got["result"]["model"]["id"], "local-text", "{got}");
            assert_eq!(got["result"]["model"]["provider"], "local-fixture");
            let vision = got["result"]["visionModels"].as_array().unwrap();
            assert!(
                vision
                    .iter()
                    .any(|m| m["id"] == "local-vision" && m["provider"] == "local-fixture"),
                "{got}"
            );
            assert!(vision.iter().all(|m| m["id"] != "local-text"), "{got}");
            assert!(vision.iter().all(|m| m["id"] != "local-img-gen"), "{got}");

            let wrong_session = host
                .v3("session.model.get", json!({"session_id": "other-session"}))
                .await;
            assert_eq!(
                wrong_session["error"]["code"], "E_NOT_FOUND",
                "{wrong_session}"
            );

            let (status, extra) = raw_rpc(
                &host,
                "session.model.get",
                json!({"session_id": sid, "unexpected": 1}),
            )
            .await;
            assert_eq!(status, 400, "{extra}");
            assert_eq!(extra["error"]["code"], "E_INVALID_PARAMS", "{extra}");

            for target in ["local-img-gen", "missing-model"] {
                let denied = host
                    .v3(
                        "session.model.set",
                        json!({"session_id": sid, "provider": "local-fixture", "id": target}),
                    )
                    .await;
                assert_eq!(denied["error"]["code"], "E_INVALID_PARAMS", "{denied}");
                assert!(
                    denied["error"]["data"]["reason"]
                        .as_str()
                        .is_some_and(|r| r.contains("对话模型")),
                    "{denied}"
                );
            }

            let changed = host
                .v3(
                    "session.model.set",
                    json!({"session_id": sid, "provider": "local-fixture", "id": "local-vision"}),
                )
                .await;
            assert_eq!(
                changed["result"]["model"]["id"], "local-vision",
                "{changed}"
            );
            assert_eq!(
                changed["result"]["previous"]["id"], "local-text",
                "{changed}"
            );
            assert!(
                host.session
                    .model()
                    .unwrap()
                    .input
                    .contains(&ModelInputModality::Image)
            );

            let back = host
                .v3(
                    "session.model.set",
                    json!({"session_id": sid, "provider": "local-fixture", "id": "local-text"}),
                )
                .await;
            assert_eq!(back["result"]["model"]["id"], "local-text", "{back}");
            assert_eq!(back["result"]["previous"]["id"], "local-vision", "{back}");
            assert_eq!(fs::read(&settings_path).ok(), settings_before);
            let changes = host
                .session
                .foreground_entries()
                .into_iter()
                .filter(|entry| entry.kind() == "model_change")
                .count();
            assert_eq!(changes, model_changes_before + 2);
        })
        .await;
}

#[tokio::test]
async fn local_session_model_set_is_busy_while_a_turn_is_running() {
    use kiana_ai::{
        event_stream::AssistantMessageEventStream,
        providers::faux::faux_assistant_message,
        types::{AssistantMessageEvent, DoneReason},
    };
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    let engine = Rc::new(kiana_extensions::engine::JsEngine::new().unwrap());
    {
        let _deadline = engine.deadline_guard(Duration::from_secs(2));
        kiana_extensions::engine::install(&engine).unwrap();
        kiana_extensions::runner::context::install(&engine).unwrap();
        kiana_extensions::runner::dispatch::install(Rc::clone(&engine)).unwrap();
    }
    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let host =
                start_local_fixture_host(&scratch, "http://127.0.0.1:9/v1", Vec::new()).await;
            let sid = host.session.session_id();
            let (entered_tx, mut entered_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
            let gate = Arc::new(tokio::sync::Notify::new());
            let (entered_slot, release_slot) =
                (Arc::new(Mutex::new(Some(entered_tx))), Arc::clone(&gate));
            host.session
                .agent()
                .set_stream_function(Arc::new(move |_, _context, _options| {
                    if let Some(tx) = entered_slot.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    let gate = Arc::clone(&release_slot);
                    Box::pin(async move {
                        gate.notified().await;
                        let message = faux_assistant_message("DONE", Default::default());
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
                }));
            let mut events = host.session_events(&json!(sid)).await;
            let prompt = host
                .v3(
                    "session.prompt",
                    json!({
                        "session_id": sid, "expected_focus_epoch": 0,
                        "idempotency_key": "busy-model-switch", "attachments": [], "text": "hi",
                    }),
                )
                .await;
            assert!(prompt["result"]["turn_id"].is_string(), "{prompt}");
            tokio::time::timeout(EVENT_TIMEOUT, entered_rx.recv())
                .await
                .expect("stream function was not called")
                .expect("entered sender dropped");

            let (status, body) = raw_rpc(
                &host,
                "session.model.set",
                json!({"session_id": sid, "provider": "local-fixture", "id": "local-vision"}),
            )
            .await;
            assert_eq!(status, 503, "{body}");
            assert_eq!(body["error"]["code"], "E_SESSION_BUSY", "{body}");
            assert_eq!(host.session.model().unwrap().id, "local-text");

            gate.notify_waiters();
            let settled = tokio::time::timeout(EVENT_TIMEOUT, event(&mut events, "run.settled"))
                .await
                .unwrap();
            assert_eq!(settled["payload"]["aborted"], false, "{settled}");
        })
        .await;
}

#[tokio::test]
async fn local_session_image_preview_returns_thumbnails_and_reasons() {
    use kiana_agent_core::AgentMessage;
    use kiana_ai::types::{
        ImageContent, Message, TextContent, ToolResultMessage, ToolResultRole, UserContent,
        UserContentBlock, UserMessage,
    };
    LocalSet::new()
        .run_until(async {
            let scratch = Scratch::new();
            let host =
                start_local_fixture_host(&scratch, "http://127.0.0.1:9/v1", Vec::new()).await;
            let sid = host.session.session_id();
            let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4//8/AAX+Av4N70a4AAAAAElFTkSuQmCC";
            let svg_b64 = "PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciLz4=";
            let junk_b64 = "AAECAwQFBgc=";
            let entry_id = host
                .session
                .with_session_manager_mut(|manager| {
                    manager
                        .append_message(AgentMessage::Standard(Message::ToolResult(
                            ToolResultMessage {
                                role: ToolResultRole::ToolResult,
                                tool_call_id: "call_img".into(),
                                tool_name: "read".into(),
                                content: vec![
                                    UserContentBlock::Text(TextContent {
                                        text: "screenshot".into(),
                                        ..Default::default()
                                    }),
                                    UserContentBlock::Image(ImageContent {
                                        data: png.into(),
                                        mime_type: "image/png".into(),
                                        ..Default::default()
                                    }),
                                    UserContentBlock::Image(ImageContent {
                                        data: svg_b64.into(),
                                        mime_type: "image/svg+xml".into(),
                                        ..Default::default()
                                    }),
                                    UserContentBlock::Image(ImageContent {
                                        data: junk_b64.into(),
                                        mime_type: "application/octet-stream".into(),
                                        ..Default::default()
                                    }),
                                ],
                                is_error: false,
                                timestamp: 1_700_000_000_000,
                                duration_ms: None,
                                details: None,
                                usage: None,
                                nested_calls: None,
                            },
                        )))
                        .unwrap()
                });
            let text_only_id = host
                .session
                .with_session_manager_mut(|manager| {
                    manager
                        .append_message(AgentMessage::Standard(Message::User(UserMessage {
                            role: kiana_ai::types::UserRole::User,
                            content: UserContent::Text("plain".into()),
                            timestamp: 1_700_000_000_001,
                        })))
                        .unwrap()
                });

            let ok = host
                .v3(
                    "session.image.preview",
                    json!({"session_id": sid, "entry_id": entry_id, "block_index": 1}),
                )
                .await;
            assert_eq!(ok["result"]["status"], "ok", "{ok}");
            let data_url = ok["result"]["dataUrl"].as_str().unwrap_or_default();
            assert!(
                data_url.starts_with("data:image/png;base64,")
                    || data_url.starts_with("data:image/jpeg;base64,"),
                "{ok}"
            );
            assert!(ok["result"]["width"].as_u64().unwrap() >= 1, "{ok}");
            assert!(ok["result"]["width"].as_u64().unwrap() <= 1024, "{ok}");
            assert!(ok["result"]["height"].as_u64().unwrap() <= 1024, "{ok}");

            let svg = host
                .v3(
                    "session.image.preview",
                    json!({"session_id": sid, "entry_id": entry_id, "block_index": 2}),
                )
                .await;
            assert_eq!(svg["result"]["status"], "unsupported_format", "{svg}");
            assert!(svg["result"]["dataUrl"].is_null(), "{svg}");
            assert!(svg["result"]["reason"].as_str().is_some_and(|s| !s.is_empty()));

            let junk = host
                .v3(
                    "session.image.preview",
                    json!({"session_id": sid, "entry_id": entry_id, "block_index": 3}),
                )
                .await;
            assert_eq!(junk["result"]["status"], "undecodable", "{junk}");
            assert!(junk["result"]["dataUrl"].is_null(), "{junk}");
            assert!(junk["result"]["reason"].as_str().is_some_and(|s| !s.is_empty()));

            for (entry, index) in [
                ("missing-entry".to_string(), 1),
                (entry_id.clone(), 0),
                (entry_id.clone(), 99),
                (text_only_id, 0),
            ] {
                let missing = host
                    .v3(
                        "session.image.preview",
                        json!({"session_id": sid, "entry_id": entry, "block_index": index}),
                    )
                    .await;
                assert_eq!(missing["error"]["code"], "E_NOT_FOUND", "{missing}");
            }
        })
        .await;
}
