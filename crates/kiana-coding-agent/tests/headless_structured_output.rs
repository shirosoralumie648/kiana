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

const SCHEMA: &str = r#"{"type":"object","properties":{"answer":{"type":"string"}},"required":["answer"],"additionalProperties":false}"#;
const REMINDER: &str =
    "You MUST call the StructuredOutput tool to complete this request. Call this tool now.";
const MAX_RETRIES: &str = "Error: Failed to provide valid structured output after 5 attempts";

fn structured(args: Value) -> ResponseTemplate {
    tool_reply(vec![call("StructuredOutput", args, 0)])
}

#[tokio::test]
async fn structured_output_success() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    let path = project.root().join("schema.json");
    fs::write(&path, SCHEMA).unwrap();
    mount(&server, vec![structured(json!({"answer":"done"})); 3]).await;
    for schema in [
        SCHEMA.to_owned(),
        format!("@{}", path.display()),
        path.display().to_string(),
    ] {
        let output = project
            .run(&[
                "--output-format",
                "stream-json",
                "--json-schema",
                &schema,
                "answer",
            ])
            .await;
        assert_exit(&output, 0);
        let events = lines(&output);
        let result = events.last().unwrap();
        assert_eq!(result["subtype"], "success");
        assert_eq!(result["structured_output"], json!({"answer":"done"}));
        assert_eq!(result["result"], "");
        assert!(
            events
                .iter()
                .any(|event| event["type"] == "tool_execution_end"
                    && event["result"]["content"]
                        .as_array()
                        .is_some_and(|content| {
                            content.iter().any(|block| {
                                block["text"] == "Structured output provided successfully"
                            })
                        })),
            "{events:#?}"
        );
    }
    let requests = requests(&server).await;
    assert_eq!(requests.len(), 3);
    for request in requests {
        let tool = request["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["function"]["name"] == "StructuredOutput")
            .unwrap();
        assert_eq!(
            tool["function"]["parameters"],
            json!({"type":"object","additionalProperties":true})
        );
        assert!(
            tool["function"]["description"]
                .as_str()
                .unwrap()
                .starts_with("Return structured output in the requested format")
        );
    }
}

#[tokio::test]
async fn structured_output_retry_success() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(
        &server,
        vec![
            structured(json!({})),
            structured(json!({"answer":"repaired"})),
        ],
    )
    .await;
    let output = project
        .run(&["--output-format", "json", "--json-schema", SCHEMA, "answer"])
        .await;
    assert_exit(&output, 0);
    let result = result(&output);
    assert_eq!(result["subtype"], "success");
    assert_eq!(result["structured_output"], json!({"answer":"repaired"}));
    let requests = requests(&server).await;
    assert_eq!(requests.len(), 2);
    let failed = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "tool")
        .unwrap()["content"]
        .to_string();
    assert!(
        failed.contains("Output does not match required schema: "),
        "{failed}"
    );
    assert!(
        failed.contains("root:") || failed.contains("answer"),
        "{failed}"
    );
    assert!(!requests[1].to_string().contains(REMINDER));
}

#[tokio::test]
async fn structured_output_max_retries() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(&server, vec![structured(json!({})); 5]).await;
    let output = project
        .run(&[
            "--output-format",
            "json",
            "--json-schema",
            SCHEMA,
            "--no-loop-guard",
            "answer",
        ])
        .await;
    assert_exit(&output, 1);
    let result = result(&output);
    assert_eq!(result["subtype"], "error_max_structured_output_retries");
    assert_eq!(result["is_error"], true);
    assert!(result["structured_output"].is_null());
    assert_eq!(stderr(&output).trim_end(), MAX_RETRIES);
    assert_eq!(requests(&server).await.len(), 5);
}

#[tokio::test]
async fn structured_output_reminder_retry_and_limit() {
    for recovered in [true, false] {
        let server = MockServer::start().await;
        let project = Project::new();
        project.model(&server);
        let mut responses = vec![text_reply("plain")];
        if recovered {
            responses.push(structured(json!({"answer":"reminded"})));
        } else {
            // 首次响应加五轮提醒。
            responses.resize(6, text_reply("plain"));
        }
        let expected = responses.len();
        mount(&server, responses).await;
        let output = project
            .run(&["--output-format", "json", "--json-schema", SCHEMA, "answer"])
            .await;
        assert_exit(&output, if recovered { 0 } else { 1 });
        let result = result(&output);
        if recovered {
            assert_eq!(result["subtype"], "success");
            assert_eq!(result["structured_output"], json!({"answer":"reminded"}));
        } else {
            assert_eq!(result["subtype"], "error_max_structured_output_retries");
            assert!(result["structured_output"].is_null());
            assert_eq!(stderr(&output).trim_end(), MAX_RETRIES);
        }
        let requests = requests(&server).await;
        assert_eq!(requests.len(), expected);
        assert!(
            requests[1]["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message["role"] == "user"
                    && message["content"].to_string().contains(REMINDER))
        );
    }
}

