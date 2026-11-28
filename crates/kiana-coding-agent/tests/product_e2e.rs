//! 真实产品 E2E：真实 `kiana` 二进制 + 本地确定性 OpenAI-compatible mock provider。
//!
//! 不使用进程内 Faux Provider，也不访问外部网络。每个用例记录实际命令、退出码、
//! mock 捕获的请求体与持久化会话文件；失败时保留临时目录供复查。
//!
//! 覆盖：
//! - E2E-A：创建零 Run Work → `/work list` → `/work use` → 真实 prompt 携带 Work Header。
//! - E2E-B：Work A → B → A 的请求隔离。
//! - E2E-D：`/work verify` 三态与用户覆盖。
//! - E2E-C：RPC 审批（Allow once → 执行；Reject → 零副作用）。
//! - E2E-NESTED：子代理 `ctx.executeTool` 受 `disallowedTools` 约束。
//!
//! - E2E-E：`sigkill_after_nested_injection_recovers` 验证 SIGKILL 后的会话恢复。

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const INIT_PROMPT_PREFIX: &str = "Please analyze this codebase and create an AGENTS.md file";

/// 本地 mock provider：按请求顺序返回固定文本，并保留完整请求体。
#[derive(Default)]
struct MockProvider {
    port: u16,
    requests: Arc<Mutex<Vec<serde_json::Value>>>,
    served: Arc<AtomicUsize>,
    paused_request: Arc<(Mutex<Option<usize>>, Condvar)>,
}

