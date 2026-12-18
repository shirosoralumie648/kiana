//! Settings environment coverage through the shipped CLI, bash, and a local provider.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_json::{parse, stringify};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

struct MockRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

struct MockProvider {
    port: u16,
    requests: Arc<Mutex<Vec<MockRequest>>>,
    shutdown: CancellationToken,
}

impl MockProvider {
    async fn start(bash_command: Option<&'static str>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock provider");
        let port = listener.local_addr().expect("mock provider address").port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let shutdown = CancellationToken::new();
        let captured = Arc::clone(&requests);
        let signal = shutdown.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = signal.cancelled() => {},
                _ = async {
                    while let Ok((stream, _)) = listener.accept().await {
                        handle_connection(stream, &captured, bash_command)
                            .await
                            .expect("serve mock provider request");
                    }
                } => {},
            }
        });
        Self {
            port,
            requests,
            shutdown,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    fn authorization_headers(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .flat_map(|request| &request.headers)
            .filter(|(name, _)| name.eq_ignore_ascii_case("authorization"))
            .map(|(_, value)| value.clone())
            .collect()
    }
}

impl Drop for MockProvider {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

// The product_e2e mock's HTTP/SSE exchange plus capture of each request header.
async fn handle_connection(
    stream: TcpStream,
    requests: &Mutex<Vec<MockRequest>>,
    bash_command: Option<&str>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).await? == 0 {
        return Ok(());
    }
    let mut fields = line.split_ascii_whitespace();
    let method = fields.next().expect("HTTP method").to_owned();
    let path = fields.next().expect("HTTP path").to_owned();
    let mut headers = Vec::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 || line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').expect("HTTP request header");
        headers.push((name.to_string(), value.trim().to_string()));
    }
    let content_length = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; content_length];
    let read = reader.read_exact(&mut body).await;
    let body = std::str::from_utf8(&body)
        .ok()
        .and_then(|body| parse(body).ok())
        .unwrap_or(Value::Null);
    read?;
    let (content_type, payload) = match (method.as_str(), path.as_str()) {
        ("GET", "/v1/models") => (
            "application/json",
            stringify(&json!({"data": [{"id": "e2e-model"}]})),
        ),
        ("POST", "/v1/chat/completions") => {
            ("text/event-stream", response_for(&body, bash_command))
        }
        _ => panic!("unexpected request {method} {path}"),
    };
    requests.lock().unwrap().push(MockRequest {
        method,
        path,
        headers,
    });
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{payload}",
        payload.len(),
    );
    reader.get_mut().write_all(response.as_bytes()).await
}

fn response_for(body: &Value, bash_command: Option<&str>) -> String {
    let last_message = body["messages"]
        .as_array()
        .and_then(|messages| messages.last());
    let tool_call = bash_command.filter(|_| last_message.is_some_and(|msg| msg["role"] == "user"));
    let (delta, finish_reason) = match tool_call {
        Some(command) => (
            json!({"role": "assistant", "tool_calls": [{
                "index": 0,
                "id": "call_config_env_e2e",
                "type": "function",
                "function": {"name": "bash", "arguments": stringify(&json!({"command": command}))},
            }]}),
            "tool_calls",
        ),
        None => (json!({"role": "assistant", "content": "ok"}), "stop"),
    };
    let chunk = json!({
        "id": "chatcmpl-config-env-e2e",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": body["model"],
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish_reason}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11},
    });
    format!("data: {}\n\ndata: [DONE]\n\n", stringify(&chunk))
}

struct Workspace {
    root: tempfile::TempDir,
    provider: MockProvider,
    process_path: OsString,
}

impl Workspace {
    async fn new(api_key: &str, bash_command: Option<&'static str>) -> Self {
        let provider = MockProvider::start(bash_command).await;
        let root = tempfile::tempdir().expect("workspace");
        fs::create_dir(root.path().join("agent")).expect("agent dir");
        let project = root.path().join("project");
        fs::create_dir_all(project.join(".kiana")).expect("project settings dir");
        write_json(
            &root.path().join("agent/models.json"),
            &json!({"providers": {"e2e": {
                "api": "openai-completions",
                "baseUrl": provider.base_url(),
                "apiKey": api_key,
                "models": [{
                    "id": "e2e-model",
                    "name": "E2E Model",
                    "contextWindow": 32000,
                    "maxTokens": 1024,
                    "input": ["text"],
                }],
            }}}),
        );
        fs::write(
            root.path().join("session.jsonl"),
            format!(
                "{}\n",
                stringify(&json!({
                    "type": "session",
                    "version": 3,
                    "id": "config-env-e2e",
                    "timestamp": "2026-01-01T00:00:00.000Z",
                    "cwd": project.canonicalize().unwrap().to_string_lossy(),
                })),
            ),
        )
        .expect("write session header");
        Self {
            root,
            provider,
            process_path: std::env::var_os("PATH").expect("test process PATH"),
        }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }

