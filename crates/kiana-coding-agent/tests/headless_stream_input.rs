//! 真实 CLI 与本地 OpenAI-compatible 模型服务的无头契约测试。

use std::collections::VecDeque;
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
    buffered: VecDeque<Vec<u8>>,
    partial: Vec<u8>,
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
            buffered: VecDeque::new(),
            partial: Vec::new(),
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
            loop {
                let line = if let Some(line) = self.buffered.pop_front() {
                    line
                } else {
                    let mut line = std::mem::take(&mut self.partial);
                    let read = self.output.read_until(b'\n', &mut line).await.unwrap();
                    if read != 0 || !line.is_empty() {
                        line
                    } else {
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
                };
                let frame: Value = serde_json::from_slice(&line).unwrap();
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
            let mut stdout: Vec<u8> = self.buffered.drain(..).flatten().collect();
            stdout.extend_from_slice(&self.partial);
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

    async fn wait_for_requests(&mut self, server: &MockServer, count: usize) {
        tokio::time::timeout(WAIT, async {
            let mut output_closed = false;
            while requests(server).await.len() < count {
                tokio::select! {
                    read = self.output.read_until(b'\n', &mut self.partial), if !output_closed => {
                        let read = read.unwrap();
                        if read == 0 {
                            output_closed = true;
                        }
                        if read == 0 || self.partial.last() == Some(&b'\n') {
                            if !self.partial.is_empty() {
                                self.buffered.push_back(std::mem::take(&mut self.partial));
                            }
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {}
                }
            }
        })
        .await
        .expect("mock provider did not receive the request");
    }
}

fn user(text: &str) -> Value {
    json!({"type":"user","message":{"role":"user","content":[{"type":"text","text":text}]}})
}

fn control(id: &str, subtype: &str) -> Value {
    json!({"type":"control_request","requestId":id,"request":{"subtype":subtype}})
}

fn results(output: &Output) -> Vec<Value> {
    lines(output)
        .into_iter()
        .filter(|frame| frame["type"] == "result")
        .collect()
}

async fn wait_for_requests(server: &MockServer, count: usize) {
    tokio::time::timeout(WAIT, async {
        while requests(server).await.len() < count {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("mock provider did not receive the request");
}

#[tokio::test]
async fn stream_input_two_turns_and_fifo_ordering() {
    for count in [2, 3] {
        let server = MockServer::start().await;
        let project = Project::new();
        project.model(&server);
        let texts = ["one", "two", "three"];
        let answers = ["answer one", "answer two", "answer three"];
        let responses = answers[..count]
            .iter()
            .map(|answer| text_reply(answer))
            .collect();
        mount(&server, responses).await;
        let mut stream = Stream::start(&project, &[]);
        let input = texts[..count]
            .iter()
            .map(|text| format!("{}\n", user(text)))
            .collect::<String>();
        stream.send_raw(&input).await;
        let output = stream.finish().await;
        assert_exit(&output, 0);
        let results = results(&output);
        assert_eq!(results.len(), count);
        for (result, answer) in results.iter().zip(&answers[..count]) {
            assert_result(result, "success", "stop");
            assert_eq!(result["num_turns"], 1);
            assert_eq!(result["result"], *answer);
            assert_eq!(result["session_id"], results[0]["session_id"]);
        }
        let requests = requests(&server).await;
        assert_eq!(requests.len(), count);
        for (request, text) in requests.iter().zip(&texts[..count]) {
            let messages = request["messages"].as_array().unwrap();
            assert_eq!(messages.last().unwrap()["role"], "user");
            assert!(
                messages.last().unwrap()["content"]
                    .to_string()
                    .contains(text)
            );
        }
        let sessions = project.sessions();
        assert_eq!(sessions.len(), 1);
        let saved = fs::read_to_string(&sessions[0]).unwrap();
        let dialogue: Vec<_> = saved
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter_map(|entry| {
                let message = &entry["message"];
                match message["role"].as_str() {
                    Some("user" | "assistant") => Some(message["content"].to_string()),
                    _ => None,
                }
            })
            .collect();
        assert_eq!(dialogue.len(), 2 * count);
        for (index, (text, reply)) in texts.iter().zip(&answers[..count]).enumerate() {
            assert!(dialogue[2 * index].contains(text));
            assert!(dialogue[2 * index + 1].contains(reply));
        }
    }
}

#[tokio::test]
async fn stream_input_interrupt_end_eof() {
    for subtype in ["interrupt", "end_session", "eof"] {
        let server = MockServer::start().await;
        let project = Project::new();
        project.model(&server);
        let held = text_reply("held").set_delay(Duration::from_millis(if subtype == "eof" {
            150
        } else {
            3000
        }));
        mount(&server, vec![held, text_reply("next answer")]).await;
        let mut stream = Stream::start(&project, &[]);
        stream.send(user("first")).await;
        stream.wait_for_requests(&server, 1).await;
        if subtype == "eof" {
            let output = stream.finish().await;
            assert_exit(&output, 0);
            let results = results(&output);
            assert_eq!(results.len(), 1);
            assert_result(&results[0], "success", "stop");
            assert_eq!(results[0]["result"], "held");
            continue;
        }

        stream.send(control("action", subtype)).await;
        let result = stream.receive("result").await;
        assert_result(&result, "error_during_execution", "aborted");
        let ack = stream.receive("control_response").await;
        assert_eq!(ack["response"]["request_id"], "action");
        assert_eq!(ack["response"]["subtype"], "success");
        if subtype == "interrupt" {
            stream.send(user("second")).await;
            let result = stream.receive("result").await;
            assert_eq!(result["result"], "next answer");
            assert_result(&result, "success", "stop");
            assert_exit(&stream.finish().await, 0);
            assert_eq!(requests(&server).await.len(), 2);
        } else {
            // 写端仍打开时，end_session 自行退出。
            let status = tokio::time::timeout(WAIT, stream.child.wait())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(status.code(), Some(1));
            assert_eq!(requests(&server).await.len(), 1);
        }
    }
}

fn assert_redacted_parse_error(output: &Output, line: &str, column: usize) {
    let diagnostic = stderr(output).trim_end();
    assert_eq!(
        diagnostic,
        format!(
            "Error parsing streaming input at line 1, column {column}: Unexpected token. Input preview (byte length {}): [redacted] [redacted]",
            line.len()
        )
    );
    assert!(!diagnostic.contains(line));
}

#[tokio::test]
async fn stream_input_idle_eof_and_invalid_lines() {
    let project = Project::new();
    let empty = Stream::start(&project, &[]).finish().await;
    assert_exit(&empty, 0);
    assert!(results(&empty).is_empty());

    for (line, diagnostic) in [
        ("not json", None),
        (
            r#"{"type":"user","message":{"role":"assistant","content":"forbidden"}}"#,
            Some(r#"Error: Invalid field 'message.role': expected "user""#),
        ),
        (
            r#"{"type":"control_request","requestId":"missing"}"#,
            Some("Error: Missing request on control_request (expected an object)"),
        ),
        (
            r#"{"type":"user","message":{"role":"user","content":[{"type":"image","data":"x","mimeType":"image/png"}]}}"#,
            Some(
                r#"Error: Unsupported content block type at 'message.content[0].type': expected "text""#,
            ),
        ),
    ] {
        let mut stream = Stream::start(&project, &[]);
        stream.send_raw(&format!("{line}\n")).await;
        let output = stream.finish().await;
        assert_exit(&output, 1);
        assert!(results(&output).is_empty());
        if let Some(diagnostic) = diagnostic {
            assert_eq!(stderr(&output).trim_end(), diagnostic);
        } else {
            assert_redacted_parse_error(&output, line, 2);
        }
    }
}

#[tokio::test]
async fn stream_input_excludes_positional_prompt() {
    let project = Project::new();
    let mut invalid = Stream::start(&project, &["positional prompt"]);
    // 参数错误可以先于宿主写入返回，允许子进程已关闭管道。
    if let Some(input) = &mut invalid.input {
        let _ = input
            .write_all(format!("{}\nplain text\n", user("first")).as_bytes())
            .await;
    }
    let output = invalid.finish().await;
    assert_exit(&output, 1);
    assert_eq!(
        stderr(&output).trim_end(),
        "Error: --input-format=stream-json cannot be combined with positional prompt arguments."
    );
    assert!(output.stdout.is_empty());
    assert!(project.sessions().is_empty());
}

#[tokio::test]
async fn stream_input_keeps_result_written_before_bad_line() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(&server, vec![text_reply("first reply")]).await;
    let mut stream = Stream::start(&project, &[]);
    stream.send(user("first")).await;
    let result = stream.receive("result").await;
    assert_eq!(result["result"], "first reply");
    let invalid = "plain text";
    stream.send_raw(&format!("{invalid}\n")).await;
    let output = stream.finish().await;
    assert_exit(&output, 1);
    assert!(results(&output).is_empty());
    assert_redacted_parse_error(&output, invalid, 1);
    assert_eq!(requests(&server).await.len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn stream_input_signal_exit_codes() {
    for (signal, code) in [(libc::SIGTERM, 143), (libc::SIGHUP, 129)] {
        let project = Project::new();
        let mut stream = Stream::start(&project, &[]);
        stream.send(control("ready", "interrupt")).await;
        let ack = stream.receive("control_response").await;
        assert_eq!(ack["response"]["request_id"], "ready");
        // SAFETY: pid 由刚启动且已响应的子进程拥有。
        let sent = unsafe { libc::kill(stream.child.id().unwrap() as libc::pid_t, signal) };
        assert_eq!(sent, 0);
        let status = tokio::time::timeout(WAIT, stream.child.wait())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status.code(), Some(code));
        let mut stdout = String::new();
        stream.output.read_to_string(&mut stdout).await.unwrap();
        assert!(!stdout.contains(r#""type":"result""#));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn kill9_session_recovery() {
    use std::io::Write;
    use std::os::unix::process::ExitStatusExt;

    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(
        &server,
        vec![
            text_reply("saved answer"),
            text_reply("never committed").set_delay(Duration::from_secs(6)),
            text_reply("recovered"),
        ],
    )
    .await;
    let first = project
        .run(&["--output-format", "json", "saved prompt"])
        .await;
    assert_exit(&first, 0);
    let original = result(&first);
    let file = project.sessions().pop().unwrap();
    let before = fs::read_to_string(&file).unwrap();
    assert!(before.contains("saved answer"));
    let last = project.root().join("last.txt");
    fs::write(&last, "old").unwrap();

    let mut stream = Stream::start(&project, &["--continue", "-o", last.to_str().unwrap()]);
    stream.send(user("unfinished")).await;
    wait_for_requests(&server, 2).await;
    stream.child.start_kill().unwrap();
    let killed = stream.finish().await;
    assert_eq!(killed.status.signal(), Some(libc::SIGKILL));
    assert!(results(&killed).is_empty());
    assert_eq!(fs::read(&last).unwrap(), b"old");

    let killed_file = fs::read(&file).unwrap();
    assert!(killed_file.starts_with(before.as_bytes()));
    // 普通小记录通常一次写完。主动补齐测试所需的半条记录，确定性覆盖尾行恢复。
    if killed_file.ends_with(b"\n") {
        fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(br#"{"type":"message","broken-tail"#)
            .unwrap();
    }
    let resumed = project
        .run(&["--continue", "--output-format", "json", "new prompt"])
        .await;
    assert_exit(&resumed, 0);
    let recovered = result(&resumed);
    assert_eq!(recovered["session_id"], original["session_id"]);
    assert_eq!(recovered["result"], "recovered");
    let requests = requests(&server).await;
    // 批处理只执行这次给出的输入。中断的那一轮留在历史里，不自动重放。
    assert_eq!(requests.len(), 3);
    let messages = requests[2]["messages"].to_string();
    assert!(messages.contains("unfinished"));
    assert!(messages.contains("new prompt"));
    assert!(messages.contains("saved prompt"));
    assert!(messages.contains("saved answer"));
    assert!(!messages.contains("broken-tail"));
    assert!(stderr(&resumed).contains("No automatic replay."));
    assert!(!stderr(&resumed).contains("Error:"));
    assert_eq!(fs::read(&last).unwrap(), b"old");
}
