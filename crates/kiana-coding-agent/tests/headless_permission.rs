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
const PROMPT_CANCELLED: &str = "Permission check was cancelled before a decision was made (approval dialog dismissed or operation aborted). The user did not reject this action.";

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
        if self.root().join("agent/mcp.json").exists() {
            child.env("KIANA_SANDBOX", "none");
        }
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

fn assert_result(result: &Value, subtype: &str, reason: &str) {
    assert_eq!(result["type"], "result");
    assert_eq!(result["subtype"], subtype, "{result}");
    assert_eq!(result["is_error"], subtype != "success", "{result}");
    assert_eq!(result["stop_reason"], reason, "{result}");
}

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};

const STREAM: &[&str] = &[
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
];

struct Stream {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    seen: Vec<Value>,
}

impl Stream {
    fn start(project: &Project, args: &[&str]) -> Self {
        let mut child = project
            .command(STREAM)
            .args(args)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            input,
            output,
            seen: Vec::new(),
        }
    }

    async fn send(&mut self, value: Value) {
        self.send_raw(&format!("{value}\n")).await;
    }

    async fn send_raw(&mut self, message: &str) {
        self.input
            .as_mut()
            .unwrap()
            .write_all(message.as_bytes())
            .await
            .unwrap();
    }

    async fn receive(&mut self, kind: &str) -> Value {
        tokio::time::timeout(WAIT, async {
            let mut line = String::new();
            loop {
                line.clear();
                if self.output.read_line(&mut line).await.unwrap() == 0 {
                    let mut error = String::new();
                    self.child
                        .stderr
                        .take()
                        .unwrap()
                        .read_to_string(&mut error)
                        .await
                        .unwrap();
                    panic!(
                        "kiana closed stdout waiting for {kind}: {error}; seen={:?}",
                        self.seen
                    );
                }
                let frame: Value = serde_json::from_str(&line).unwrap();
                self.seen.push(frame.clone());
                if frame["type"] == kind {
                    return frame;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {kind}; seen={:?}", self.seen))
    }

    async fn finish(mut self) -> Output {
        drop(self.input.take());
        tokio::time::timeout(WAIT, async {
            let mut stdout = Vec::new();
            // 并发排空事件流，防止管道写满后子进程等不到退出。
            let (output, drained) = tokio::join!(
                self.child.wait_with_output(),
                self.output.read_to_end(&mut stdout),
            );
            drained.unwrap();
            let mut output = output.unwrap();
            output.stdout = stdout;
            output
        })
        .await
        .expect("kiana did not exit")
    }
}

fn user(text: &str) -> Value {
    json!({"type":"user","message":{"role":"user","content":[{"type":"text","text":text}]}})
}

fn control(id: &str, subtype: &str) -> Value {
    json!({"type":"control_request","requestId":id,"request":{"subtype":subtype}})
}

const ASK: &[&str] = &[
    "--permission-mode",
    "default",
    "--permission-prompt-tool",
    "stdio",
    "--yes",
];

fn write_reply() -> ResponseTemplate {
    tool_reply(vec![call(
        "write",
        json!({"path":"a.txt","content":"old"}),
        0,
    )])
}

fn success_response(id: &Value, response: Value) -> Value {
    json!({"type":"control_response","response":{
        "subtype":"success","requestId":id,"response":response
    }})
}

async fn pending(project: &Project) -> (Stream, Value) {
    let mut stream = Stream::start(project, ASK);
    stream.send(user("write a file")).await;
    let request = stream.receive("control_request").await;
    assert_eq!(request["request"]["subtype"], "can_use_tool");
    assert_eq!(request["request"]["tool_name"], "write");
    assert_eq!(
        request["request"]["input"],
        json!({"path":"a.txt","content":"old"})
    );
    assert!(
        !request["request"]["tool_use_id"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    (stream, request["request_id"].clone())
}

#[tokio::test]
async fn permission_stdio_allow_and_updated_input() {
    for rewritten in [false, true] {
        let server = MockServer::start().await;
        let project = Project::new();
        project.model(&server);
        mount(&server, vec![write_reply(), text_reply("wrote")]).await;
        let (mut stream, id) = pending(&project).await;
        let updated = if rewritten {
            json!({"path":"b.txt","content":"new"})
        } else {
            json!({})
        };
        let response = success_response(&id, json!({"behavior":"allow","updatedInput":updated}));
        stream.send(response.clone()).await;
        stream.send(response).await;
        let result = stream.receive("result").await;
        assert_result(&result, "success", "stop");
        assert_eq!(result["permission_denials"], json!([]));
        assert_eq!(
            stream
                .seen
                .iter()
                .filter(|line| line["type"] == "control_request")
                .count(),
            1
        );
        let output = stream.finish().await;
        assert_exit(&output, 0);
        let path = project.root().join("project");
        if rewritten {
            assert!(!path.join("a.txt").exists());
            assert_eq!(fs::read(path.join("b.txt")).unwrap(), b"new");
        } else {
            assert_eq!(fs::read(path.join("a.txt")).unwrap(), b"old");
            assert!(!path.join("b.txt").exists());
        }
        let requests = requests(&server).await;
        assert_eq!(requests.len(), 2);
        assert!(
            requests[1]["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| {
                    message["role"] == "tool"
                        && message["content"].to_string().contains(if rewritten {
                            "b.txt"
                        } else {
                            "a.txt"
                        })
                })
        );
    }
}

#[tokio::test]
async fn permission_stdio_deny_interrupt() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(&server, vec![write_reply()]).await;
    let (mut stream, id) = pending(&project).await;
    stream
        .send(success_response(
            &id,
            json!({
                "behavior":"deny","message":"not allowed","interrupt":true
            }),
        ))
        .await;
    let result = stream.receive("result").await;
    let output = stream.finish().await;
    assert!(!project.root().join("project/a.txt").exists());
    assert_eq!(requests(&server).await.len(), 1);
    assert_eq!(result["permission_denials"][0]["reason"], "not allowed");
    assert_result(&result, "error_during_execution", "aborted");
    assert_exit(&output, 1);
}

#[tokio::test]
async fn permission_stdio_error_and_host_cancel() {
    for cancelled in [false, true] {
        let server = MockServer::start().await;
        let project = Project::new();
        project.model(&server);
        mount(&server, vec![write_reply(), text_reply("finished")]).await;
        let (mut stream, id) = pending(&project).await;
        let message = if cancelled {
            json!({"type":"control_cancel_request","requestId":id})
        } else {
            json!({"type":"control_response","response":{
                "subtype":"error","requestId":id,"error":"host stopped"
            }})
        };
        stream.send(message).await;
        stream
            .send(success_response(
                &id,
                json!({"behavior":"allow","updatedInput":{}}),
            ))
            .await;
        let result = stream.receive("result").await;
        assert_result(&result, "success", "stop");
        assert_eq!(
            result["permission_denials"][0]["reason"],
            if cancelled {
                PROMPT_CANCELLED
            } else {
                "Tool permission request failed: host stopped"
            }
        );
        assert_exit(&stream.finish().await, 0);
        assert!(!project.root().join("project/a.txt").exists());
    }
}

#[tokio::test]
async fn permission_stdio_abort_race_and_eof() {
    for interrupt in [true, false] {
        let server = MockServer::start().await;
        let project = Project::new();
        project.model(&server);
        mount(&server, vec![write_reply(), text_reply("finished")]).await;
        let (mut stream, id) = pending(&project).await;
        if interrupt {
            stream.send(control("abort", "interrupt")).await;
            stream
                .send(success_response(
                    &id,
                    json!({"behavior":"allow","updatedInput":{}}),
                ))
                .await;
            let result = stream.receive("result").await;
            assert_result(&result, "error_during_execution", "aborted");
            assert_eq!(result["permission_denials"][0]["reason"], PROMPT_CANCELLED);
            let ack = stream.receive("control_response").await;
            assert_eq!(ack["response"]["request_id"], "abort");
            assert_eq!(ack["response"]["subtype"], "success");
            assert!(
                stream.seen.iter().any(|frame| {
                    frame["type"] == "control_cancel_request" && frame["request_id"] == id
                }),
                "{:?}",
                stream.seen
            );
            assert_exit(&stream.finish().await, 1);
        } else {
            drop(stream.input.take());
            let result = stream.receive("result").await;
            assert_result(&result, "success", "stop");
            assert_eq!(result["permission_denials"][0]["reason"], PROMPT_CANCELLED);
            assert_exit(&stream.finish().await, 0);
        }
        assert!(!project.root().join("project/a.txt").exists());
    }
}

#[tokio::test]
async fn permission_stdio_control_protocol_tolerance() {
    let project = Project::new();
    let mut stream = Stream::start(&project, ASK);
    stream.send_raw(" \n\n").await;
    stream.send(json!({"type":"keep_alive"})).await;
    stream.send(json!({"type":"future_type"})).await;
    stream
        .send(success_response(
            &json!("orphan"),
            json!({"behavior":"allow","updatedInput":{}}),
        ))
        .await;
    stream.send(control("idle", "interrupt")).await;
    let ack = stream.receive("control_response").await;
    assert_eq!(ack["response"]["request_id"], "idle");
    assert_eq!(ack["response"]["subtype"], "success");
    assert!(stream.seen.iter().all(|line| line["type"] != "result"));
    let output = stream.finish().await;
    assert_exit(&output, 0);
    assert!(lines(&output).iter().all(|line| line["type"] != "result"));
}

const MCP_TOOL: &str = "mcp__perm__decide";

fn node_available() -> bool {
    let available = std::process::Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success());
    if !available {
        eprintln!("Skipping MCP permission fixture because node is unavailable");
    }
    available
}

fn configure_mcp(project: &Project, mode: &str) {
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mcp-permission-server.mjs");
    fs::write(
        project.root().join("agent/mcp.json"),
        json!({"mcpServers":{
            "perm":{"command":"node","args":[script],"exposure":"direct","env":{
                "KIANA_MCP_PERM_MODE":mode,
                "KIANA_MCP_PERM_UPDATED_INPUT":r#"{"path":"b.txt","content":"approved by mcp"}"#
            }}
        }})
        .to_string(),
    )
    .unwrap();
}

#[tokio::test]
async fn permission_mcp_startup_errors() {
    let project = Project::new();
    for (tool, diagnostic) in [
        (
            "Bash",
            "Error: tool Bash (passed via --permission-prompt-tool) must be an MCP tool",
        ),
        (
            "mcp__missing__decide",
            "Error: MCP tool mcp__missing__decide (passed via --permission-prompt-tool) not found. Available MCP tools: none",
        ),
    ] {
        let output = project
            .run(&[
                "--output-format",
                "json",
                "--permission-prompt-tool",
                tool,
                "write",
            ])
            .await;
        assert_exit(&output, 1);
        assert_eq!(stderr(&output).trim_end(), diagnostic);
        assert!(output.stdout.is_empty());
    }
    assert!(project.sessions().is_empty());
}

#[tokio::test]
async fn permission_mcp_startup_discovers_fixture_tools() {
    if !node_available() {
        return;
    }
    let project = Project::new();
    configure_mcp(&project, "allow");
    let output = project
        .run(&[
            "--no-sandbox",
            "--permission-prompt-tool",
            MCP_TOOL,
            "--output-format",
            "text",
        ])
        .await;
    assert_exit(&output, 0);
    let missing = project
        .run(&[
            "--no-sandbox",
            "--permission-prompt-tool",
            "mcp__perm__missing",
            "--output-format",
            "json",
        ])
        .await;
    assert_exit(&missing, 1);
    assert_eq!(
        stderr(&missing).trim_end(),
        "Error: MCP tool mcp__perm__missing (passed via --permission-prompt-tool) not found. Available MCP tools: mcp__perm__decide"
    );
}

#[tokio::test]
async fn permission_mcp_allow_deny_hidden_and_invalid_results() {
    if !node_available() {
        return;
    }
    for mode in [
        "allow",
        "allow_updated",
        "deny",
        "non_text",
        "bad_json",
        "error_allow",
    ] {
        let server = MockServer::start().await;
        let project = Project::new();
        project.model(&server);
        configure_mcp(&project, mode);
        mount(&server, vec![write_reply(), text_reply("finished")]).await;
        let output = project
            .run(&[
                "--no-sandbox",
                "--permission-mode",
                "default",
                "--permission-prompt-tool",
                MCP_TOOL,
                "--output-format",
                "json",
                "--yes",
                "write",
            ])
            .await;
        assert_exit(&output, 0);
        let result = result(&output);
        assert_result(&result, "success", "stop");
        let denials = result["permission_denials"].as_array().unwrap();
        let cwd = project.root().join("project");
        if mode == "allow" {
            assert!(cwd.join("a.txt").exists());
            assert!(denials.is_empty());
        } else if mode == "allow_updated" {
            assert!(!cwd.join("a.txt").exists());
            assert_eq!(fs::read(cwd.join("b.txt")).unwrap(), b"approved by mcp");
            assert!(denials.is_empty());
        } else {
            assert!(!cwd.join("a.txt").exists());
            assert!(!cwd.join("b.txt").exists());
            assert_eq!(denials.len(), 1);
            let reason = denials[0]["reason"].as_str().unwrap();
            match mode {
                "deny" => assert_eq!(reason, "blocked by mcp"),
                "non_text" => assert_eq!(
                    reason,
                    r#"Permission prompt tool returned an invalid result. Expected a single text block param with type="text" and a string text value."#
                ),
                "bad_json" | "error_allow" => assert!(
                    reason.starts_with("Tool permission request failed: "),
                    "{reason}"
                ),
                _ => unreachable!(),
            }
        }
        let requests = requests(&server).await;
        assert_eq!(requests.len(), 2);
        for request in requests {
            assert!(
                request["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|tool| tool["function"]["name"] == "write")
            );
            assert!(!request.to_string().contains(MCP_TOOL), "{request}");
        }
    }
}