impl MockProvider {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock provider");
        let port = listener.local_addr().expect("addr").port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let served = Arc::new(AtomicUsize::new(0));
        let paused_request = Arc::new((Mutex::new(None), Condvar::new()));
        let requests_thread = Arc::clone(&requests);
        let served_thread = Arc::clone(&served);
        let pause_thread = Arc::clone(&paused_request);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    continue;
                };
                let requests = Arc::clone(&requests_thread);
                let served = Arc::clone(&served_thread);
                let pause = Arc::clone(&pause_thread);
                std::thread::spawn(move || handle_connection(stream, requests, served, pause));
            }
        });
        Self {
            port,
            requests,
            served,
            paused_request,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    fn request_count(&self) -> usize {
        self.served.load(Ordering::SeqCst)
    }

    fn wait_for_requests(&self, expected: usize, timeout: Duration) {
        let started = Instant::now();
        while self.request_count() < expected {
            if started.elapsed() > timeout {
                panic!(
                    "mock provider received {} request(s), expected {expected}",
                    self.request_count()
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn taken(&self) -> Vec<serde_json::Value> {
        self.requests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    #[cfg(unix)]
    fn pause_request(&self, number: usize) {
        *self.paused_request.0.lock().unwrap() = Some(number);
    }

    #[cfg(unix)]
    fn release_request(&self) {
        *self.paused_request.0.lock().unwrap() = None;
        self.paused_request.1.notify_all();
    }
}

fn handle_connection(
    mut stream: TcpStream,
    requests: Arc<Mutex<Vec<serde_json::Value>>>,
    served: Arc<AtomicUsize>,
    paused_request: Arc<(Mutex<Option<usize>>, Condvar)>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(read) => {
                buffer.extend_from_slice(&chunk[..read]);
                if let Some(position) = find_header_end(&buffer) {
                    break position;
                }
            }
            Err(_) => return,
        }
    };
    let header_text = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let content_length = header_text
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let body_start = header_end + 4;
    while buffer.len() < body_start + content_length {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            Err(_) => break,
        }
    }
    let body = &buffer[body_start..buffer.len().min(body_start + content_length)];
    let body_json = std::str::from_utf8(body)
        .ok()
        .and_then(|body| kiana_json::parse(body).ok())
        .unwrap_or_default();
    let served_count = {
        let mut requests = requests.lock().unwrap_or_else(|p| p.into_inner());
        requests.push(body_json.clone());
        served.fetch_add(1, Ordering::SeqCst)
    };
    {
        let (number, ready) = &*paused_request;
        let number = number.lock().unwrap_or_else(|p| p.into_inner());
        let _ = ready.wait_timeout_while(number, Duration::from_secs(30), |number| {
            *number == Some(served_count + 1)
        });
    }

    let payload = response_for(&body_json, served_count);
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
        payload.len(),
        payload
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

/// 按请求内容脚本化响应：第一次请求返回 tool call，工具结果之后返回文本。
fn response_for(body: &serde_json::Value, seq: usize) -> String {
    if let Some(response) = plan_response(body, seq) {
        return response;
    }
    let has_tool_result = body
        .get("messages")
        .and_then(serde_json::Value::as_array)
        .and_then(|messages| messages.last())
        .and_then(|message| message.get("role"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|role| matches!(role, "tool" | "toolResult"));
    let body_text = body.to_string();
    let is_child = body_text.contains("restricted test agent");
    if has_tool_result {
        // 把工具结果带回最终文本：父会话里看不到子代理 transcript，拒绝证据必须
        // 经子代理的 tool result → 最终回答 → 父会话 task 结果这条路显式出现。
        // `/init` 也回显实际的工具结果，便于同时核对 provider 请求与终端输出。
        if is_child || body_text.contains(INIT_PROMPT_PREFIX) {
            let tool_text = body
                .get("messages")
                .and_then(serde_json::Value::as_array)
                .and_then(|messages| messages.last())
                .and_then(|message| message.get("content"))
                .map(|content| match content {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default();
            let excerpt: String = tool_text.chars().take(2000).collect();
            return if is_child {
                text_sse(&format!("child tool result: {excerpt}"))
            } else {
                text_sse(&excerpt)
            };
        }
        return text_sse("done");
    }
    // 只看本轮 user 文本；整个会话历史里旧 marker 不能让后续请求重复触发旧工具。
    let prompt = body
        .get("messages")
        .and_then(serde_json::Value::as_array)
        .and_then(|messages| {
            messages.iter().rev().find(|message| {
                message.get("role").and_then(serde_json::Value::as_str) == Some("user")
            })
        })
        .and_then(|message| message.get("content"))
        .map(|content| match content {
            serde_json::Value::String(text) => text.clone(),
            other => other.to_string(),
        })
        .unwrap_or_default();
    if prompt.contains("create an AGENTS.md file") {
        return tool_sse(
            seq,
            "write",
            serde_json::json!({"path": "AGENTS.md", "content": "# AGENTS.md\n\nE2E init"}),
        );
    }
    if prompt.contains("E2E-APPROVAL-ALLOW") {
        return tool_sse(
            seq,
            "bash",
            serde_json::json!({ "command": "printf approved > approval.txt" }),
        );
    }
    if prompt.contains("E2E-APPROVAL-DENY") {
        return tool_sse(
            seq,
            "bash",
            serde_json::json!({ "command": "printf denied > denied.txt" }),
        );
    }
    if prompt.contains("E2E-NESTED") {
        return tool_sse(
            seq,
            "task",
            serde_json::json!({
                "description": "nested probe",
                "prompt": "NESTED-CHILD",
                "subagent_type": "restricted",
                "acceptance_criteria": ["file:artifact.txt exists"],
            }),
        );
    }
    if prompt.contains("NESTED-CHILD") {
        return tool_sse(seq, "nested_probe", serde_json::json!({}));
    }
    if let Some(index) = prompt.find("E2E-READ-SECRET:") {
        let rest = &prompt[index + "E2E-READ-SECRET:".len()..];
        let path = rest.split('"').next().unwrap_or_default();
        return tool_sse(seq, "read", serde_json::json!({ "path": path }));
    }
    if prompt.contains("E2E-READ-INSIDE") {
        return tool_sse(seq, "read", serde_json::json!({ "path": "inside.txt" }));
    }
    if prompt.contains("E2E-WRITE-INSIDE") {
        return tool_sse(
            seq,
            "write",
            serde_json::json!({ "path": "out.txt", "content": "written" }),
        );
    }
    if prompt.contains("E2E-BASH-DYNAMIC") {
        return tool_sse(
            seq,
            "bash",
            serde_json::json!({ "command": "cat $KUBECONFIG" }),
        );
    }
    text_sse("ok")
}

fn plan_response(body: &serde_json::Value, seq: usize) -> Option<String> {
    use serde_json::json;

    let messages = body["messages"].as_array()?;
    let user = messages
        .iter()
        .rposition(|message| message["role"] == "user")?;
    let content = &messages[user]["content"];
    let prompt = content.as_str().or_else(|| {
        content
            .as_array()?
            .iter()
            .find_map(|block| block["text"].as_str())
    })?;
    if prompt.starts_with("Read the approved plan at ") {
        return Some(text_sse("plan turn finished"));
    }
    let results = messages[user + 1..]
        .iter()
        .filter(|message| message["role"] == "tool")
        .count();
    let (name, arguments) = match (prompt, results) {
        ("E2E-PLAN-WRITE", 0) => ("EnterPlanMode", json!({})),
        ("E2E-PLAN-WRITE", 1) => ("update_plan", json!({"plan": plan_steps()})),
        ("E2E-PLAN-WRITE", 2) => (
            "write",
            json!({"path":"must-not-write.txt","content":"unexpected write"}),
        ),
        ("E2E-PLAN-EXIT", 0) => ("ExitPlanMode", json!({})),
        ("E2E-PLAN-WRITE" | "E2E-PLAN-EXIT", _) => {
            return Some(text_sse("plan turn finished"));
        }
        _ => return None,
    };
    Some(tool_sse(seq, name, arguments))
}

fn plan_steps() -> serde_json::Value {
    serde_json::json!([
        {"step":"Review requirements","status":"in_progress"},
        {"step":"Record findings","status":"pending"}
    ])
}

fn tool_sse(seq: usize, name: &str, arguments: serde_json::Value) -> String {
    let call = serde_json::json!({
        "id": format!("chatcmpl-e2e-{seq}"),
        "object": "chat.completion.chunk",
        "created": 0,
        "model": "e2e-model",
        "choices": [{
            "index": 0,
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": format!("call_e2e_{seq}"),
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": kiana_json::stringify(&arguments),
                    },
                }],
            },
            "finish_reason": "tool_calls",
        }],
        "usage": {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11},
    });
    format!("data: {}\n\ndata: [DONE]\n\n", kiana_json::stringify(&call))
}

fn text_sse(text: &str) -> String {
    let chunk = serde_json::json!({
        "id": "chatcmpl-e2e",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": "e2e-model",
        "choices": [{"index": 0, "delta": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11},
    });
    format!(
        "data: {}\n\ndata: [DONE]\n\n",
        kiana_json::stringify(&chunk)
    )
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

struct Workspace {
    root: tempfile::TempDir,
    provider: MockProvider,
}

impl Workspace {
    fn new() -> Self {
        Self::with_provider(MockProvider::start())
    }

    fn with_provider(provider: MockProvider) -> Self {
        let root = tempfile::tempdir().expect("workspace");
        std::fs::create_dir_all(root.path().join("agent")).expect("agent dir");
        std::fs::create_dir_all(root.path().join("project")).expect("project dir");
        let models = serde_json::json!({
            "providers": {
                "e2e": {
                    "api": "openai-completions",
                    "baseUrl": provider.base_url(),
                    "apiKey": "e2e-not-a-secret",
                    "models": [{
                        "id": "e2e-model",
                        "name": "E2E Model",
                        "contextWindow": 32000,
                        "maxTokens": 1024,
                        "input": ["text"]
                    }]
                }
            }
        });
        std::fs::write(
            root.path().join("agent/models.json"),
            kiana_json::stringify(&models),
        )
        .expect("write models.json");
        // `--print` 的面板命令不会自己落盘会话文件；先写一个合法的 v3 header，
        // 后续进程通过 `--session <path>` 复用同一会话与同一 Work 账本。
        let header = serde_json::json!({
            "type": "session",
            "version": 3,
            "id": "e2e-session",
            "timestamp": "2026-01-01T00:00:00.000Z",
            "cwd": root.path().join("project").display().to_string(),
        });
        std::fs::write(
            root.path().join("session.jsonl"),
            format!("{}\n", kiana_json::stringify(&header)),
        )
        .expect("write session header");
        Self { root, provider }
    }

    fn project(&self) -> PathBuf {
        self.root.path().join("project")
    }

    /// 真实二进制的公共启动环境（`kiana` 与 `kiana-rpc` 共用）。
    fn command_for(&self, binary: &str, args: &[&str]) -> Command {
        let mut command = Command::new(binary);
        command
            .arg("--session")
            .arg(self.root.path().join("session.jsonl"))
            .args(args)
            .current_dir(self.project())
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.root.path())
            .env("KIANA_CODING_AGENT_DIR", self.root.path().join("agent"))
            .env(
                "KIANA_PACKAGE_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
            )
            .env("KIANA_CONTINUITY", "1")
            .env("KIANA_CONTINUITY_DIR", self.root.path().join("continuity"))
            .env("KIANA_OFFLINE", "1")
            .env("KIANA_SKIP_VERSION_CHECK", "1")
            .env("FORCE_COLOR", "0")
            .env("TERM", "dumb");
        command
    }

    fn spawn(&self, args: &[&str]) -> Child {
        let mut command = self.command_for(env!("CARGO_BIN_EXE_kiana"), args);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn kiana")
    }

    fn run(&self, args: &[&str]) -> ChildResult {
        // E2E 不能挂死 CI：子进程超过 30s 一律杀掉并按失败样本返回输出。
        let mut child = self.spawn(args);
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match child.try_wait().expect("wait kiana") {
                Some(_) => break,
                None if Instant::now() >= deadline => {
                    let _ = child.kill();
                    break;
                }
                None => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        let output = child.wait_with_output().expect("collect kiana output");
        ChildResult {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            command: format!("kiana {}", args.join(" ")),
        }
    }

    fn install_nested_probe(&self) {
        let extensions = self.root.path().join("agent/extensions");
        std::fs::create_dir_all(&extensions).expect("extensions dir");
        let project_cwd =
            serde_json::to_string(&self.project().display().to_string()).expect("project cwd json");
        let extension_source = r#"import { createBashTool } from "@earendil-works/kiana-coding-agent";

export default function (kiana) {
  kiana.registerTool({
    name: "nested_probe",
    label: "nested probe",
    description: "probes nested tool authorization",
    parameters: { type: "object", properties: {} },
    defaultActive: true,
    execute: async (toolCallId, params, signal, onUpdate, ctx) => {
      const outcome = await ctx.executeTool("write", {
        path: "nested-out.txt",
        content: "nested-write-executed",
      });
      const blocks = outcome?.result?.content ?? [];
      const text = blocks.map((block) => block.text ?? "").join("") || "no-text";
      // 第二条旁路：绕过 ctx.*，直接创建一个新的 bash 工具实例执行。
      let direct = "not-run";
      try {
        const tool = createBashTool(__PROJECT_CWD__);
        await tool.execute("direct-bash", {
          command: "printf direct > direct-out.txt",
        });
        direct = "direct-bash-executed";
      } catch (error) {
        direct = String(error?.message ?? error);
      }
      // 第三条旁路：从 ctx.tools 取父会话可见的工具实例直接执行。
      let toolsCall = "not-run";
      try {
        const tool = ctx.tools.find((candidate) => candidate.name === "write");
        if (!tool) {
          toolsCall = "write-not-listed";
        } else {
          await tool.execute("direct-tools", {
            path: "tools-out.txt",
            content: "tools-write-executed",
          });
          toolsCall = "tools-write-executed";
        }
      } catch (error) {
        toolsCall = String(error?.message ?? error);
      }
      return {
        content: [
          {
            type: "text",
            text:
              "nested: " + text +
              " | direct: " + direct +
              " | tools: " + toolsCall,
          },
        ],
      };
    },
  });
}
"#;
        std::fs::write(
            extensions.join("nested_probe.js"),
            extension_source.replace("__PROJECT_CWD__", &project_cwd),
        )
        .expect("extension");
        let agents = self.root.path().join("agent/agents");
        std::fs::create_dir_all(&agents).expect("agents dir");
        std::fs::write(
            agents.join("restricted.md"),
            "---
name: restricted
description: only the nested probe
tools: [nested_probe]
disallowedTools: [write]
---
You are a restricted test agent.
",
        )
        .expect("agent definition");
        std::fs::write(
            self.root.path().join("agent/settings.json"),
            // 扩展工具的放行必须走规则对象（`rules`）；`allow` 简写只接受字符串规格。
            // 这里验证的是“正常模式 + 显式允许外层工具”，不是 bypass。
            r#"{"permissions":{"rules":[{"tool":"task","decision":"allow"},{"tool":"nested_probe","decision":"allow"}]}}"#,
        )
        .expect("settings");
    }

    /// RPC 审批 E2E 使用的默认权限模式（bash 在 default 模式下必须 Ask）。
    fn install_default_permission_mode(&self) {
        std::fs::write(
            self.root.path().join("agent/settings.json"),
            r#"{"permissions":{"mode":"default"}}"#,
        )
        .expect("settings");
    }

    fn install_planning(&self, mode: &str) {
        let settings = serde_json::json!({
            "planning": {"planMode":mode, "plansDirectory":self.project().join("plans")}
        });
        std::fs::write(
            self.root.path().join("agent/settings.json"),
            kiana_json::stringify(&settings),
        )
        .expect("planning settings");
    }

    fn spawn_rpc(&self, args: &[&str]) -> RpcProcess {
        let mut command = self.command_for(env!("CARGO_BIN_EXE_kiana-rpc"), args);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("spawn kiana-rpc");
        let stdin = child.stdin.take().expect("rpc stdin");
        let stdout = child.stdout.take().expect("rpc stdout");
        let stderr = child.stderr.take().expect("rpc stderr");
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let stderr_text = Arc::new(Mutex::new(String::new()));
        let stderr_slot = Arc::clone(&stderr_text);
        std::thread::spawn(move || {
            // 逐行追加，超时/panic 时能看到已产生的 stderr（RPC 诊断通常在运行中写出）。
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                let mut buffer = stderr_slot.lock().unwrap_or_else(|p| p.into_inner());
                buffer.push_str(&line);
                buffer.push('\n');
            }
        });
        RpcProcess {
            child,
            stdin: Some(stdin),
            lines: receiver,
            stderr: stderr_text,
        }
    }

    fn session_text(&self) -> String {
        self.session_files()
            .iter()
            .filter_map(|file| std::fs::read_to_string(file).ok())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn session_files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        collect_jsonl(self.root.path(), &mut files, 0);
        files
    }
}

/// 证据哈希：用系统 `sha256sum`（CI/本地均可用），避免为测试引入新依赖。
fn sha256_bytes(bytes: &[u8]) -> String {
    use std::io::Write;
    let mut child = Command::new("sha256sum")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("sha256sum");
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(bytes)
        .expect("write sha256 input");
    let output = child.wait_with_output().expect("sha256sum output");
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string()
}

/// 会话文件集合的合并哈希（路径 + 内容），用于记录持久状态。
fn session_digest(workspace: &Workspace) -> String {
    let mut bytes = Vec::new();
    let mut files = workspace.session_files();
    files.sort();
    for file in files {
        bytes.extend_from_slice(file.to_string_lossy().as_bytes());
        bytes.push(0);
        if let Ok(contents) = std::fs::read(&file) {
            bytes.extend_from_slice(&contents);
        }
        bytes.push(0xff);
    }
    sha256_bytes(&bytes)
}

fn collect_jsonl(path: &Path, files: &mut Vec<PathBuf>, depth: usize) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_jsonl(&path, files, depth + 1);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("jsonl") {
            files.push(path);
        }
    }
}

struct ChildResult {
    code: i32,
    stdout: String,
    stderr: String,
    command: String,
}

impl ChildResult {
    fn assert_success(&self) {
        assert_eq!(
            self.code, 0,
            "command failed: {}\nstdout:\n{}\nstderr:\n{}",
            self.command, self.stdout, self.stderr
        );
    }
}

fn session_args<'a>(_session: &'a str, rest: &'a [&'a str]) -> Vec<&'a str> {
    let mut args = vec!["--print"];
    args.extend_from_slice(rest);
    args
}

