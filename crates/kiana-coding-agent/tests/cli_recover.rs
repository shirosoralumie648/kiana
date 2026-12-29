//! `kiana -c --recover continue|discard` 真实二进制无头契约（#257）。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use kiana_agent_core::AgentMessage;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantRole, Message, StopReason, ToolCall,
    ToolCallKind, Usage, UsageCost, UserContent, UserMessage, UserRole,
};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, Command};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const INTERRUPTED_WARNING: &str = "Previous task was interrupted. No automatic replay. Open the interactive session to review it.";
const POLL_STEP: Duration = Duration::from_millis(20);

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
        Self(root)
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn sessions_dir(&self) -> PathBuf {
        self.root().join("sessions")
    }

    fn configure_model(&self, server: &MockServer) {
        fs::write(
            self.root().join("agent/models.json"),
            json!({"providers":{"e2e":{
                "api":"openai-completions", "baseUrl":format!("{}/v1", server.uri()),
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

    fn command(&self, args: &[String]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root())
            .env("KIANA_CODING_AGENT_DIR", self.root().join("agent"))
            .env(
                "KIANA_PACKAGE_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
            )
            .env("KIANA_OFFLINE", "1")
            .env("KIANA_SKIP_VERSION_CHECK", "1")
            .env("TERM", "dumb")
            .env("NO_COLOR", "1")
            .current_dir(self.root().join("project"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .args(args);
        command
    }

    fn session_args(&self, extra: &[&str]) -> Vec<String> {
        let mut args = vec![
            "--session-dir".to_string(),
            self.sessions_dir().to_string_lossy().into_owned(),
            "--model".to_string(),
            "e2e/headless-model".to_string(),
        ];
        args.extend(extra.iter().map(|s| (*s).to_string()));
        args
    }

    fn only_session_file(&self) -> PathBuf {
        let files = session_files(&self.sessions_dir());
        assert_eq!(files.len(), 1, "expected one session file, got {files:?}");
        files.into_iter().next().unwrap()
    }

    async fn seed_session(
        &self,
        server: &MockServer,
        interrupted_bash: Option<(String, Vec<ToolCall>)>,
    ) -> PathBuf {
        self.configure_model(server);
        mount_script(server, vec![text_reply("seed ok")]).await;
        let output = self
            .run_session(&["-p", "SEED_PROMPT"], Duration::from_secs(30))
            .await;
        assert_eq!(
            output.status.code(),
            Some(0),
            "seed failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let file = self.only_session_file();
        {
            let mut manager = open_manager(&file, &self.sessions_dir());
            let user = user_message("被中断的问题", 10);
            manager.append_message(user).unwrap();
            if let Some((_, calls)) = interrupted_bash {
                manager
                    .append_message(assistant_with_calls(calls, 11))
                    .unwrap();
            }
        }
        file
    }

    async fn run_session(&self, extra: &[&str], limit: Duration) -> std::process::Output {
        let args = self.session_args(extra);
        let mut runner = ChildRunner::spawn(self.command(&args));
        runner
            .wait_with_output(limit, &format!("kiana {extra:?}"))
            .await
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

fn session_files(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .collect()
}

fn open_manager(file: &Path, sessions_dir: &Path) -> SessionManager {
    SessionManager::open(
        &file.to_string_lossy(),
        Some(&sessions_dir.to_string_lossy()),
        None,
    )
    .unwrap()
}

fn user_message(text: &str, timestamp: i64) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Text(text.to_string()),
        timestamp,
    }))
}

fn usage() -> Usage {
    Usage {
        input: 1,
        output: 1,
        cache_read: 0,
        cache_write: 0,
        cache_write1h: None,
        reasoning: None,
        total_tokens: 2,
        cost: UsageCost::default(),
        cache_read_evidence: None,
        web_search_requests: 0,
    }
}

fn bash_call(id: &str, command: &str) -> ToolCall {
    let mut arguments = kiana_ai::types::JsonObject::new();
    arguments.insert("command".to_string(), Value::String(command.to_string()));
    ToolCall {
        kind_tool_call: ToolCallKind::ToolCall,
        id: id.to_string(),
        name: "bash".to_string(),
        arguments,
        thought_signature: None,
        namespace: None,
        arguments_error: None,
    }
}

fn assistant_with_calls(calls: Vec<ToolCall>, timestamp: i64) -> AgentMessage {
    AgentMessage::Standard(Message::Assistant(AssistantMessage {
        role: AssistantRole::Assistant,
        content: calls
            .into_iter()
            .map(AssistantContentBlock::ToolCall)
            .collect(),
        api: "openai-completions".to_string(),
        provider: "e2e".to_string(),
        model: "headless-model".to_string(),
        usage: usage(),
        stop_reason: StopReason::ToolUse,
        timestamp,
        ..Default::default()
    }))
}

fn completion(delta: Value, finish: &str) -> ResponseTemplate {
    let chunk = json!({
        "id":"chatcmpl-headless", "object":"chat.completion.chunk", "created":0,
        "model":"headless-model",
        "choices":[{"index":0, "delta":delta, "finish_reason":finish}],
        "usage":{"prompt_tokens":10,"completion_tokens":2,"total_tokens":12}
    });
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

fn text_reply(text: &str) -> ResponseTemplate {
    completion(json!({"role":"assistant","content":text}), "stop")
}

fn bash_reply(id: &str, command: &str) -> ResponseTemplate {
    completion(
        json!({"role":"assistant","tool_calls":[{"index":0,"id":id,"type":"function",
            "function":{"name":"bash","arguments":json!({"command":command}).to_string()}}]}),
        "tool_calls",
    )
}

async fn mount_script(server: &MockServer, templates: Vec<ResponseTemplate>) {
    server.reset().await;
    let templates = Arc::new(templates);
    let index = AtomicUsize::new(0);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(move |_: &wiremock::Request| {
            let next = index.fetch_add(1, Ordering::Relaxed);
            templates
                .get(next)
                .cloned()
                .unwrap_or_else(|| ResponseTemplate::new(400))
        })
        .mount(server)
        .await;
}

async fn posts(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| {
            request.method.as_str() == "POST" && request.url.path() == "/v1/chat/completions"
        })
        .map(|request| serde_json::from_slice(&request.body).unwrap())
        .collect()
}

struct ChildRunner {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl ChildRunner {
    fn spawn(mut command: Command) -> Self {
        let mut child = command.spawn().expect("spawn kiana");
        let stdin = child.stdin.take();
        Self { child, stdin }
    }

    fn keep_stdin_open(&self) {
        assert!(
            self.stdin.is_some(),
            "child stdin must be piped and held open"
        );
    }

    async fn write_stdin(&mut self, bytes: &[u8]) {
        self.stdin
            .as_mut()
            .expect("stdin piped")
            .write_all(bytes)
            .await
            .expect("write child stdin");
    }

    async fn wait_exit(&mut self, limit: Duration, label: &str) -> ExitStatus {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait kiana") {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "{label} did not exit within {limit:?}"
            );
            tokio::time::sleep(POLL_STEP).await;
        }
    }

    async fn wait_with_output(&mut self, limit: Duration, label: &str) -> std::process::Output {
        let mut stdout = self.child.stdout.take().expect("stdout piped");
        let mut stderr = self.child.stderr.take().expect("stderr piped");
        let out_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stdout.read_to_end(&mut buf).await;
            buf
        });
        let err_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf).await;
            buf
        });
        let status = self.wait_exit(limit, label).await;
        let stdout = out_task.await.unwrap();
        let stderr = err_task.await.unwrap();
        std::process::Output {
            status,
            stdout,
            stderr,
        }
    }
}

