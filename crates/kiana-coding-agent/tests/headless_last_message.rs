//! 真实 CLI 与本地 OpenAI-compatible 模型服务的无头契约测试。

use std::fs;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const WAIT: Duration = Duration::from_secs(10);

struct Project(tempfile::TempDir);

impl Project {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        for dir in ["project", "agent", "sessions"] {
            fs::create_dir(root.path().join(dir)).unwrap();
        }
        fs::write(
            root.path().join("agent/settings.json"),
            r#"{"retry":{"enabled":false,"provider":{"maxRetries":0}}}"#,
        )
        .unwrap();
        let project = Self(root);
        project.configure_model("http://127.0.0.1:1/v1");
        project
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn model(&self, server: &MockServer) {
        self.configure_model(&format!("{}/v1", server.uri()));
    }

    fn configure_model(&self, base_url: &str) {
        fs::write(
            self.root().join("agent/models.json"),
            json!({"providers":{"e2e":{
                "api":"openai-completions", "baseUrl":base_url,
                "apiKey":"mock-key", "models":[{
                    "id":"headless-model", "name":"Headless E2E", "contextWindow":32000,
                    "maxTokens":1024, "input":["text"],
                    "cost":{"input":1000,"output":2000,"cacheRead":100,"cacheWrite":500}
                }]
            }}})
            .to_string(),
        )
        .unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kiana"));
        child
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root())
            .env("KIANA_CODING_AGENT_DIR", self.root().join("agent"))
            .env(
                "KIANA_PACKAGE_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
            )
            .env("KIANA_OFFLINE", "1")
            .env("TERM", "dumb")
            .env("NO_COLOR", "1")
            .current_dir(self.root().join("project"))
            .arg("--session-dir")
            .arg(self.root().join("sessions"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        child.args(["--model", "e2e/headless-model"]).args(args);
        child
    }

    async fn run(&self, args: &[&str]) -> Output {
        tokio::time::timeout(WAIT, self.command(args).output())
            .await
            .expect("kiana timed out")
            .unwrap()
    }

    fn sessions(&self) -> Vec<std::path::PathBuf> {
        fs::read_dir(self.root().join("sessions"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "jsonl")
            })
            .collect()
    }
}

fn completion(delta: Value, finish: &str, input: u64, output: u64) -> ResponseTemplate {
    let chunk = json!({
        "id":"chatcmpl-headless", "object":"chat.completion.chunk", "created":0,
        "model":"headless-model",
        "choices":[{"index":0, "delta":delta, "finish_reason":finish}],
        "usage":{"prompt_tokens":input, "completion_tokens":output, "total_tokens":input+output}
    });
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

fn text_reply(text: &str) -> ResponseTemplate {
    completion(json!({"role":"assistant","content":text}), "stop", 10, 2)
}

fn call(name: &str, args: Value, index: usize) -> Value {
    json!({"index":index,"id":format!("call_{index}"),"type":"function",
        "function":{"name":name,"arguments":args.to_string()}})
}

fn tool_reply(calls: Vec<Value>) -> ResponseTemplate {
    completion(
        json!({"role":"assistant","tool_calls":calls}),
        "tool_calls",
        10,
        2,
    )
}

fn provider_error() -> ResponseTemplate {
    ResponseTemplate::new(500).set_body_json(json!({"error":{"message":"mock provider failure"}}))
}

async fn mount(server: &MockServer, templates: Vec<ResponseTemplate>) {
    let index = std::sync::atomic::AtomicUsize::new(0);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(move |_: &wiremock::Request| {
            let next = index.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            templates
                .get(next)
                .cloned()
                .unwrap_or_else(|| ResponseTemplate::new(400))
        })
        .mount(server)
        .await;
}

async fn requests(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| serde_json::from_slice(&request.body).unwrap())
        .collect()
}

fn stderr(output: &Output) -> &str {
    std::str::from_utf8(&output.stderr).unwrap()
}

fn assert_exit(output: &Output, expected: i32) {
    assert_eq!(
        output.status.code(),
        Some(expected),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        stderr(output)
    );
}

fn lines(output: &Output) -> Vec<Value> {
    std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{line}: {error}")))
        .collect()
}

fn result(output: &Output) -> Value {
    let mut lines = lines(output);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert_eq!(
        output.stdout.iter().filter(|byte| **byte == b'\n').count(),
        1
    );
    let result = lines.pop().unwrap();
    assert_eq!(result["type"], "result");
    result
}

fn assert_result(result: &Value, subtype: &str, reason: &str) {
    assert_eq!(result["type"], "result");
    assert_eq!(result["subtype"], subtype, "{result}");
    assert_eq!(result["is_error"], subtype != "success", "{result}");
    assert_eq!(result["stop_reason"], reason, "{result}");
}

#[tokio::test]
async fn last_message_success_overwrites_without_trailing_newline() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(&server, vec![text_reply("final answer"); 2]).await;
    let last = project.root().join("last.txt");
    fs::write(&last, "old, longer than final answer").unwrap();
    let original_permissions = fs::metadata(&last).unwrap().permissions();
    let output = project
        .run(&[
            "-o",
            last.to_str().unwrap(),
            "--output-format",
            "text",
            "say something",
        ])
        .await;
    assert_exit(&output, 0);
    assert_eq!(output.stdout, b"final answer\n");
    assert_eq!(fs::read(&last).unwrap(), b"final answer");
    assert_eq!(
        fs::metadata(&last).unwrap().permissions(),
        original_permissions
    );

    let new = project.root().join("new.txt");
    let output = project
        .run(&[
            "--output-last-message",
            new.to_str().unwrap(),
            "say something",
        ])
        .await;
    assert_exit(&output, 0);
    assert_eq!(fs::read(&new).unwrap(), b"final answer");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(new).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[tokio::test]