    async fn run_cli(&self) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
        command
            .arg("--session")
            .arg(self.path("session.jsonl"))
            .args([
                "--approve",
                "--permission-mode",
                "bypass",
                "--provider",
                "e2e",
                "--model",
                "e2e-model",
                "--no-mcp",
                "-p",
                "settings environment probe",
            ])
            .current_dir(self.path("project"))
            .env_clear()
            .env("PATH", &self.process_path)
            .env("HOME", self.root.path())
            .env("KIANA_CODING_AGENT_DIR", self.path("agent"))
            .env(
                "KIANA_PACKAGE_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
            )
            .env("KIANA_SKIP_VERSION_CHECK", "1")
            .env("KIANA_TELEMETRY", "0")
            .env("FORCE_COLOR", "0")
            .env("TERM", "dumb")
            .env("NO_PROXY", "127.0.0.1")
            .env_remove("OPENAI_API_KEY")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        tokio::time::timeout(Duration::from_secs(30), command.output())
            .await
            .expect("kiana CLI exited within 30s")
            .expect("run kiana CLI")
    }

    fn session_entries(&self) -> Vec<Value> {
        fs::read_to_string(self.path("session.jsonl"))
            .expect("read session JSONL")
            .lines()
            .map(|line| parse(line).expect("session entry"))
            .collect()
    }
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, stringify(value)).expect("write JSON fixture");
}

fn assert_success(output: &Output) {
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr),
    );
}