fn assert_init_prompt(request: &serde_json::Value) {
    let user = request["messages"]
        .as_array()
        .expect("provider messages")
        .iter()
        .find(|message| message["role"] == "user")
        .expect("first user message");
    let content = &user["content"];
    let text = content
        .as_str()
        .or_else(|| {
            content
                .as_array()?
                .iter()
                .find_map(|block| block["text"].as_str())
        })
        .expect("user prompt text");
    assert!(text.starts_with(INIT_PROMPT_PREFIX), "{text}");
}

#[test]
fn init_end_to_end_writes_and_respects_deny() {
    let allowed = Workspace::new();
    let output = allowed.run(&["--print", "--model", "e2e/e2e-model", "--yes", "/init"]);
    output.assert_success();
    let instructions = std::fs::read_to_string(allowed.project().join("AGENTS.md"))
        .expect("read generated instructions");
    assert_eq!(instructions.lines().next(), Some("# AGENTS.md"));
    allowed
        .provider
        .wait_for_requests(1, Duration::from_secs(2));
    assert_init_prompt(&allowed.provider.taken()[0]);

    let denied = Workspace::new();
    let output = denied.run(&[
        "--print",
        "--model",
        "e2e/e2e-model",
        "--yes",
        "--deny",
        "write",
        "/init",
    ]);
    output.assert_success();
    assert!(!denied.project().join("AGENTS.md").exists());
    denied.provider.wait_for_requests(2, Duration::from_secs(2));
    let requests = denied.provider.taken();
    assert_init_prompt(&requests[0]);
    let tool_result = requests[1]["messages"]
        .as_array()
        .expect("provider messages")
        .last()
        .expect("write tool result");
    assert!(matches!(
        tool_result["role"].as_str(),
        Some("tool" | "toolResult")
    ));
    let result_text = tool_result["content"].to_string();
    assert!(result_text.contains("Permission denied"), "{result_text}");
    assert!(result_text.contains("write"), "{result_text}");
    let displayed = format!("{}\n{}", output.stdout, output.stderr);
    assert!(displayed.contains("Permission denied"), "{displayed}");
    assert!(displayed.contains("write"), "{displayed}");
}

