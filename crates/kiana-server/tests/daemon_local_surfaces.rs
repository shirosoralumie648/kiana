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
        let cwd = workspace.to_str().unwrap();
        let agent = scratch.0.join("agent");
        fs::create_dir_all(&agent).unwrap();
        let mut continuity = ContinuityOptions::new(scratch.0.join("state"));
        continuity.background = false;
        continuity.checkpoints = false;
        let model_runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            models_path: ModelsPathOption::Disabled,
            allow_model_network: false,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        let session = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(cwd.into()),
            agent_dir: Some(agent.to_string_lossy().into_owned()),
            model_runtime: Some(model_runtime),
            model: Some(Model {
                id: "gpt-4o".into(),
                provider: "openai".into(),
                api: "openai-completions".into(),
                input: vec![ModelInputModality::Text],
                ..Default::default()
            }),
            session_manager: Some(SessionManager::create(cwd, agent.to_str(), None).unwrap()),
            settings_manager: Some(SettingsManager::in_memory(Default::default())),
            continuity: Some(continuity),
            no_tools: Some(NoTools::All),
            memory_enabled_override: Some(false),
            ..Default::default()
        })
        .await
        .unwrap()
        .session;
        let server = DaemonServer::new(
            EventFeed::new(),
            DaemonConfig {
                auth_token: Some(AUTH.into()),
                ..DaemonConfig::default()
            },
        )
        .with_local_http(workspace, session.clone())
        .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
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

    async fn websocket(&self) -> WebSocketStream<TcpStream> {
        let request = format!("ws://{}/events", self.address);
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
            for ignored in [".git/objects", "target", "node_modules", "data"] {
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