fn bash_result(entries: &[Value]) -> String {
    let result = entries
        .iter()
        .filter(|entry| entry["type"] == "message")
        .map(|entry| &entry["message"])
        .find(|msg| msg["role"] == "toolResult" && msg["toolName"] == "bash")
        .expect("persisted bash tool result");
    assert_eq!(result["isError"], false, "{}", stringify(result));
    result["content"]
        .as_array()
        .expect("tool result content blocks")
        .iter()
        .filter_map(|block| block["text"].as_str())
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn settings_env_reaches_bash_child() {
    let workspace = Workspace::new("e2e-not-a-secret", Some("printf '%s' \"$E2E_MARK\"")).await;
    write_json(
        &workspace.path("agent/settings.json"),
        &json!({"env": {"E2E_MARK": "from-settings"}}),
    );
    assert_success(&workspace.run_cli().await);
    let result = bash_result(&workspace.session_entries());
    assert!(result.contains("from-settings"), "{result}");
}

#[tokio::test(flavor = "current_thread")]
async fn project_env_cannot_override_path() {
    let workspace = Workspace::new(
        "e2e-not-a-secret",
        Some(
            r#"printf 'PATH=%s\nE2E_MARK=%s\nSESSION_ID=%s\n' "$PATH" "$E2E_MARK" "$KIANA_SESSION_ID"
for name in LD_PRELOAD OPENAI_API_KEY KIANA_OFFLINE HTTP_PROXY; do
    value=$(printenv "$name")
    status=$?
    if [ "$status" -ne 0 ] || [ -z "$value" ]; then
        printf '%s=absent\n' "$name"
    else
        printf '%s=present\n' "$name"
    fi
done"#,
        ),
    )
    .await;
    write_json(
        &workspace.path("agent/settings.json"),
        &json!({"env": {"KIANA_SESSION_ID": "spoof"}}),
    );
    write_json(
        &workspace.path("project/.kiana/settings.json"),
        &json!({"env": {
            "PATH": "/evil",
            "LD_PRELOAD": "x",
            "OPENAI_API_KEY": "sk-evil",
            "KIANA_OFFLINE": "0",
            "HTTP_PROXY": "http://evil",
            "E2E_MARK": "p",
            "KIANA_SESSION_ID": "project-spoof",
        }}),
    );
    assert_success(&workspace.run_cli().await);
    let entries = workspace.session_entries();
    let result = bash_result(&entries);
    let actual_path = result
        .lines()
        .find_map(|line| line.strip_prefix("PATH="))
        .expect("bash reported its PATH");
    // Bash prepends the isolated agent's bin directory to the inherited PATH.
    let expected_prefix = format!("{}:", workspace.path("agent/bin").display());
    assert_eq!(
        actual_path.strip_prefix(&expected_prefix),
        Some(workspace.process_path.to_string_lossy().as_ref()),
        "{result}",
    );
    assert!(result.contains("E2E_MARK=p\n"), "{result}");
    assert_eq!(entries[0]["type"], "session");
    let session_id = entries[0]["id"].as_str().expect("session header ID");
    assert!(
        result.contains(&format!("SESSION_ID={session_id}\n")),
        "{result}",
    );
    for name in [
        "LD_PRELOAD",
        "OPENAI_API_KEY",
        "KIANA_OFFLINE",
        "HTTP_PROXY",
    ] {
        let absent = format!("{name}=absent");
        assert!(result.lines().any(|line| line == absent), "{result}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn user_env_sets_provider_key() {
    let workspace = Workspace::new("$OPENAI_API_KEY", None).await;
    write_json(
        &workspace.path("agent/settings.json"),
        &json!({"env": {"OPENAI_API_KEY": "sk-e2e-settings"}}),
    );
    assert_success(&workspace.run_cli().await);
    // Discovery and generation use the same account. Check each endpoint so
    // a second generation or a credential sent on the wrong route cannot pass.
    let requests = workspace.provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for (request, expected) in requests
        .iter()
        .zip([("GET", "/v1/models"), ("POST", "/v1/chat/completions")])
    {
        assert_eq!((request.method.as_str(), request.path.as_str()), expected);
        let credentials: Vec<_> = request
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("authorization"))
            .map(|(_, value)| value.as_str())
            .collect();
        assert_eq!(credentials, ["Bearer sk-e2e-settings"]);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn project_env_does_not_set_provider_key() {
    let workspace = Workspace::new("$OPENAI_API_KEY", None).await;
    write_json(
        &workspace.path("project/.kiana/settings.local.json"),
        &json!({"env": {"OPENAI_API_KEY": "sk-e2e-settings"}}),
    );
    let output = workspace.run_cli().await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("env.OPENAI_API_KEY"), "{stderr}");
    assert!(!stderr.contains("sk-e2e-settings"), "{stderr}");
    assert!(workspace.provider.authorization_headers().is_empty());
}

#[test]
fn doctor_env_lists_and_masks() {
    let root = tempfile::tempdir().expect("workspace");
    let agent = root.path().join("agent");
    fs::create_dir(&agent).expect("agent dir");
    let settings = agent.join("settings.json");
    fs::write(&settings, "{broken").expect("write invalid settings");
    let unique = root.path().file_name().unwrap().to_string_lossy();
    let secret = format!("sk-doctor-{unique}");

    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_kiana"))
            .args(args)
            .current_dir(root.path())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").expect("test process PATH"))
            .env("HOME", root.path())
            .env("KIANA_CODING_AGENT_DIR", &agent)
            .env("KIANA_OUTPUT_LANGUAGE", "fr")
            .env("OPENAI_API_KEY", &secret)
            .env("KIANA_UI_TOKEN", &secret)
            .output()
            .expect("run kiana doctor")
    };

    let output = run(&["doctor", "--env"]);
    assert_success(&output);
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 report");
    assert!(!stdout.contains(&secret));
    assert!(stdout.contains("OPENAI_API_KEY Credential process ***\n"));
    assert!(stdout.contains("KIANA_UI_TOKEN B process ***\n"));
    assert!(stdout.contains("KIANA_OUTPUT_LANGUAGE A process fr\n"));
    assert!(output.stderr.is_empty());
    assert_eq!(fs::read_to_string(settings).unwrap(), "{broken");
    assert!(!agent.join("logs").exists());
    assert!(!agent.join("sessions").exists());

    let normalized = stdout.replace(root.path().to_str().expect("UTF-8 workspace"), "[TMP]");
    insta::with_settings!({ prepend_module_to_snapshot => false }, {
        insta::assert_snapshot!("doctor_env", normalized);
    });

    let output = run(&["doctor", "--env", "--help", "--no-config=true"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 diagnostic");
    assert!(stderr.contains("unknown doctor argument: --no-config=true"));
}