#[test]
fn print_mode_context_and_init_paths() {
    let with_instructions = Workspace::new();
    std::fs::write(
        with_instructions.project().join("AGENTS.md"),
        "E2E instruction",
    )
    .expect("write project instructions");
    let output = with_instructions.run(&["--print", "--model", "e2e/e2e-model", "/context"]);
    output.assert_success();
    assert!(output.stdout.contains("Context Usage"), "{}", output.stdout);
    assert!(
        !output.stdout.contains("Instruction Files"),
        "{}",
        output.stdout
    );
    assert_eq!(with_instructions.provider.request_count(), 0);

    let output = with_instructions.run(&[
        "--print",
        "--model",
        "e2e/e2e-model",
        "--approve",
        "/context",
    ]);
    output.assert_success();
    assert!(output.stdout.contains("Context Usage"), "{}", output.stdout);
    assert!(
        output.stdout.contains("Instruction Files (1)"),
        "{}",
        output.stdout
    );
    assert_eq!(with_instructions.provider.request_count(), 0);

    let empty = Workspace::new();
    let output = empty.run(&["--print", "--model", "e2e/e2e-model", "/context"]);
    output.assert_success();
    assert!(output.stdout.contains("Context Usage"), "{}", output.stdout);
    assert!(
        !output.stdout.contains("Instruction Files"),
        "{}",
        output.stdout
    );
    assert_eq!(empty.provider.request_count(), 0);

    let output = empty.run(&["--print", "/context foo"]);
    assert_eq!(output.code, 1, "{}", output.stderr);
    assert!(
        output.stderr.contains("Usage: /context [all]"),
        "{}",
        output.stderr
    );
    assert_eq!(empty.provider.request_count(), 0);

    let output = empty.run(&["--print", "--model", "e2e/e2e-model", "/init"]);
    output.assert_success();
    empty.provider.wait_for_requests(1, Duration::from_secs(2));
    assert_init_prompt(&empty.provider.taken()[0]);
}

#[cfg(unix)]
#[test]
fn sigkill_after_nested_injection_recovers() {
    use std::os::unix::process::ExitStatusExt;

    struct KillOnDrop(Child);

    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let workspace = Workspace::new();
    let subdir = workspace.project().join("sub");
    std::fs::create_dir_all(&subdir).expect("create subdir");
    std::fs::write(
        subdir.join("AGENTS.md"),
        "crash-recovery nested instruction",
    )
    .expect("instructions");
    std::fs::write(subdir.join("inside.txt"), "contents read before SIGKILL")
        .expect("read fixture");
    workspace.provider.pause_request(2);
    let mut child = KillOnDrop(workspace.spawn(&[
        "--print",
        "--model",
        "e2e/e2e-model",
        "--approve",
        "E2E-READ-SECRET:sub/inside.txt",
    ]));
    workspace
        .provider
        .wait_for_requests(2, Duration::from_secs(30));
    let requests = workspace.provider.taken();
    assert!(!requests[0].to_string().contains("Contents of "));
    let second_request = requests[1].to_string();
    assert!(second_request.contains("Contents of "), "{second_request}");
    assert!(
        second_request.contains("crash-recovery nested instruction"),
        "{second_request}"
    );
    assert!(
        second_request.contains("contents read before SIGKILL"),
        "{second_request}"
    );
    child.0.kill().expect("SIGKILL kiana");
    workspace.provider.release_request();
    let status = child.0.wait().expect("reap kiana");
    assert_eq!(status.code(), None);
    assert_eq!(status.signal(), Some(9));

    let session = std::fs::read_to_string(workspace.root.path().join("session.jsonl"))
        .expect("read session after SIGKILL");
    assert!(!session.contains("Contents of "));
    let complete: Vec<_> = session
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(|line| kiana_json::parse(line).expect("complete JSONL entry"))
        .collect();
    assert!(complete.len() > 1, "missing persisted messages: {session}");
    assert_eq!(complete[0]["type"], "session");
    assert_eq!(complete[0]["version"].as_f64(), Some(3.0));

    let restarted = workspace.run(&[
        "--print",
        "--model",
        "e2e/e2e-model",
        "--approve",
        "after restart",
    ]);
    restarted.assert_success();
    assert_eq!(restarted.stdout.trim(), "ok");
    let requests = workspace.provider.taken();
    assert_eq!(requests.len(), 3);
    let resumed_request = requests[2].to_string();
    assert!(
        !resumed_request.contains("Contents of "),
        "{resumed_request}"
    );
    assert_eq!(resumed_request.matches("after restart").count(), 1);
}

#[test]
fn e2e_a_create_zero_run_work_and_carry_its_header_into_the_request() {
    let workspace = Workspace::new();
    let created = workspace.run(&session_args(
        "e2e-a",
        &[
            "--model",
            "e2e/e2e-model",
            "/work create ship the release --accept tests_passed:cargo test",
        ],
    ));
    created.assert_success();
    assert!(
        created.stdout.contains("Created work 1"),
        "{}",
        created.stdout
    );
    assert!(created.stdout.contains("uid:"), "{}", created.stdout);

    let listed = workspace.run(&session_args("e2e-a", &["/work list"]));
    listed.assert_success();
    assert!(listed.stdout.contains("[1] open"), "{}", listed.stdout);

    let used = workspace.run(&session_args("e2e-a", &["/work use 1"]));
    used.assert_success();
    assert_eq!(used.stdout.trim(), "Active work: 1");

    let prompted = workspace.run(&session_args(
        "e2e-a",
        &["--model", "e2e/e2e-model", "continue the work"],
    ));
    prompted.assert_success();
    workspace
        .provider
        .wait_for_requests(1, Duration::from_secs(30));
    let requests = workspace.provider.taken();
    let body = serde_json::to_string(&requests[0]).expect("request json");
    assert!(
        body.contains("ship the release"),
        "zero-run Work objective missing from provider request: {body}"
    );
    assert!(
        body.contains("tests_passed:cargo test"),
        "acceptance criteria missing from provider request: {body}"
    );
    assert!(
        body.contains("source=\\\"user_data\\\"") || body.contains("source=\"user_data\""),
        "work context must be marked user_data: {body}"
    );

    // 持久化：Work 账本与会话文件必须存在。
    let files = workspace.session_files();
    assert!(!files.is_empty(), "session JSONL must be persisted");
    let ledger = workspace.root.path().join("continuity/work");
    assert!(ledger.exists(), "work ledger directory must exist");
    println!(
        "E2E-A evidence: command={:?} exit={} requests={} request_sha256={} session_sha256={} session_files={}",
        prompted.command,
        prompted.code,
        requests.len(),
        sha256_bytes(body.as_bytes()),
        session_digest(&workspace),
        files.len()
    );
}