impl Drop for ChildRunner {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

fn assert_conflict_output(output: &std::process::Output) {
    assert_eq!(
        output.status.code(),
        Some(2),
        "expected exit 2, got {:?}\nstdout={}\nstderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stdout.is_empty(),
        "conflict must not write stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Error"), "stderr missing Error: {stderr}");
    assert!(
        stderr.contains("--recover"),
        "stderr missing --recover: {stderr}"
    );
}

fn assert_result_line(stdout: &[u8], expected_session_id: &str) {
    let text = std::str::from_utf8(stdout).unwrap();
    assert!(
        text.ends_with('\n'),
        "result line must end with newline: {text:?}"
    );
    assert_eq!(
        text.bytes().filter(|b| *b == b'\n').count(),
        1,
        "expected exactly one line: {text}"
    );
    let value: Value = serde_json::from_str(text.trim_end_matches('\n')).unwrap();
    assert_eq!(value["type"], "result", "{value}");
    assert_eq!(value["session_id"], expected_session_id, "{value}");
    assert_eq!(value["num_turns"], 0, "{value}");
    assert_eq!(value["result"], "", "{value}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_recover_conflict_matrix_exits_2_with_zero_side_effects() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.configure_model(&server);
    mount_script(&server, vec![text_reply("seed ok")]).await;
    let seed = project
        .run_session(&["-p", "SEED_PROMPT"], Duration::from_secs(30))
        .await;
    assert_eq!(seed.status.code(), Some(0));
    mount_script(&server, vec![text_reply("unexpected")]).await;
    let file = project.only_session_file();
    let before = fs::read(&file).unwrap();
    let before_files = session_files(&project.sessions_dir()).len();

    let mut rows: Vec<(String, Vec<String>)> = vec![
        (
            "bare --recover".into(),
            strings(&["--continue", "--recover"]),
        ),
        (
            "bare --recover then flag".into(),
            strings(&["--recover", "--continue"]),
        ),
        (
            "unknown value".into(),
            strings(&["--continue", "--recover", "bogus"]),
        ),
        (
            "restart unsupported".into(),
            strings(&["--continue", "--recover", "restart"]),
        ),
        (
            "duplicate --recover".into(),
            strings(&[
                "--continue",
                "--recover",
                "continue",
                "--recover",
                "discard",
            ]),
        ),
        (
            "continue without --continue".into(),
            strings(&["--recover", "continue"]),
        ),
        (
            "discard without --continue".into(),
            strings(&["--recover", "discard"]),
        ),
    ];
    for (label, extra) in [
        ("--resume", strings(&["--resume"])),
        ("-r", strings(&["-r"])),
        ("--session x", strings(&["--session", "x"])),
        ("--session-id x", strings(&["--session-id", "x"])),
        ("--fork x", strings(&["--fork", "x"])),
        ("--worktree", strings(&["--worktree"])),
        ("--worktree=foo", strings(&["--worktree=foo"])),
        ("--ephemeral", strings(&["--ephemeral"])),
        ("--serve", strings(&["--serve"])),
        ("--serve-control", strings(&["--serve-control"])),
        ("--pm-web", strings(&["--pm-desk", "--web"])),
        ("--pm-desk", strings(&["--pm-desk"])),
        ("@file", strings(&["@notes.txt"])),
        ("positional prompt", strings(&["do something"])),
        (
            "--input-format stream-json",
            strings(&["--input-format", "stream-json"]),
        ),
        ("--mode rpc", strings(&["--mode", "rpc"])),
        ("--mode acp", strings(&["--mode", "acp"])),
        ("--acp", strings(&["--acp"])),
    ] {
        let mut args = project.session_args(&["--continue", "--recover", "continue"]);
        args.extend(extra);
        rows.push((label.to_string(), args));
    }

    let nongit = project.root().join("plain-dir");
    fs::create_dir_all(&nongit).unwrap();
    let mut wt_args = project.session_args(&["--continue", "--recover", "continue", "--worktree"]);
    wt_args.extend(strings(&["--worktree"]));
    for (label, args) in rows {
        let mut command = project.command(&args);
        if label == "--worktree" {
            command.current_dir(&nongit);
        }
        let mut runner = ChildRunner::spawn(command);
        let output = runner
            .wait_with_output(Duration::from_secs(5), &label)
            .await;
        assert_conflict_output(&output);
        assert_eq!(
            fs::read(&file).unwrap(),
            before,
            "{label} modified session file"
        );
        assert_eq!(
            session_files(&project.sessions_dir()).len(),
            before_files,
            "{label} created session files"
        );
        assert!(
            posts(&server).await.is_empty(),
            "{label} made model requests"
        );
    }

    for flag in ["--settings", "--api-key-stdin"] {
        for open_stdin in [false, true] {
            let base: Vec<&str> = if flag == "--settings" {
                vec!["--settings", "-"]
            } else {
                vec!["--api-key-stdin"]
            };
            let mut args = project.session_args(&["--continue", "--recover", "continue"]);
            args.extend(strings(&base));
            let mut command = project.command(&args);
            if open_stdin {
                command.stdin(Stdio::piped());
            }
            let mut runner = ChildRunner::spawn(command);
            if open_stdin {
                runner.keep_stdin_open();
                runner.write_stdin(b"{\"partial\":").await;
            }
            let output = runner
                .wait_with_output(
                    Duration::from_secs(3),
                    &format!("{flag} open_stdin={open_stdin}"),
                )
                .await;
            assert_conflict_output(&output);
        }
    }
    assert_eq!(fs::read(&file).unwrap(), before);
    assert_eq!(session_files(&project.sessions_dir()).len(), before_files);
    assert!(posts(&server).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_recover_discard_and_empty_continue_noop_and_open_stdin_pipe() {
    let server = MockServer::start().await;
    let project = Project::new();
    let file = project.seed_session(&server, None).await;
    mount_script(&server, vec![text_reply("must not run")]).await;
    let before = fs::read(&file).unwrap();

    let args = project.session_args(&["--continue", "--recover", "discard"]);
    let mut command = project.command(&args);
    command.stdin(Stdio::piped());
    let mut runner = ChildRunner::spawn(command);
    runner.write_stdin(b"SHOULD_NOT_BE_PREPENDED").await;
    runner.keep_stdin_open();
    let first = runner
        .wait_with_output(Duration::from_secs(5), "--recover discard with open stdin")
        .await;
    assert_eq!(
        first.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(first.stdout.is_empty());
    let after_first = fs::read(&file).unwrap();
    assert!(
        after_first.len() > before.len(),
        "discard must persist dismissal"
    );
    assert_eq!(
        after_first
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .count(),
        before
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .count()
            + 1,
        "discard must append exactly one JSONL line"
    );
    let appended = String::from_utf8(after_first[before.len()..].to_vec()).unwrap();
    assert!(
        appended.contains("kiana.interruption-dismissed"),
        "missing dismissal entry: {appended}"
    );
    assert!(!appended.contains("SHOULD_NOT_BE_PREPENDED"));
    assert!(!String::from_utf8_lossy(&before).contains("SHOULD_NOT_BE_PREPENDED"));
    assert!(posts(&server).await.is_empty());

    let second = project
        .run_session(
            &["--continue", "--recover", "discard"],
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(second.status.code(), Some(0));
    assert!(second.stdout.is_empty());
    assert_eq!(fs::read(&file).unwrap(), after_first);

    let third = project
        .run_session(
            &["--continue", "--recover", "continue"],
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(third.status.code(), Some(0));
    assert!(third.stdout.is_empty());
    assert_eq!(fs::read(&file).unwrap(), after_first);
    assert!(posts(&server).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_recover_noop_output_modes() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.configure_model(&server);
    mount_script(&server, vec![text_reply("seed ok")]).await;
    let seeded = project
        .run_session(&["-p", "SEED_PROMPT"], Duration::from_secs(30))
        .await;
    assert_eq!(seeded.status.code(), Some(0));
    let file = project.only_session_file();
    let session_id = {
        let manager = open_manager(&file, &project.sessions_dir());
        manager.get_session_id().to_string()
    };
    mount_script(&server, vec![text_reply("must not run")]).await;
    let before = fs::read(&file).unwrap();

    for action in ["continue", "discard"] {
        for mode in [None, Some("text"), Some("json"), Some("stream-json")] {
            let mut args = vec!["--continue", "--recover", action];
            if let Some(mode) = mode {
                args.push("--output-format");
                args.push(mode);
            }
            let output = project.run_session(&args, Duration::from_secs(5)).await;
            assert_eq!(
                output.status.code(),
                Some(0),
                "action {action} mode {mode:?} stderr={}",
                String::from_utf8_lossy(&output.stderr)
            );
            if mode.is_none() || mode == Some("text") {
                assert!(output.stdout.is_empty(), "mode {mode:?} wrote stdout");
            } else {
                assert_result_line(&output.stdout, &session_id);
            }
            assert_eq!(fs::read(&file).unwrap(), before);
            assert!(posts(&server).await.is_empty());
        }
    }

    // A fresh fixture with an actual interrupted task: discard is also a no-op ResultObject.
    let project2 = Project::new();
    let file2 = project2.seed_session(&server, None).await;
    mount_script(&server, vec![text_reply("must not run")]).await;
    let session_id2 = {
        let manager = open_manager(&file2, &project2.sessions_dir());
        manager.get_session_id().to_string()
    };
    let before2 = fs::read(&file2).unwrap();
    let discard_json = project2
        .run_session(
            &[
                "--continue",
                "--recover",
                "discard",
                "--output-format",
                "json",
            ],
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(discard_json.status.code(), Some(0));
    assert_result_line(&discard_json.stdout, &session_id2);
    let after2 = fs::read(&file2).unwrap();
    assert!(after2.len() > before2.len());
    assert!(String::from_utf8_lossy(&after2).contains("kiana.interruption-dismissed"));
    assert!(posts(&server).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_recover_help_version_and_short_c() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.configure_model(&server);
    mount_script(&server, vec![text_reply("seed ok")]).await;
    let seeded = project
        .run_session(&["-p", "SEED_PROMPT"], Duration::from_secs(30))
        .await;
    assert_eq!(seeded.status.code(), Some(0));
    let file = project.only_session_file();
    let before = fs::read(&file).unwrap();
    server.reset().await;

    let help = project
        .run_session(
            &["-c", "--recover", "discard", "--help"],
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(
        help.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&help.stderr)
    );
    assert!(
        String::from_utf8_lossy(&help.stdout).contains("--recover"),
        "help stdout must mention --recover"
    );
    assert!(
        help.stderr.is_empty(),
        "help must not write stderr: {}",
        String::from_utf8_lossy(&help.stderr)
    );
    assert_eq!(fs::read(&file).unwrap(), before);

    let version = project
        .run_session(
            &["--continue", "--recover", "continue", "--version"],
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(version.status.code(), Some(0));
    assert!(version.stderr.is_empty());
    assert!(!version.stdout.is_empty());
    assert_eq!(fs::read(&file).unwrap(), before);

    let short_c = project
        .run_session(&["-c", "--recover", "discard"], Duration::from_secs(5))
        .await;
    assert_eq!(short_c.status.code(), Some(0));
    assert!(short_c.stdout.is_empty());
    assert_eq!(fs::read(&file).unwrap(), before);

    let bad_help = project
        .run_session(
            &["-c", "--recover", "bogus", "--help"],
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(bad_help.status.code(), Some(2));
    assert_eq!(fs::read(&file).unwrap(), before);
    assert!(posts(&server).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_recover_continue_runs_once_and_respects_permissions() {
    let server = MockServer::start().await;
    let project = Project::new();
    let file = project.seed_session(&server, None).await;
    mount_script(&server, vec![text_reply("继续完成")]).await;

    let continued = project
        .run_session(
            &[
                "--continue",
                "--recover",
                "continue",
                "--yes",
                "--output-format",
                "json",
            ],
            Duration::from_secs(30),
        )
        .await;
    assert_eq!(
        continued.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&continued.stdout),
        String::from_utf8_lossy(&continued.stderr)
    );
    let result: Value = serde_json::from_str(String::from_utf8_lossy(&continued.stdout).trim())
        .unwrap_or_else(|e| {
            panic!(
                "expected one JSON result: {e}: {}",
                String::from_utf8_lossy(&continued.stdout)
            )
        });
    assert!(
        result["result"]
            .as_str()
            .unwrap_or_default()
            .contains("继续完成"),
        "{result}"
    );

    let sent = posts(&server).await;
    assert_eq!(sent.len(), 1, "expected exactly one continuation POST");
    let body_text = sent[0].to_string();
    let original_count = sent[0]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user" && m.to_string().contains("被中断的问题"))
        .count();
    assert_eq!(original_count, 1, "original user prompt must appear once");
    assert!(
        body_text.contains("继续之前中断的任务")
            || body_text.contains("继续回答上一条中断的用户请求"),
        "continuation prompt missing from request: {body_text}"
    );

    let raw_after = String::from_utf8(fs::read(&file).unwrap()).unwrap();
    assert!(
        raw_after.contains("继续完成"),
        ".jsonl missing assistant reply"
    );
    let user_entries: Vec<Value> = raw_after
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| entry["message"]["role"] == "user")
        .collect();
    assert_eq!(
        user_entries.len(),
        3,
        "unexpected user entries: {user_entries:?}"
    );
    assert_eq!(
        user_entries
            .iter()
            .filter(|entry| entry.to_string().contains("SEED_PROMPT"))
            .count(),
        1
    );
    assert_eq!(
        user_entries
            .iter()
            .filter(|entry| {
                let text = entry.to_string();
                text.contains("继续之前中断的任务") || text.contains("继续回答上一条中断的用户请求")
            })
            .count(),
        1,
        "continuation must be persisted once: {user_entries:?}"
    );
    assert_eq!(
        user_entries
            .iter()
            .filter(|entry| entry.to_string().contains("被中断的问题"))
            .count(),
        1,
        "original question must not be replayed as a new user entry"
    );

    // Second scenario: Unknown bash step must hit repeat guard once, then a fresh Ask is denied without --yes.
    let project2 = Project::new();
    let server2 = MockServer::start().await;
    let pwned = project2.root().join("pwned.txt");
    let fresh = project2.root().join("fresh.txt");
    let pwned_cmd = format!("touch {}", pwned.display());
    let fresh_cmd = format!("touch {}", fresh.display());
    let pwned_seed = pwned_cmd.clone();
    let file2 = project2
        .seed_session(
            &server2,
            Some((
                pwned_seed.clone(),
                vec![bash_call("seed-bash", &pwned_seed)],
            )),
        )
        .await;
    assert!(fs::read(&file2).unwrap().len() > 0);

    // Fail closed on Ask deterministically via ask rule in settings.json.
    fs::write(
        project2.root().join("agent/settings.json"),
        r#"{"retry":{"enabled":false,"provider":{"maxRetries":0}},"permissions":{"mode":"default","ask":["bash"]}}"#,
    )
    .unwrap();
    mount_script(
        &server2,
        vec![
            bash_reply("c1", &pwned_cmd),
            bash_reply("c2", &fresh_cmd),
            text_reply("done"),
        ],
    )
    .await;
    let guarded = project2
        .run_session(
            &["--continue", "--recover", "continue"],
            Duration::from_secs(30),
        )
        .await;
    assert_eq!(
        guarded.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&guarded.stdout),
        String::from_utf8_lossy(&guarded.stderr)
    );
    assert!(!pwned.exists(), "guard-blocked command must not execute");
    assert!(
        !fresh.exists(),
        "headless Ask without --yes must fail closed"
    );
    let sent2 = posts(&server2).await;
    assert_eq!(sent2.len(), 3, "expected 3 model turns");
    assert!(
        sent2[1].to_string().contains("Verify the current result"),
        "second POST must carry repeat-guard block feedback: {}",
        sent2[1]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_recover_default_continue_does_not_auto_replay_and_skips_cron() {
    let server = MockServer::start().await;
    let project = Project::new();
    let file = project.seed_session(&server, None).await;
    assert!(file.exists());
    mount_script(&server, vec![text_reply("ok"), text_reply("again")]).await;

    let plain = project
        .run_session(&["--continue", "-p", "新指令"], Duration::from_secs(30))
        .await;
    assert_eq!(plain.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&plain.stderr);
    assert!(
        stderr.contains(INTERRUPTED_WARNING),
        "missing interruption warning: {stderr}"
    );
    assert!(!stderr.contains("Cron scheduler started"));
    let sent = posts(&server).await;
    assert_eq!(sent.len(), 1, "only the new instruction run should execute");

    // Now interrupt again and confirm --recover runs skip cron and the warning.
    {
        let mut manager = open_manager(&file, &project.sessions_dir());
        manager
            .append_message(user_message("又一次中断的问题", 20))
            .unwrap();
    }
    mount_script(&server, vec![text_reply("unused")]).await;
    let discarded = project
        .run_session(
            &["--continue", "--recover", "discard"],
            Duration::from_secs(5),
        )
        .await;
    assert_eq!(discarded.status.code(), Some(0));
    let derr = String::from_utf8_lossy(&discarded.stderr);
    assert!(!derr.contains("Cron scheduler started"), "{derr}");
    assert!(
        !derr.contains("Previous task was interrupted. No automatic replay."),
        "{derr}"
    );
    assert!(posts(&server).await.is_empty());

    {
        let mut manager = open_manager(&file, &project.sessions_dir());
        manager
            .append_message(user_message("第三次中断的问题", 30))
            .unwrap();
    }
    mount_script(&server, vec![text_reply("续上了")]).await;
    let continued = project
        .run_session(
            &["--continue", "--recover", "continue", "--yes"],
            Duration::from_secs(30),
        )
        .await;
    assert_eq!(
        continued.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&continued.stderr)
    );
    let cerr = String::from_utf8_lossy(&continued.stderr);
    assert!(!cerr.contains("Cron scheduler started"), "{cerr}");
    assert!(
        !cerr.contains("Previous task was interrupted. No automatic replay."),
        "{cerr}"
    );
    assert_eq!(posts(&server).await.len(), 1);
}

fn tool_result_msg(id: &str, text: &str, timestamp: i64) -> AgentMessage {
    use kiana_ai::types::{
        TextContent, TextKind, ToolResultMessage, ToolResultRole, UserContentBlock,
    };
    AgentMessage::Standard(Message::ToolResult(ToolResultMessage {
        role: ToolResultRole::ToolResult,
        tool_call_id: id.to_string(),
        tool_name: "bash".to_string(),
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: text.to_string(),
            text_signature: None,
        })],
        details: None,
        usage: None,
        nested_calls: None,
        is_error: false,
        timestamp,
        duration_ms: None,
    }))
}

fn assert_tool_pairing_multisets(body: &Value) {
    use std::collections::BTreeMap;
    let messages = body["messages"].as_array().expect("messages array");
    let mut idx = 0;
    while idx < messages.len() {
        if messages[idx]["role"] != "assistant" {
            idx += 1;
            continue;
        }
        let mut expected: BTreeMap<String, usize> = BTreeMap::new();
        if let Some(calls) = messages[idx]["tool_calls"].as_array() {
            for call in calls {
                let id = call["id"].as_str().expect("tool call id").to_string();
                *expected.entry(id).or_insert(0) += 1;
            }
        }
        idx += 1;
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        while idx < messages.len() && messages[idx]["role"] == "tool" {
            let id = messages[idx]["tool_call_id"]
                .as_str()
                .expect("tool_call_id")
                .to_string();
            *seen.entry(id).or_insert(0) += 1;
            idx += 1;
        }
        assert_eq!(
            seen, expected,
            "tool_calls multiset must match tool results: {body}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_recover_pairing_multiset_on_wire() {
    let server = MockServer::start().await;
    let project = Project::new();
    let file = project.seed_session(&server, None).await;
    {
        let mut manager = open_manager(&file, &project.sessions_dir());
        // 跨轮同 id：第 1 轮 dup_id 已有结果，第 2 轮 dup_id 中断无结果；同批 dup_batch 出现 2 次只有 1 个结果。
        manager
            .append_message(assistant_with_calls(
                vec![bash_call("dup_id", "echo first")],
                20,
            ))
            .unwrap();
        manager
            .append_message(tool_result_msg("dup_id", "first done", 21))
            .unwrap();
        manager
            .append_message(user_message("第二轮继续", 22))
            .unwrap();
        manager
            .append_message(assistant_with_calls(
                vec![
                    bash_call("dup_id", "echo second"),
                    bash_call("dup_batch", "echo batch-a"),
                    bash_call("dup_batch", "echo batch-b"),
                ],
                23,
            ))
            .unwrap();
        manager
            .append_message(tool_result_msg("dup_batch", "only one", 24))
            .unwrap();
    }

    // 冷开配对只修内存视图，canonical `.jsonl` 一个字节都不能多。
    let before_open = fs::read(&file).unwrap();
    let _manager = open_manager(&file, &project.sessions_dir());
    assert_eq!(
        fs::read(&file).unwrap(),
        before_open,
        "cold open wrote pairing"
    );

    mount_script(&server, vec![text_reply("续跑完成")]).await;
    let continued = project
        .run_session(
            &["--continue", "--recover", "continue", "--yes"],
            Duration::from_secs(30),
        )
        .await;
    assert_eq!(
        continued.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&continued.stderr)
    );
    let sent = posts(&server).await;
    assert!(!sent.is_empty(), "expected at least one POST");
    for body in &sent {
        assert_tool_pairing_multisets(body);
    }
}