async fn last_message_structured_output_fallback() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(
        &server,
        vec![tool_reply(vec![call(
            "StructuredOutput",
            json!({"answer":"yes"}),
            0,
        )])],
    )
    .await;
    let last = project.root().join("last.txt");
    let output = project
        .run(&[
            "--output-format",
            "json",
            "--json-schema",
            r#"{"type":"object","required":["answer"]}"#,
            "--output-last-message",
            last.to_str().unwrap(),
            "structured answer",
        ])
        .await;
    assert_exit(&output, 0);
    let result = result(&output);
    assert_eq!(result["result"], "");
    assert_eq!(result["structured_output"], json!({"answer":"yes"}));
    assert_eq!(fs::read(last).unwrap(), br#"{"answer":"yes"}"#);
    assert_eq!(requests(&server).await.len(), 1);
}

#[tokio::test]
async fn last_message_failure_empty_and_warning() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(
        &server,
        vec![
            provider_error(),
            tool_reply(vec![call(
                "write",
                json!({"path":"only-tool.txt","content":"written"}),
                0,
            )]),
            completion(json!({"role":"assistant"}), "stop", 10, 2),
        ],
    )
    .await;
    let last = project.root().join("last.txt");
    fs::write(&last, "old").unwrap();
    let error = project
        .run(&[
            "-o",
            last.to_str().unwrap(),
            "--output-format",
            "json",
            "fail",
        ])
        .await;
    assert_exit(&error, 1);
    assert_result(&result(&error), "error_during_execution", "error");
    assert_eq!(fs::read(&last).unwrap(), b"old");
    let empty = project
        .run(&[
            "-o",
            last.to_str().unwrap(),
            "--output-format",
            "json",
            "empty",
        ])
        .await;
    assert_exit(&empty, 0);
    let result = result(&empty);
    assert_result(&result, "success", "stop");
    assert_eq!(result["result"], "");
    assert_eq!(
        fs::read(project.root().join("project/only-tool.txt")).unwrap(),
        b"written"
    );
    assert!(fs::read(&last).unwrap().is_empty());
    assert_eq!(
        stderr(&empty).trim_end(),
        format!(
            "Warning: no last agent message; wrote empty content to {}",
            last.display()
        )
    );
}

#[tokio::test]
async fn last_message_path_safety_rejects_directories_before_session_creation() {
    let project = Project::new();
    let target = project.root().join("project");
    let output = project
        .run(&[
            "-o",
            target.to_str().unwrap(),
            "--name",
            "should not persist",
            "hello",
        ])
        .await;
    assert_exit(&output, 1);
    assert!(output.stdout.is_empty());
    assert_eq!(
        stderr(&output).trim_end(),
        format!(
            "Error: Failed to open --output-last-message file {}: output path must be a regular file",
            target.display()
        )
    );
    assert!(project.sessions().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn last_message_path_safety_rejects_links_fifo_and_device() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;

    let project = Project::new();
    let original = project.root().join("original.txt");
    let symbolic = project.root().join("symbolic.txt");
    let hard = project.root().join("hard.txt");
    let fifo = project.root().join("fifo");
    fs::write(&original, "untouched").unwrap();
    symlink(&original, &symbolic).unwrap();
    fs::hard_link(&original, &hard).unwrap();
    let name = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: 路径在临时目录中，C 字符串在调用期间有效。
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);

    for (path, detail) in [
        (symbolic.as_path(), "output path is a symbolic link"),
        (hard.as_path(), "output file has multiple hard links"),
        (fifo.as_path(), "output path must be a regular file"),
        (Path::new("/dev/null"), "output path must be a regular file"),
    ] {
        let output = project
            .run(&[
                "-o",
                path.to_str().unwrap(),
                "--name",
                "should not persist",
                "hello",
            ])
            .await;
        assert_exit(&output, 1);
        assert!(output.stdout.is_empty());
        assert_eq!(
            stderr(&output).trim_end(),
            format!(
                "Error: Failed to open --output-last-message file {}: {detail}",
                path.display()
            )
        );
        assert!(project.sessions().is_empty());
    }
    assert_eq!(fs::read(original).unwrap(), b"untouched");
}

#[cfg(unix)]
#[tokio::test]
async fn last_message_path_safety_detects_replacement() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(
        &server,
        vec![text_reply("final answer").set_delay(Duration::from_secs(2))],
    )
    .await;
    let last = project.root().join("last.txt");
    let original = project.root().join("moved.txt");
    fs::write(&last, "old").unwrap();
    let child = project
        .command(&[
            "-o",
            last.to_str().unwrap(),
            "--output-format",
            "json",
            "answer",
        ])
        .spawn()
        .unwrap();
    tokio::time::timeout(WAIT, async {
        while requests(&server).await.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("mock provider did not receive request");
    fs::rename(&last, &original).unwrap();
    fs::write(&last, "replacement").unwrap();
    let output = tokio::time::timeout(WAIT, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert_exit(&output, 1);
    assert_result(&result(&output), "success", "stop");
    assert_eq!(
        stderr(&output).trim_end(),
        format!(
            "Error: Failed to write --output-last-message file {}: output path was replaced",
            last.display()
        )
    );
    assert_eq!(fs::read(&last).unwrap(), b"replacement");
    assert_eq!(fs::read(&original).unwrap(), b"old");
}