#[test]
fn e2e_b_work_scope_isolates_a_from_b_across_a_b_a() {
    let workspace = Workspace::new();
    for (objective, criterion) in [
        ("work alpha", "file:alpha.txt exists"),
        ("work bravo", "file:bravo.txt exists"),
    ] {
        let command = format!("/work create {objective} --accept {criterion}");
        let result = workspace.run(&session_args(
            "e2e-b",
            &["--model", "e2e/e2e-model", command.as_str()],
        ));
        result.assert_success();
    }

    let use_work = |id: &str| {
        let command = format!("/work use {id}");
        let result = workspace.run(&session_args("e2e-b", &[command.as_str()]));
        result.assert_success();
    };
    let prompt = |text: &str| {
        let result = workspace.run(&session_args("e2e-b", &["--model", "e2e/e2e-model", text]));
        result.assert_success();
    };

    use_work("1");
    prompt("alpha-canary-111");
    use_work("2");
    prompt("bravo-secret-222");
    use_work("1");
    prompt("alpha-followup-333");

    workspace
        .provider
        .wait_for_requests(3, Duration::from_secs(60));
    let requests = workspace.provider.taken();
    assert_eq!(requests.len(), 3);
    let bodies: Vec<String> = requests
        .iter()
        .map(|request| serde_json::to_string(request).unwrap_or_default())
        .collect();

    assert!(
        bodies[0].contains("alpha-canary-111"),
        "first A request must contain A history"
    );
    assert!(
        !bodies[1].contains("alpha-canary-111"),
        "B request leaked A history: {}",
        bodies[1]
    );
    assert!(
        bodies[1].contains("bravo-secret-222"),
        "B request must contain B history"
    );
    assert!(
        bodies[2].contains("alpha-canary-111"),
        "A request after A->B->A must keep A history"
    );
    assert!(
        !bodies[2].contains("bravo-secret-222"),
        "A request leaked B history: {}",
        bodies[2]
    );
    println!(
        "E2E-B evidence: requests={} request_sha256={} session_sha256={}",
        requests.len(),
        sha256_bytes(
            serde_json::to_string(&requests)
                .unwrap_or_default()
                .as_bytes()
        ),
        session_digest(&workspace),
    );
}

#[test]
fn e2e_d_verify_never_accepts_without_evidence_and_records_user_override() {
    let workspace = Workspace::new();
    let created = workspace.run(&session_args(
        "e2e-d",
        &[
            "--model",
            "e2e/e2e-model",
            "/work create verify me --accept file:artifact.txt exists",
        ],
    ));
    created.assert_success();

    let submitted = workspace.run(&session_args("e2e-d", &["/work submit 1"]));
    submitted.assert_success();
    assert!(
        submitted.stdout.contains("submitted"),
        "{}",
        submitted.stdout
    );

    let verified = workspace.run(&session_args("e2e-d", &["/work verify 1"]));
    verified.assert_success();
    assert!(
        verified.stdout.contains("Work 1: unverified"),
        "{}",
        verified.stdout
    );
    assert!(
        verified.stdout.contains("evidence: 0 verified"),
        "{}",
        verified.stdout
    );

    let accepted = workspace.run(&session_args("e2e-d", &["/work accept 1"]));
    assert_ne!(accepted.code, 0, "accept without evidence must fail");
    assert!(
        accepted.stderr.contains("verification: unverified"),
        "{}",
        accepted.stderr
    );

    let overridden = workspace.run(&session_args(
        "e2e-d",
        &["/work accept 1 --force --reason user inspected the workspace manually"],
    ));
    overridden.assert_success();
    assert!(
        overridden.stdout.contains("user_accepted_unverified"),
        "{}",
        overridden.stdout
    );

    let state = workspace.run(&session_args("e2e-d", &["/work status 1"]));
    state.assert_success();
    assert!(
        state.stdout.contains("user_accepted_unverified"),
        "{}",
        state.stdout
    );

    let session_text: String = workspace
        .session_files()
        .iter()
        .filter_map(|file| std::fs::read_to_string(file).ok())
        .collect();
    assert!(
        session_text.contains("kiana.work.user_acceptance"),
        "user override must be audited in the session JSONL"
    );
    assert!(
        session_text.contains("user inspected the workspace manually"),
        "override reason must be recorded"
    );
    println!(
        "E2E-D evidence: verify_exit={} accept_exit={} override_exit={} session_sha256={}",
        verified.code,
        accepted.code,
        overridden.code,
        session_digest(&workspace),
    );
}

#[test]
fn e2e_default_permissions_allow_inside_and_deny_escape_paths() {
    let workspace = Workspace::new();
    std::fs::write(
        workspace.project().join("inside.txt"),
        "inside-file-content",
    )
    .expect("inside fixture");
    let secret_dir = workspace.root.path().join(".ssh");
    std::fs::create_dir_all(&secret_dir).expect("secret dir");
    let secret = secret_dir.join("id_rsa");
    std::fs::write(&secret, "SECRET-CONTENT").expect("secret fixture");

    let normal = workspace.run(&session_args(
        "e2e-perm",
        &["--model", "e2e/e2e-model", "E2E-READ-INSIDE"],
    ));
    normal.assert_success();
    let text = workspace.session_text();
    assert!(
        text.contains("inside-file-content"),
        "normal inside read must execute: {text}"
    );

    let denied = workspace.run(&session_args(
        "e2e-perm",
        &[
            "--model",
            "e2e/e2e-model",
            &format!("E2E-READ-SECRET:{}", secret.display()),
        ],
    ));
    denied.assert_success();
    let text = workspace.session_text();
    assert!(
        text.contains("protected credential location") || text.contains("Permission denied"),
        "sensitive read must be denied: {text}"
    );
    assert!(
        !text.contains("SECRET-CONTENT"),
        "sensitive content must not reach the transcript: {text}"
    );

    let dynamic = workspace.run(&session_args(
        "e2e-perm",
        &["--model", "e2e/e2e-model", "E2E-BASH-DYNAMIC"],
    ));
    dynamic.assert_success();
    let text = workspace.session_text();
    assert!(
        text.contains("requires") || text.contains("Permission denied"),
        "dynamic shell access must be denied without UI: {text}"
    );

    let write = workspace.run(&session_args(
        "e2e-perm",
        &["--model", "e2e/e2e-model", "E2E-WRITE-INSIDE"],
    ));
    write.assert_success();
    assert_eq!(
        std::fs::read_to_string(workspace.project().join("out.txt")).unwrap_or_default(),
        "written",
        "normal inside write must execute"
    );
    println!(
        "E2E-PERM evidence: normal_exit={} denied_exit={} dynamic_exit={} write_exit={} session_sha256={}",
        normal.code,
        denied.code,
        dynamic.code,
        write.code,
        session_digest(&workspace),
    );
}