#[tokio::test]
async fn structured_output_invalid_schema_precedes_session_creation() {
    let project = Project::new();
    let broken_file = project.root().join("broken.json");
    fs::write(&broken_file, "{broken").unwrap();
    let missing_file = project.root().join("missing.json");
    for (schema, expected) in [
        (
            "{broken".to_owned(),
            "Error: Failed to parse --json-schema:".to_owned(),
        ),
        (
            "[]".to_owned(),
            "Error: --json-schema must be a JSON object".to_owned(),
        ),
        (
            r#"{"pattern":"["}"#.to_owned(),
            "Error: Invalid JSON schema: Invalid regular expression".to_owned(),
        ),
        (
            r#"{"$ref":"https://example.invalid/schema"}"#.to_owned(),
            "Error: Invalid JSON schema: only local $ref is supported".to_owned(),
        ),
        (
            format!("@{}", broken_file.display()),
            "Error: Failed to parse --json-schema:".to_owned(),
        ),
        (
            format!("@{}", missing_file.display()),
            format!(
                "Error: Failed to read --json-schema file {}:",
                missing_file.display()
            ),
        ),
    ] {
        let output = project
            .run(&[
                "--output-format",
                "json",
                "--name",
                "forces session metadata",
                "--json-schema",
                &schema,
                "answer",
            ])
            .await;
        assert_exit(&output, 1);
        assert!(output.stdout.is_empty());
        let error = stderr(&output).trim_end();
        if expected.ends_with(':') || expected.ends_with("regular expression") {
            assert!(error.starts_with(&expected), "{error}");
        } else {
            assert_eq!(error, expected);
        }
        assert!(project.sessions().is_empty());
    }
}

#[tokio::test]
async fn structured_output_session_compat() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    let schema = r#"{"title":"transient-schema-marker","type":"object","properties":{"answer":{"type":"string"}},"required":["answer"]}"#;
    mount(
        &server,
        vec![
            structured(json!({"answer":"saved"})),
            text_reply("resumed without schema"),
            text_reply("continued legacy"),
        ],
    )
    .await;
    let first = project
        .run(&["--output-format", "json", "--json-schema", schema, "first"])
        .await;
    assert_exit(&first, 0);
    let files = project.sessions();
    assert_eq!(files.len(), 1);
    let saved = fs::read_to_string(&files[0]).unwrap();
    assert!(!saved.contains("transient-schema-marker"), "{saved}");
    assert!(!saved.contains(r#""structured_output_schema""#), "{saved}");
    assert!(!saved.contains(r#""structuredOutputSchema""#), "{saved}");
    let second = project
        .run(&["--continue", "--output-format", "json", "second"])
        .await;
    assert_exit(&second, 0);
    let second = result(&second);
    assert_eq!(second["session_id"], result(&first)["session_id"]);
    assert!(second["structured_output"].is_null());

    let old = project.root().join("legacy-v1.jsonl");
    let fixture = include_str!("../../kiana-session/tests/fixtures/sessions/legacy_v1.json");
    fs::write(
        &old,
        fixture.replace(
            "/tmp/legacy",
            project.root().join("project").to_str().unwrap(),
        ),
    )
    .unwrap();
    let output = project
        .run(&[
            "--session",
            old.to_str().unwrap(),
            "--output-format",
            "json",
            "continue",
        ])
        .await;
    assert_exit(&output, 0);
    assert_eq!(result(&output)["result"], "continued legacy");
    let requests = requests(&server).await;
    assert_eq!(requests.len(), 3);
    for request in &requests[1..] {
        assert!(
            !request["tools"].to_string().contains("StructuredOutput"),
            "{request}"
        );
    }
    assert!(
        requests[2]["messages"]
            .to_string()
            .contains("legacy question")
    );
    assert!(
        requests[2]["messages"]
            .to_string()
            .contains("legacy answer")
    );
}