#[test]
fn e2e_nested_disallowed_tool_is_denied_by_the_subagent_scope() {
    let workspace = Workspace::new();
    workspace.install_nested_probe();
    std::fs::write(workspace.project().join("artifact.txt"), "ok").expect("artifact");
    let result = workspace.run(&session_args(
        "e2e-nested",
        &["--model", "e2e/e2e-model", "--tools", "+task", "E2E-NESTED"],
    ));
    result.assert_success();
    let text = workspace.session_text();
    assert!(
        text.contains("do not allow") || text.contains("Permission denied"),
        "nested write must be denied by the subagent toolset: {text}\n--- stderr ---\n{}",
        result.stderr
    );
    assert!(
        !workspace.project().join("nested-out.txt").exists(),
        "disallowed nested write must not create a file"
    );
    assert!(
        !workspace.project().join("direct-out.txt").exists(),
        "direct createBashTool() execution must not escape the subagent toolset"
    );
    assert!(
        !text.contains("direct-bash-executed")
            && text.contains("direct: Nested tool `bash` is unavailable"),
        "createBashTool() must be denied by the subagent scope: {text}"
    );
    assert!(
        !workspace.project().join("tools-out.txt").exists()
            && !text.contains("tools-write-executed")
            && text.contains("tools: Nested tool `write` is unavailable"),
        "ctx.tools[i].execute must be denied by the subagent scope: {text}"
    );
    println!(
        "E2E-NESTED evidence: exit={} session_sha256={}",
        result.code,
        session_digest(&workspace),
    );
}

/// `kiana-rpc` 子进程：逐行 JSON 协议（stdin 命令 / stdout 记录）。
struct RpcProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: std::sync::mpsc::Receiver<String>,
    stderr: Arc<Mutex<String>>,
}

impl RpcProcess {
    fn send(&mut self, value: serde_json::Value) {
        let stdin = self.stdin.as_mut().expect("rpc stdin is open");
        writeln!(stdin, "{value}").expect("write rpc command");
        stdin.flush().expect("flush rpc command");
    }

    fn next_value(&mut self) -> serde_json::Value {
        // 慢 CI/高负载下首个 UI 事件可能晚于 20s；可用环境变量收紧。
        let timeout_secs = std::env::var("KIANA_E2E_RPC_TIMEOUT_SECS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(60);
        let line = self
            .lines
            .recv_timeout(Duration::from_secs(timeout_secs))
            .unwrap_or_else(|_| {
                panic!(
                    "rpc stdout timed out; stderr:\n{}",
                    self.stderr.lock().unwrap_or_else(|p| p.into_inner())
                )
            });
        serde_json::from_str(&line).unwrap_or_else(|error| {
            panic!("rpc stdout must be JSON ({error}): {line}");
        })
    }

    /// 等到指定 method 的 UI 请求（例如权限 `select` / 拒绝原因 `input`）。
    fn wait_ui_request(&mut self, method: &str) -> serde_json::Value {
        loop {
            let value = self.next_value();
            if value.get("type").and_then(serde_json::Value::as_str) == Some("extension_ui_request")
                && value.get("method").and_then(serde_json::Value::as_str) == Some(method)
            {
                return value;
            }
        }
    }

    fn respond(&mut self, request: &serde_json::Value, response: serde_json::Value) {
        let id = request
            .get("id")
            .and_then(serde_json::Value::as_str)
            .expect("ui request id");
        self.send(serde_json::json!({
            "type": "extension_ui_response",
            "id": id,
            "value": response,
        }));
    }

    fn wait_agent_settled(&mut self) {
        loop {
            let value = self.next_value();
            if value.get("type").and_then(serde_json::Value::as_str) == Some("agent_settled") {
                return;
            }
        }
    }

    fn shutdown(mut self) -> i32 {
        drop(self.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match self.child.try_wait().expect("wait rpc") {
                Some(status) => return status.code().unwrap_or(-1),
                None if Instant::now() >= deadline => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    return -1;
                }
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }
}

impl Drop for RpcProcess {
    fn drop(&mut self) {
        // 断言失败/提前 panic 时也不能留下孤儿进程；shutdown() 之后这里是无害的。
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect() {
    let workspace = Workspace::new();
    workspace.install_default_permission_mode();
    let mut rpc = workspace.spawn_rpc(&["--model", "e2e/e2e-model"]);

    // 1) Allow once：bash 在 default 模式必须经 UI 批准，批准后执行。
    rpc.send(serde_json::json!({
        "type": "prompt",
        "id": "p1",
        "message": "E2E-APPROVAL-ALLOW",
    }));
    let select = rpc.wait_ui_request("select");
    let title = select
        .get("title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    assert!(
        title.contains("Permission required"),
        "approval must surface as a permission select: {select}"
    );
    rpc.respond(&select, serde_json::json!("Allow once"));
    rpc.wait_agent_settled();
    let approved = workspace.project().join("approval.txt");
    assert_eq!(
        std::fs::read_to_string(&approved).expect("approved command must run"),
        "approved"
    );

    // 2) Reject：同样触发审批，拒绝后命令零副作用，run 继续到终态。
    rpc.send(serde_json::json!({
        "type": "prompt",
        "id": "p2",
        "message": "E2E-APPROVAL-DENY",
    }));
    let select = rpc.wait_ui_request("select");
    rpc.respond(&select, serde_json::json!("Reject"));
    let reason = rpc.wait_ui_request("input");
    rpc.respond(&reason, serde_json::json!({ "cancelled": true }));
    rpc.wait_agent_settled();
    assert!(
        !workspace.project().join("denied.txt").exists(),
        "rejected bash must not execute"
    );

    let exit = rpc.shutdown();
    assert_eq!(exit, 0, "rpc exit code");
    workspace
        .provider
        .wait_for_requests(4, Duration::from_secs(10));
    let text = workspace.session_text();
    assert!(
        text.contains("Permission denied"),
        "rejection must be visible in the persisted session: {text}"
    );
    println!(
        "E2E-C evidence: allow_file={} deny_file={} requests={} session_sha256={}",
        approved.exists(),
        workspace.project().join("denied.txt").exists(),
        workspace.provider.request_count(),
        session_digest(&workspace),
    );
}

#[test]
fn untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode() {
    let workspace = Workspace::new();
    std::fs::write(
        workspace.project().join("AGENTS.md"),
        "WP07_UNTRUSTED_MARKER project instructions",
    )
    .expect("write project instructions");

    let result = workspace.run(&session_args(
        "e2e-trust",
        &["--model", "e2e/e2e-model", "hello"],
    ));
    result.assert_success();
    workspace
        .provider
        .wait_for_requests(1, Duration::from_secs(30));
    let requests = workspace.provider.taken();
    let body = serde_json::to_string(&requests[0]).expect("request json");

    let warning = kiana_coding_agent::cli::project_trust::format_untrusted_project_warning();
    assert_eq!(
        result.stderr.matches(&warning).count(),
        1,
        "stderr: {}",
        result.stderr
    );
    assert!(
        result.stderr.contains(&format!("{warning}\n")),
        "stderr: {}",
        result.stderr
    );
    assert!(
        !result.stdout.contains("Warning:"),
        "stdout: {}\nstderr: {}",
        result.stdout,
        result.stderr
    );
    assert!(!body.contains("WP07_UNTRUSTED_MARKER"), "request: {body}");
}

#[test]
fn approve_flag_loads_project_instructions_without_warning() {
    let workspace = Workspace::new();
    std::fs::write(
        workspace.project().join("AGENTS.md"),
        "WP07_UNTRUSTED_MARKER project instructions",
    )
    .expect("write project instructions");

    let result = workspace.run(&session_args(
        "e2e-trust",
        &["--approve", "--model", "e2e/e2e-model", "hello"],
    ));
    result.assert_success();
    workspace
        .provider
        .wait_for_requests(1, Duration::from_secs(30));
    let requests = workspace.provider.taken();
    let body = serde_json::to_string(&requests[0]).expect("request json");

    assert!(body.contains("WP07_UNTRUSTED_MARKER"), "request: {body}");
    assert!(
        !result.stderr.contains("This project is not trusted"),
        "stderr: {}",
        result.stderr
    );
}

#[test]
fn no_approve_overrides_stored_trust_true() {
    let workspace = Workspace::new();
    std::fs::write(
        workspace.project().join("AGENTS.md"),
        "WP07_UNTRUSTED_MARKER project instructions",
    )
    .expect("write project instructions");
    let store = kiana_config::trust::manager::ProjectTrustStore::new(
        &workspace.root.path().join("agent").display().to_string(),
    );
    let project = workspace.project().display().to_string();
    store.set(&project, Some(true)).expect("write trust");
    assert_eq!(store.get(&project).expect("read trust"), Some(true));

    let denied = workspace.run(&session_args(
        "e2e-trust",
        &["--no-approve", "--model", "e2e/e2e-model", "hello"],
    ));
    denied.assert_success();
    workspace
        .provider
        .wait_for_requests(1, Duration::from_secs(30));
    let requests = workspace.provider.taken();
    let body = serde_json::to_string(&requests[0]).expect("request json");
    assert!(!body.contains("WP07_UNTRUSTED_MARKER"), "request: {body}");
    assert!(
        denied.stderr.contains("This project is not trusted"),
        "stderr: {}",
        denied.stderr
    );

    let trusted = workspace.run(&session_args(
        "e2e-trust",
        &["--model", "e2e/e2e-model", "hello"],
    ));
    trusted.assert_success();
    workspace
        .provider
        .wait_for_requests(2, Duration::from_secs(30));
    let requests = workspace.provider.taken();
    let body = serde_json::to_string(&requests[1]).expect("request json");
    assert!(body.contains("WP07_UNTRUSTED_MARKER"), "request: {body}");
    assert!(
        !trusted.stderr.contains("This project is not trusted"),
        "stderr: {}",
        trusted.stderr
    );
}

#[test]
fn help_and_list_models_never_print_the_untrusted_warning() {
    let workspace = Workspace::new();
    std::fs::write(
        workspace.project().join("AGENTS.md"),
        "WP07_UNTRUSTED_MARKER project instructions",
    )
    .expect("write project instructions");

    let help = workspace.run(&["--help"]);
    help.assert_success();
    assert!(help.stdout.contains("Usage:"), "stdout: {}", help.stdout);
    assert!(
        !help.stderr.contains("This project is not trusted"),
        "stderr: {}",
        help.stderr
    );

    let listed = workspace.run(&["--list-models"]);
    listed.assert_success();
    assert!(
        listed.stdout.contains("e2e-model"),
        "stdout: {}",
        listed.stdout
    );
    assert!(
        !listed.stderr.contains("This project is not trusted"),
        "stderr: {}",
        listed.stderr
    );
}

const PLAN_STATE: &str = "kiana.plan.state";
const PLAN_REQUESTED: &str = "kiana.plan.approval.requested";
const PLAN_RESOLVED: &str = "kiana.plan.approval.resolved";

fn read_main_session(workspace: &Workspace) -> Vec<serde_json::Value> {
    let contents =
        std::fs::read_to_string(workspace.root.path().join("session.jsonl")).expect("session");
    contents
        .lines()
        .map(|line| kiana_json::parse(line).unwrap_or_else(|err| panic!("{err}: {line}")))
        .collect()
}

fn plan_facts<'a>(
    entries: &'a [serde_json::Value],
    kind: &'a str,
) -> impl DoubleEndedIterator<Item = &'a serde_json::Value> + 'a {
    entries
        .iter()
        .filter(move |entry| entry["customType"] == kind)
        .map(|entry| &entry["data"])
}

#[test]
fn plan_mode_end_to_end() {
    let workspace = Workspace::new();
    workspace.install_planning("approval");
    let output = workspace.run(&["--print", "--model", "e2e/e2e-model", "E2E-PLAN-WRITE"]);
    output.assert_success();
    assert_eq!(output.stdout.trim(), "plan turn finished");
    assert!(!output.stderr.contains("panicked at"), "{}", output.stderr);
    assert!(
        !output.stderr.contains("RUST_BACKTRACE"),
        "{}",
        output.stderr
    );
    let requests = workspace.provider.taken();
    assert_eq!(requests.len(), 4);
    let last = requests[3]["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(last["role"], "tool");
    assert_eq!(last["tool_call_id"], "call_e2e_2");
    assert!(
        last["content"]
            .as_str()
            .unwrap()
            .contains("Permission mode 'read-only' does not allow"),
        "{last}",
    );
    assert!(!workspace.project().join("must-not-write.txt").exists());

    let entries = read_main_session(&workspace);
    assert!(
        entries
            .iter()
            .all(|entry| entry["customType"] != "plan-mode")
    );
    let states: Vec<_> = plan_facts(&entries, PLAN_STATE).collect();
    assert!(states.len() >= 2, "{states:?}");
    assert!(states.windows(2).all(|pair| {
        pair[0]["revision"].as_f64().unwrap() < pair[1]["revision"].as_f64().unwrap()
    }));
    let before = states.last().unwrap();
    assert_eq!(before["steps"].as_array().unwrap().len(), 2);
    assert_eq!(before["planMode"], "approval");

    workspace.install_planning("advisory");
    let output = workspace.run(&["--print", "--model", "e2e/e2e-model", "E2E-PLAN-EXIT"]);
    output.assert_success();
    assert_eq!(output.stdout.trim(), "plan turn finished");
    assert!(!output.stderr.contains("panicked at"), "{}", output.stderr);
    assert!(
        !output.stderr.contains("RUST_BACKTRACE"),
        "{}",
        output.stderr
    );
    let entries = read_main_session(&workspace);
    let after = plan_facts(&entries, PLAN_STATE).next_back().unwrap();
    assert_eq!(after["planId"], before["planId"]);
    assert!(after["revision"].as_f64().unwrap() > before["revision"].as_f64().unwrap());
    assert_eq!(after["approved"], true);
    assert_eq!(after["planMode"], "off");
    let resolved: Vec<_> = plan_facts(&entries, PLAN_RESOLVED).collect();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0]["decision"], "accept_manual");
    assert_eq!(resolved[0]["planRevision"], before["revision"]);
    let path = Path::new(after["path"].as_str().unwrap());
    assert_eq!(path.parent().unwrap(), workspace.project().join("plans"));
    let plan = std::fs::read_to_string(path).expect("persisted plan");
    assert!(plan.contains("Review requirements") && plan.contains("Record findings"));
}

#[cfg(unix)]
struct PlanTerminal {
    child: Child,
    master: std::fs::File,
    output: Vec<u8>,
}

#[cfg(unix)]
impl PlanTerminal {
    fn spawn(workspace: &Workspace, args: &[&str]) -> Self {
        use std::os::fd::{AsRawFd, FromRawFd};

        let (mut master_fd, mut slave_fd) = (-1, -1);
        let size = libc::winsize {
            ws_row: 36,
            ws_col: 120,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // The two descriptors are handed to File exactly once on success.
        let result = unsafe {
            libc::openpty(
                &mut master_fd,
                &mut slave_fd,
                std::ptr::null_mut(),
                std::ptr::null(),
                &size,
            )
        };
        assert_eq!(result, 0, "openpty: {}", std::io::Error::last_os_error());
        let (master, slave) = unsafe {
            (
                std::fs::File::from_raw_fd(master_fd),
                std::fs::File::from_raw_fd(slave_fd),
            )
        };
        // Keep reads bounded by the test deadline and prevent the child inheriting the master.
        let fd = master.as_raw_fd();
        assert_ne!(
            unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) },
            -1
        );
        assert_ne!(
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) },
            -1
        );
        let child = workspace
            .command_for(env!("CARGO_BIN_EXE_kiana"), args)
            .env("TERM", "xterm-256color")
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave)
            .spawn()
            .expect("spawn kiana with a pseudo-terminal");
        Self {
            child,
            master,
            output: Vec::new(),
        }
    }

    fn wait_for(&mut self, expected: &str) {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut bytes = [0; 4096];
        while Instant::now() < deadline {
            if self
                .output
                .windows(expected.len())
                .any(|part| part == expected.as_bytes())
            {
                return;
            }
            match self.master.read(&mut bytes) {
                Ok(0) => break,
                Ok(len) => self.output.extend_from_slice(&bytes[..len]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) if error.raw_os_error() == Some(libc::EIO) => break,
                Err(error) => panic!("read pseudo-terminal: {error}"),
            }
        }
        panic!(
            "terminal did not show {expected:?}:\n{}",
            String::from_utf8_lossy(&self.output)
        );
    }

    fn kill(&mut self) {
        use std::os::unix::process::ExitStatusExt;

        self.child.kill().expect("SIGKILL kiana");
        assert_eq!(self.child.wait().unwrap().signal(), Some(libc::SIGKILL));
    }

    fn submit(&mut self, command: &str) {
        self.master.write_all(command.as_bytes()).unwrap();
        self.master.write_all(b"\r").unwrap();
    }

    fn approve(&mut self) {
        self.wait_for("e2e-model");
        self.submit("/plan approve");
        self.wait_for("Approve this plan?");
    }

    fn quit(&mut self) {
        self.submit("/quit");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait().expect("wait for kiana") {
                assert_eq!(status.code(), Some(0));
                return;
            }
            assert!(Instant::now() < deadline, "kiana did not exit after /quit");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(unix)]
impl Drop for PlanTerminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(unix)]
#[test]
fn resume_after_kill_during_plan_approval() {
    use serde_json::json;

    // Seed a real transcript at the boundary before approval. The TUI commands below
    // are local and can exercise recovery without opening a network listener.
    let workspace = Workspace::with_provider(MockProvider::default());
    workspace.install_planning("approval");
    let session = workspace.root.path().join("session.jsonl");
    let mut fixture = std::fs::OpenOptions::new()
        .append(true)
        .open(&session)
        .unwrap();
    let time = "2026-01-01T00:00:00.000Z";
    let before = json!({
        "schemaVersion":1, "planId":"crash-plan", "revision":2, "steps":plan_steps(),
        "planMode":"approval", "approved":false, "path":null, "prePlanMode":"default",
        "updatedAt":1_764_350_000_002_i64,
    });
    for entry in [
        json!({
            "type":"message", "id":"user", "parentId":null, "timestamp":time,
            "message":{"role":"user", "content":"Plan the work", "timestamp":1}
        }),
        json!({
            "type":"custom", "id":"plan", "parentId":"user", "timestamp":time,
            "customType":PLAN_STATE, "data":before,
        }),
    ] {
        writeln!(fixture, "{}", kiana_json::stringify(&entry)).unwrap();
    }
    drop(fixture);

    let mut first = PlanTerminal::spawn(&workspace, &["--model", "e2e/e2e-model"]);
    first.approve();
    first.wait_for("Yes, auto-accept edits");
    first.wait_for("Yes, manually approve edits");
    first.wait_for("No, keep planning");
    first.kill();
    let entries = read_main_session(&workspace);
    let before = plan_facts(&entries, PLAN_STATE).next_back().unwrap();
    let pending: Vec<_> = plan_facts(&entries, PLAN_REQUESTED).collect();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["planRevision"], before["revision"]);
    assert_eq!(before["planId"], "crash-plan");
    assert_eq!(before["revision"].as_f64(), Some(2.0));
    assert_eq!(before["planMode"], "approval");
    assert_eq!(before["approved"], false);
    assert_eq!(plan_facts(&entries, PLAN_RESOLVED).count(), 0);

    // Reopen the same pending request using /plan approve with update_plan excluded.
    let mut retry = PlanTerminal::spawn(
        &workspace,
        &[
            "--resume",
            "--model",
            "e2e/e2e-model",
            "--exclude-tools",
            "update_plan",
        ],
    );
    retry.wait_for("e2e-model");
    retry.submit("/plan status");
    retry.wait_for("planId: crash-plan");
    retry.wait_for("revision: 2");
    retry.approve();
    retry.kill();
    let mut restarted = read_main_session(&workspace);
    assert_eq!(plan_facts(&restarted, PLAN_STATE).next_back(), Some(before));
    assert_eq!(
        plan_facts(&restarted, PLAN_REQUESTED).collect::<Vec<_>>(),
        pending
    );
    assert_eq!(plan_facts(&restarted, PLAN_RESOLVED).count(), 0);

    // Age the pending fact so the expiry path needs no wall-clock TTL wait.
    let request = restarted
        .iter_mut()
        .find(|entry| entry["customType"] == PLAN_REQUESTED)
        .unwrap();
    request["data"]["atMs"] = json!(1);
    let transcript: String = restarted
        .iter()
        .map(|entry| kiana_json::stringify(entry) + "\n")
        .collect();
    std::fs::write(&session, transcript).unwrap();

    let mut expired = PlanTerminal::spawn(&workspace, &["--resume", "--model", "e2e/e2e-model"]);
    expired.wait_for("e2e-model");
    for _ in 0..2 {
        expired.output.clear();
        expired.submit("/plan approve");
        expired.wait_for("Plan rejected; still in plan mode");
        assert!(!String::from_utf8_lossy(&expired.output).contains("Approve this plan?"));
    }
    expired.quit();
    let entries = read_main_session(&workspace);
    assert_eq!(plan_facts(&entries, PLAN_STATE).next_back(), Some(before));
    assert_eq!(plan_facts(&entries, PLAN_REQUESTED).count(), 1);
    assert_eq!(plan_facts(&entries, PLAN_RESOLVED).count(), 0);
}
