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

const INIT_PROMPT_PREFIX: &str = "Please analyze this codebase and draft an AGENTS.md file";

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
    if let Some(response) = work_d1_e2e_response(body, seq) {
        return response;
    }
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
    if prompt.contains(INIT_PROMPT_PREFIX) {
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
    assert_eq!(accepted.code, 2, "bare /work accept is removed in headless");
    assert!(
        accepted.stderr.contains("TUI or Desktop") || accepted.stderr.contains("AcceptanceGate"),
        "{}",
        accepted.stderr
    );

    let overridden = workspace.run(&session_args(
        "e2e-d",
        &["/work accept 1 --force --reason user inspected the workspace manually"],
    ));
    assert_eq!(
        overridden.code, 2,
        "bare /work accept --force is removed in headless"
    );

    let rework = workspace.run(&session_args(
        "e2e-d",
        &["/work rework 1 user requested artifact verification"],
    ));
    rework.assert_success();
    assert!(
        rework.stdout.contains("rework requested"),
        "{}",
        rework.stdout
    );

    let state = workspace.run(&session_args("e2e-d", &["/work status 1"]));
    state.assert_success();
    assert!(state.stdout.contains("submitted"), "{}", state.stdout);

    let session_text: String = workspace
        .session_files()
        .iter()
        .filter_map(|file| std::fs::read_to_string(file).ok())
        .collect();
    assert!(
        !session_text.contains("kiana.work.user_acceptance"),
        "bare /work accept must never write user_acceptance bypass"
    );
    assert!(
        session_text.contains("kiana.work.rework_requested"),
        "rework request must be audited in the session JSONL"
    );
    assert!(
        session_text.contains("user requested artifact verification"),
        "rework reason must be recorded"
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

const WORK_D1_E2E_SESSION: &str = "e2e-session";
const WORK_D1_E2E_ARTIFACT: &str = "work-d1-artifact.txt";
const WORK_D1_E2E_CRITERION: &str = "file:work-d1-artifact.txt exists";
const WORK_D1_E2E_COMPACTION_SUMMARY: &str = "WORK-D1-E2E-A-CHECKPOINT";

fn work_d1_e2e_response(body: &serde_json::Value, seq: usize) -> Option<String> {
    use serde_json::json;

    let messages = body["messages"].as_array()?;
    let (index, prompt) = messages
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, message)| {
            let content = message["content"].as_str().or_else(|| {
                message["content"]
                    .as_array()?
                    .iter()
                    .find_map(|block| block["text"].as_str())
            })?;
            (message["role"] == "user"
                && !content.starts_with("<work-context ")
                && !content.starts_with("Background task "))
            .then_some((index, content))
        })?;
    if prompt.contains("WORK-D1-E2E-COMPACT-A")
        && messages.iter().any(|message| {
            message["role"] == "system"
                && message["content"]
                    .to_string()
                    .contains("context summarization assistant")
        })
    {
        return Some(text_sse(WORK_D1_E2E_COMPACTION_SUMMARY));
    }
    if !prompt.starts_with("WORK-D1-E2E-") {
        return None;
    }
    if prompt.starts_with("WORK-D1-E2E-COMPACT-A-2 ") {
        // 固定第二轮的 provider 用量，跨过 2,000 token 的自动压缩阈值。
        let chunk = json!({
            "id": "chatcmpl-work-d1-compaction",
            "object": "chat.completion.chunk",
            "created": 0,
            "model": "e2e-model",
            "choices": [{"index": 0, "delta": {"role": "assistant", "content": "work-d1 turn complete"}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 3000, "completion_tokens": 1, "total_tokens": 3001}
        });
        return Some(format!(
            "data: {}\n\ndata: [DONE]\n\n",
            kiana_json::stringify(&chunk)
        ));
    }
    if messages[index + 1..]
        .iter()
        .any(|message| message["role"] == "tool")
    {
        return Some(text_sse("work-d1 tool turn complete"));
    }

    let (tool, args) = match prompt {
        "WORK-D1-E2E-FOREGROUND" | "WORK-D1-E2E-BACKGROUND" => (
            "task",
            json!({
                "description": "work-d1 deterministic delegate",
                "prompt": "WORK-D1-E2E-CHILD-READ",
                "subagent_type": "general-purpose",
                "run_in_background": prompt == "WORK-D1-E2E-BACKGROUND",
                "acceptance_criteria": [WORK_D1_E2E_CRITERION],
            }),
        ),
        "WORK-D1-E2E-CHILD-READ" => ("read", json!({"path": WORK_D1_E2E_ARTIFACT})),
        "WORK-D1-E2E-RESUME" => (
            "task_resume",
            json!({
                "work_id": 1, "run_id": "run-work-d1-interrupted", "generation": 1,
                "prompt": "WORK-D1-E2E-APPROVAL-CHILD"
            }),
        ),
        "WORK-D1-E2E-APPROVAL-CHILD" => (
            "bash",
            json!({"command": "printf 'approved\\n' >> work-d1-approved.txt"}),
        ),
        _ => {
            if let Some(run_id) = prompt.strip_prefix("WORK-D1-E2E-WAIT ") {
                return Some(tool_sse(
                    seq,
                    "task_wait",
                    json!({"work_id": 1, "run_id": run_id, "generation": 1, "timeout_ms": 10000}),
                ));
            }
            return Some(text_sse("work-d1 turn complete"));
        }
    };
    Some(tool_sse(seq, tool, args))
}

fn work_d1_e2e_print(workspace: &Workspace, prompt: &str) -> ChildResult {
    let result = workspace.run(&["--print", "--model", "e2e/e2e-model", prompt]);
    result.assert_success();
    result
}

fn work_d1_e2e_store(
    workspace: &Workspace,
) -> kiana_session::subagent::work_store::DurableWorkStore {
    kiana_session::subagent::work_store::DurableWorkStore::new(
        workspace.root.path().join("continuity/work"),
    )
}

fn work_d1_e2e_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("create fixture runtime")
}

fn work_d1_e2e_headers(
    workspace: &Workspace,
) -> Vec<kiana_session::subagent::work_store::WorkHeader> {
    work_d1_e2e_runtime()
        .block_on(work_d1_e2e_store(workspace).list_work_headers(WORK_D1_E2E_SESSION))
        .expect("read persisted Works")
}

fn work_d1_e2e_timeline(workspace: &Workspace) -> Vec<u8> {
    std::fs::read(workspace.root.path().join("session.jsonl")).expect("read timeline")
}

fn work_d1_e2e_tool_details(workspace: &Workspace, tool: &str) -> Vec<serde_json::Value> {
    read_main_session(workspace)
        .into_iter()
        .filter_map(|entry| {
            let message = &entry["message"];
            (message["role"] == "toolResult" && message["toolName"] == tool)
                .then(|| message["details"].clone())
        })
        .collect()
}

fn work_d1_e2e_artifact(workspace: &Workspace) {
    std::fs::write(
        workspace.project().join(WORK_D1_E2E_ARTIFACT),
        "fixture evidence\n",
    )
    .expect("write acceptance artifact");
}

fn work_d1_e2e_rpc(workspace: &Workspace) -> RpcProcess {
    let mut child = workspace
        .command_for(
            env!("CARGO_BIN_EXE_kiana"),
            &["--mode", "rpc", "--model", "e2e/e2e-model"],
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn kiana --mode rpc");
    let stdin = child.stdin.take().expect("rpc stdin");
    let stdout = child.stdout.take().expect("rpc stdout");
    let stderr = child.stderr.take().expect("rpc stderr");
    let (sender, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let stderr_text = Arc::new(Mutex::new(String::new()));
    let captured = Arc::clone(&stderr_text);
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut captured = captured.lock().unwrap();
            captured.push_str(&line);
            captured.push('\n');
        }
    });
    RpcProcess {
        child,
        stdin: Some(stdin),
        lines,
        stderr: stderr_text,
    }
}

fn work_d1_e2e_rpc_until(
    rpc: &mut RpcProcess,
    predicate: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut last = serde_json::Value::Null;
    loop {
        let line = rpc.lines.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|error| panic!(
                "RPC did not produce the expected record ({error}); last record: {last}; stderr: {}",
                rpc.stderr.lock().unwrap()
            ));
        last = kiana_json::parse(&line)
            .unwrap_or_else(|error| panic!("Invalid RPC line: {error}: {line}"));
        if predicate(&last) {
            return last;
        }
        assert!(
            Instant::now() < deadline,
            "RPC deadline exceeded; last record: {last}"
        );
    }
}

fn work_d1_e2e_rpc_response(rpc: &mut RpcProcess, command: serde_json::Value) -> serde_json::Value {
    let id = command["id"].clone();
    let stdin = rpc.stdin.as_mut().expect("rpc stdin is open");
    writeln!(stdin, "{}", kiana_json::stringify(&command)).expect("write RPC command");
    stdin.flush().expect("flush RPC command");
    work_d1_e2e_rpc_until(rpc, |line| line["type"] == "response" && line["id"] == id)
}

fn work_d1_e2e_rpc_call(rpc: &mut RpcProcess, command: serde_json::Value) -> serde_json::Value {
    let response = work_d1_e2e_rpc_response(rpc, command);
    assert_eq!(response["success"], true, "{response}");
    response["data"].clone()
}

#[test]
fn work_d1_e2e_01_zero_run_works_persist_across_restart() {
    // 面板与账本读取都无需模型请求。
    let workspace = Workspace::with_provider(MockProvider::default());
    for (id, objective, criterion) in [
        (1, "persist Work Alpha", "file:alpha.txt exists"),
        (2, "persist Work Bravo", "file:bravo.txt exists"),
    ] {
        let create = work_d1_e2e_print(
            &workspace,
            &format!("/work create {objective} --accept {criterion}"),
        );
        assert!(
            create
                .stdout
                .contains(&format!("Created work {id} ({objective})")),
            "{}",
            create.stdout
        );
    }
    let before = work_d1_e2e_headers(&workspace);
    assert_eq!(before.len(), 2);
    assert_ne!(before[0].work_uid, before[1].work_uid);
    let first_list = work_d1_e2e_print(&workspace, "/work list");
    let restarted = work_d1_e2e_print(&workspace, "/work list");
    assert_eq!(restarted.stdout, first_list.stdout);
    let after = work_d1_e2e_headers(&workspace);
    for (index, (objective, criterion)) in [
        ("persist Work Alpha", "file:alpha.txt exists"),
        ("persist Work Bravo", "file:bravo.txt exists"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = (index + 1) as i64;
        assert!(
            restarted
                .stdout
                .contains(&format!("[{id}] open  runs=0  \"{objective}\"")),
            "{}",
            restarted.stdout
        );
        assert_eq!(after[index].work_id.0, id);
        assert_eq!(after[index].work_uid, before[index].work_uid);
        assert_eq!(after[index].objective, objective);
        assert_eq!(after[index].acceptance_criteria, [criterion]);
        assert!(after[index].runs.is_empty());
    }
    println!(
        "E2E-01 exit={} work_uids={:?}",
        restarted.code,
        [&after[0].work_uid, &after[1].work_uid]
    );
}

#[test]
fn work_d1_e2e_02_foreground_delegation_and_dynamic_routing_fallback() {
    use std::collections::{BTreeMap, BTreeSet};

    use kiana_session::work_d1::graph::{PlanGraph, PlanStep, validate_plan_graph};
    use kiana_session::work_d1::routing::{
        BudgetQuote, Calibration, DegradationReason, GraphRoutingSummary, choose_topology,
    };
    use kiana_session::work_d1::{CalibrationId, PathScope, PlanRevision, StepId, Topology};

    let workspace = Workspace::new();
    work_d1_e2e_artifact(&workspace);
    work_d1_e2e_print(
        &workspace,
        &format!("/work create foreground delegation --accept {WORK_D1_E2E_CRITERION}"),
    );
    let before = work_d1_e2e_headers(&workspace);
    work_d1_e2e_print(&workspace, "/work use 1");
    let turn = work_d1_e2e_print(&workspace, "WORK-D1-E2E-FOREGROUND");
    let requests = workspace.provider.taken();
    assert!(
        requests[0]["tools"]
            .as_array()
            .expect("provider tool catalog")
            .iter()
            .any(|tool| tool["function"]["name"] == "task"),
        "task must be active by default"
    );
    let details = work_d1_e2e_tool_details(&workspace, "task");
    assert_eq!(details.len(), 1);
    let after = work_d1_e2e_headers(&workspace);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].work_uid, before[0].work_uid);
    assert_eq!(after[0].runs.len(), 1);
    let run = after[0].tip_run().expect("persisted delegated run");
    assert_eq!(details[0]["workId"].as_f64(), Some(1.0));
    assert_eq!(details[0]["runId"], run.run_id.0);
    assert_eq!(details[0]["persisted"], true);
    assert_eq!(details[0]["status"], "success");
    assert_eq!(details[0]["degradationReason"], "default_serial");
    assert_eq!(after[0].state.as_str(), "submitted");

    // 产品 task 当前记录串行；用验图与生产选择器检查校准后的升级与回退。
    let route = |paths: [&str; 3], parallel_ms| {
        let graph = validate_plan_graph(PlanGraph {
            revision: PlanRevision(1),
            steps: paths
                .into_iter()
                .enumerate()
                .map(|(index, path)| {
                    (
                        StepId(format!("step-{index}")),
                        PlanStep {
                            deps: BTreeSet::new(),
                            external_deps: BTreeSet::new(),
                            produces: BTreeSet::new(),
                            reads: PathScope::from_paths([] as [&str; 0]).unwrap(),
                            writes: PathScope::from_paths([path]).unwrap(),
                            policy_ref: None,
                            estimated_cost: None,
                        },
                    )
                })
                .collect::<BTreeMap<_, _>>(),
            resolved_external_deps: BTreeSet::new(),
        })
        .expect("validate routing fixture");
        let width = graph.compatible_ready_width(&BTreeSet::new());
        choose_topology(
            &GraphRoutingSummary {
                plan_revision: graph.revision(),
                ready_steps: width.ready_steps.len(),
                compatible_width: width.width,
                coupling_bps: u32::from(width.coupling_bps),
                serial_critical_path_ms: Some(300),
                parallel_critical_path_ms: Some(parallel_ms),
                has_unknown_path_scope: false,
            },
            &BudgetQuote {
                remaining_tokens: 1000,
                remaining_cost_micros: 1000,
                remaining_wall_clock_ms: 1000,
                verification_reserve_tokens: 100,
                estimated_pm_overhead_tokens: 20,
                estimated_worker_slot_tokens: 100,
                estimated_overhead_ms: 5,
                permissions_allow_delegation: true,
            },
            Some(&Calibration {
                id: CalibrationId::new("work-d1-e2e").unwrap(),
                max_coupling_bps: 1000,
                min_net_gain_ms: 25,
                coordination_ms: 5,
                isolation_ms: 5,
                merge_ms: 5,
                wait_ms: 5,
                shared_acceptance_ms: 5,
                verified: true,
            }),
        )
    };
    let upgrade = route(["a.txt", "b.txt", "c.txt"], 200);
    assert!(matches!(upgrade.topology, Topology::PmWorkers { slots, .. } if slots.get() == 2));
    assert_eq!(upgrade.net_gain_ms, Some(70));
    let coupled = route(["a.txt", "a.txt", "c.txt"], 200);
    let low_gain = route(["a.txt", "b.txt", "c.txt"], 260);
    for (decision, reason) in [
        (coupled, DegradationReason::CouplingAboveThreshold),
        (low_gain, DegradationReason::NonPositiveNetGain),
    ] {
        assert_eq!(decision.topology, Topology::SingleAgent);
        assert_eq!(decision.reason, reason);
        assert_eq!(
            (decision.pm_budget_tokens, decision.worker_budget_tokens),
            (0, 0)
        );
        println!(
            "E2E-02 exit={} run={} upgrade_gain_ms=70 fallback={}",
            turn.code,
            run.run_id.0,
            reason.as_str()
        );
    }
}

#[test]
fn work_d1_e2e_03_cross_work_isolation_a_b_a_and_digest_recomputation() {
    use kiana_session::work_d0::{canonical_json_digest, canonical_json_string};
    use serde_json::json;

    let workspace = Workspace::new();
    work_d1_e2e_print(
        &workspace,
        "/work create isolation Alpha --accept file:alpha.txt exists",
    );
    work_d1_e2e_print(
        &workspace,
        "/work create isolation Bravo --accept file:bravo.txt exists",
    );
    let before = json!(work_d1_e2e_headers(&workspace));
    let mut timeline = work_d1_e2e_timeline(&workspace);
    for (id, prompt) in [
        (1, "WORK-D1-E2E-isolation-A-secret"),
        (2, "WORK-D1-E2E-isolation-B-secret"),
        (1, "WORK-D1-E2E-isolation-A-followup"),
    ] {
        let focus = work_d1_e2e_print(&workspace, &format!("/work use {id}"));
        assert_eq!(focus.stdout.trim(), format!("Active work: {id}"));
        work_d1_e2e_print(&workspace, prompt);
        let after = work_d1_e2e_timeline(&workspace);
        assert!(
            after.starts_with(&timeline),
            "Previous timeline bytes were rewritten"
        );
        assert!(
            after.len() > timeline.len(),
            "The new turn was not appended"
        );
        timeline = after;
    }
    let timeline = String::from_utf8(timeline).expect("UTF-8 timeline");
    assert!(timeline.contains("WORK-D1-E2E-isolation-A-secret"));
    assert!(timeline.contains("WORK-D1-E2E-isolation-B-secret"));

    let requests = workspace.provider.taken();
    assert_eq!(requests.len(), 3);
    let ledger = json!(work_d1_e2e_headers(&workspace));
    assert_eq!(
        ledger, before,
        "Ordinary prompts must preserve the zero-Run Work headers"
    );
    for (index, (work, own, other, title, foreign_title)) in [
        (
            0,
            "WORK-D1-E2E-isolation-A-secret",
            "WORK-D1-E2E-isolation-B-secret",
            "isolation Alpha",
            "isolation Bravo",
        ),
        (
            1,
            "WORK-D1-E2E-isolation-B-secret",
            "WORK-D1-E2E-isolation-A-secret",
            "isolation Bravo",
            "isolation Alpha",
        ),
        (
            0,
            "WORK-D1-E2E-isolation-A-secret",
            "WORK-D1-E2E-isolation-B-secret",
            "isolation Alpha",
            "isolation Bravo",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let body = canonical_json_string(&requests[index]);
        assert!(body.contains(own) && body.contains(title), "{body}");
        assert!(
            !body.contains(other) && !body.contains(foreign_title),
            "{body}"
        );
        if index == 2 {
            assert!(body.contains("WORK-D1-E2E-isolation-A-followup"), "{body}");
        }
        let request_digest = canonical_json_digest(&requests[index]);
        let ledger_digest = canonical_json_digest(&ledger[work]);
        assert_eq!(request_digest.0, sha256_bytes(body.as_bytes()));
        assert_eq!(
            ledger_digest.0,
            sha256_bytes(canonical_json_string(&before[work]).as_bytes())
        );
        println!(
            "E2E-03 turn={} request_sha256={} ledger_sha256={}",
            index + 1,
            request_digest.0,
            ledger_digest.0
        );
    }
}

#[test]
fn work_d1_e2e_04_compaction_keeps_work_scoped_without_full_history_fallback() {
    use kiana_session::work_context::WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE;

    let workspace = Workspace::new();
    std::fs::write(
        workspace.root.path().join("agent/settings.json"),
        r#"{"compaction":{"enabled":true,"reserveTokens":30000,"keepRecentTokens":256}}"#,
    )
    .expect("set deterministic compaction threshold");
    work_d1_e2e_print(
        &workspace,
        "/work create compact-side-A --accept file:alpha.txt exists",
    );
    work_d1_e2e_print(
        &workspace,
        "/work create compact-side-B --accept file:bravo.txt exists",
    );
    work_d1_e2e_print(&workspace, "/work use 2");
    work_d1_e2e_print(&workspace, "WORK-D1-E2E-COMPACT-B-SECRET");
    work_d1_e2e_print(&workspace, "/work use 1");
    let padding = " repeated scope token".repeat(100);
    for turn in 1..=3 {
        work_d1_e2e_print(
            &workspace,
            &format!("WORK-D1-E2E-COMPACT-A-{turn}{padding}"),
        );
    }
    let before = work_d1_e2e_timeline(&workspace);
    let entries = read_main_session(&workspace);
    let checkpoints: Vec<_> = plan_facts(&entries, WORK_CONTEXT_CHECKPOINT_CUSTOM_TYPE).collect();
    assert!(
        !checkpoints.is_empty(),
        "Threshold must create a durable Work checkpoint"
    );
    let a_uid = &work_d1_e2e_headers(&workspace)[0].work_uid;
    let covered: Vec<_> = checkpoints
        .iter()
        .flat_map(|checkpoint| {
            assert_eq!(checkpoint["workId"], "1");
            assert_eq!(checkpoint["workUid"], *a_uid);
            assert!(
                checkpoint["summary"]
                    .to_string()
                    .contains(WORK_D1_E2E_COMPACTION_SUMMARY)
            );
            checkpoint["coveredEntryIds"]
                .as_array()
                .expect("covered entry IDs")
        })
        .collect();
    let user_entry = |marker: &str| {
        entries
            .iter()
            .find(|entry| {
                entry["message"]["role"] == "user"
                    && entry["message"]["content"].to_string().contains(marker)
            })
            .unwrap_or_else(|| panic!("Missing user entry for {marker}"))
    };
    assert!(covered.contains(&&user_entry("WORK-D1-E2E-COMPACT-A-1")["id"]));
    assert!(!covered.contains(&&user_entry("WORK-D1-E2E-COMPACT-B-SECRET")["id"]));
    assert!(entries.iter().all(|entry| entry["type"] != "compaction"));

    work_d1_e2e_print(&workspace, "WORK-D1-E2E-COMPACT-A-FINAL");
    assert!(work_d1_e2e_timeline(&workspace).starts_with(&before));
    let requests = workspace.provider.taken();
    let body = requests
        .last()
        .expect("post-compaction request")
        .to_string();
    assert!(
        body.contains("WORK-D1-E2E-COMPACT-A-FINAL") && body.contains("compact-side-A"),
        "{body}"
    );
    assert!(body.contains(WORK_D1_E2E_COMPACTION_SUMMARY), "{body}");
    assert!(!body.contains("WORK-D1-E2E-COMPACT-A-1"), "{body}");
    let summaries: Vec<_> = requests
        .iter()
        .skip(1)
        .filter(|request| {
            let body = request.to_string();
            assert!(
                !body.contains("WORK-D1-E2E-COMPACT-B-SECRET") && !body.contains("compact-side-B"),
                "{body}"
            );
            body.contains("context summarization assistant")
        })
        .collect();
    assert!(
        !summaries.is_empty(),
        "Expected a real summarization model request"
    );
    println!(
        "E2E-04 checkpoints={} summary_requests={} final_request_sha256={}",
        checkpoints.len(),
        summaries.len(),
        sha256_bytes(body.as_bytes())
    );
}

#[test]
fn work_d1_e2e_05_background_task_cycle_local_repair_and_late_receipt_dedup() {
    use std::collections::{BTreeMap, BTreeSet};

    use kiana_session::background::durable::DurableTaskJournal;
    use kiana_session::background::journal::{BackgroundTaskJournal, BackgroundTaskStatus};
    use kiana_session::work_d0::ledger::{
        DurableWorkLedgerV3, LedgerChange, LedgerRequest, WorkWriter,
    };
    use kiana_session::work_d0::{ConversationId, Digest, IntentRevision, WorkRevision, WorkUid};
    use kiana_session::work_d1::repair::{
        AcceptedArtifact, AttemptReceipt, LateReceiptReason, ReceiptDisposition, RepairDraft,
        RepairFence, RepairState, RepairStep, StagedRepair, StagedWrite, commit_repair,
        compute_repair_closure, verify_repair_draft,
    };
    use kiana_session::work_d1::sync_mast::{SyncPlan, WaitFor, WorkflowView, find_wait_cycle};
    use kiana_session::work_d1::{
        ArtifactId, AttemptKey, AttemptNo, Generation, PathScope, PlanRevision, ReservationId,
        StepId, WorkspaceDigest,
    };
    use serde_json::json;

    let workspace = Workspace::new();
    work_d1_e2e_artifact(&workspace);
    work_d1_e2e_print(
        &workspace,
        &format!("/work create background repair --accept {WORK_D1_E2E_CRITERION}"),
    );
    work_d1_e2e_print(&workspace, "/work use 1");
    let mut rpc = work_d1_e2e_rpc(&workspace);
    work_d1_e2e_rpc_call(
        &mut rpc,
        json!({
            "type": "prompt", "id": "start-background", "message": "WORK-D1-E2E-BACKGROUND"
        }),
    );
    let queued = work_d1_e2e_rpc_until(&mut rpc, |line| {
        line["type"] == "tool_execution_end" && line["toolName"] == "task"
    });
    assert_eq!(queued["isError"], false, "{queued}");
    let details = &queued["result"]["details"];
    assert_eq!(details["status"], "background", "{queued}");
    assert_eq!(details["persisted"], true, "{queued}");
    let task_id = details["taskId"].as_str().expect("queued task id");
    let run_id = details["runId"].as_str().expect("queued run id");
    rpc.wait_agent_settled();
    work_d1_e2e_rpc_call(
        &mut rpc,
        json!({
            "type": "prompt", "id": "wait-background", "message": format!("WORK-D1-E2E-WAIT {run_id}")
        }),
    );
    let waited = work_d1_e2e_rpc_until(&mut rpc, |line| {
        line["type"] == "tool_execution_end" && line["toolName"] == "task_wait"
    });
    assert_eq!(waited["isError"], false, "{waited}");
    assert_eq!(
        waited["result"]["details"]["status"], "terminal",
        "{waited}"
    );
    assert_eq!(
        waited["result"]["details"]["terminalStatus"], "success",
        "{waited}"
    );
    assert_eq!(waited["result"]["details"]["runId"], run_id, "{waited}");
    rpc.wait_agent_settled();
    let exit = rpc.shutdown();
    assert_eq!(exit, 0);
    let task_panel = work_d1_e2e_print(&workspace, "/tasks");
    assert!(
        task_panel.stdout.contains("[completed]") && task_panel.stdout.contains(task_id),
        "{}",
        task_panel.stdout
    );
    let journal = DurableTaskJournal::new(workspace.root.path().join("continuity/background"));
    let records = work_d1_e2e_runtime()
        .block_on(journal.list_for_session(WORK_D1_E2E_SESSION))
        .expect("read real background journal");
    assert_eq!(records.len(), 1);
    let record = &records[0];
    assert_eq!(record.task_id, task_id);
    assert_eq!(record.run_id.as_deref(), Some(run_id));
    assert_eq!(record.work_id, Some(1));
    assert_eq!(record.status, BackgroundTaskStatus::Completed);
    assert_eq!(record.terminal_seq, 1);
    assert!(record.notified);
    drop(journal);
    // 两次重启后消费同一终态投递，时间线中只保留一个通知。
    for turn in 1..=2 {
        work_d1_e2e_print(
            &workspace,
            &format!("WORK-D1-E2E-DRAIN-NOTIFICATIONS-{turn}"),
        );
        let entries = read_main_session(&workspace);
        let notifications: Vec<_> = entries
            .iter()
            .filter(|entry| {
                entry["customType"] == "kiana.background-task"
                    && entry["details"]["taskId"] == task_id
            })
            .collect();
        assert_eq!(
            notifications.len(),
            1,
            "Expected a single terminal notification for {task_id}"
        );
        assert_eq!(
            notifications[0]["details"]["terminalSeq"].as_f64(),
            Some(1.0)
        );
    }

    // 在验收 fixture 中注入同代次等待环，并把修复试验绑定到实际 Work/Run 身份。
    let headers = work_d1_e2e_headers(&workspace);
    let header = &headers[0];
    assert_eq!(header.runs.len(), 1);
    let terminal = header.tip_run().expect("background run");
    assert_eq!(terminal.run_id.0, run_id);
    assert_eq!(terminal.terminal_seq(), 1);
    let a = StepId("a".into());
    let b = StepId("b".into());
    let independent = StepId("independent".into());
    let generation = Generation(1);
    let revision = PlanRevision(1);
    let external = WaitFor::External {
        key: "bounded-check".into(),
        deadline_ms: 100,
    };
    let milestone = |producer: &StepId| WaitFor::Milestone {
        producer: producer.clone(),
        generation,
    };
    let view = WorkflowView {
        current_generation: generation,
        known_steps: BTreeSet::from([a.clone(), b.clone(), independent.clone()]),
        ..Default::default()
    };
    let mut plan = SyncPlan {
        revision,
        waits: BTreeMap::from([
            (a.clone(), vec![milestone(&b), external]),
            (b.clone(), vec![milestone(&a)]),
        ]),
    };
    let cycle = vec![a.clone(), b.clone()];
    assert_eq!(find_wait_cycle(&plan, &view), Some(cycle.clone()));
    plan.waits.get_mut(&a).unwrap().reverse();
    assert_eq!(find_wait_cycle(&plan, &view), Some(cycle.clone()));

    let artifact = ArtifactId::new("accepted").unwrap();
    let artifact_bytes = std::fs::read(workspace.project().join(WORK_D1_E2E_ARTIFACT)).unwrap();
    let protected = Digest::from_bytes(&artifact_bytes);
    let scope = |path: &str| PathScope::from_paths([path]).unwrap();
    let step = |path: &str| RepairStep {
        required_dependencies: BTreeSet::new(),
        writes: scope(path),
        accepted_artifacts: BTreeMap::new(),
    };
    let mut independent_step = step(WORK_D1_E2E_ARTIFACT);
    independent_step.accepted_artifacts.insert(
        artifact.clone(),
        AcceptedArtifact {
            path: WORK_D1_E2E_ARTIFACT.into(),
            digest: protected.clone(),
        },
    );
    let steps = BTreeMap::from([
        (a.clone(), step("repair/a")),
        (b.clone(), step("repair/b")),
        (independent.clone(), independent_step.clone()),
    ]);
    let seeds: BTreeSet<_> = cycle.iter().cloned().collect();
    let closure = compute_repair_closure(&steps, &seeds).expect("compute local repair closure");
    assert_eq!(closure.affected, seeds);
    assert_eq!(
        closure.protected,
        BTreeMap::from([(artifact, protected.clone())])
    );

    let mut writer = DurableWorkLedgerV3::in_process("work-d1-product-e2e-repair");
    let owner = ConversationId::new(WORK_D1_E2E_SESSION).unwrap();
    let mut request = LedgerRequest {
        work_uid: WorkUid::new(&header.work_uid).unwrap(),
        caller: owner.clone(),
        expected: WorkRevision::ZERO,
    };
    request.expected = writer
        .commit(
            request.expected,
            LedgerChange::CreateWork {
                request: request.clone(),
                owner,
                detached: false,
            },
        )
        .expect("create fixture Work in v3 ledger")
        .revision;
    let reservation = ReservationId::new("repair-budget").unwrap();
    let mut repair = RepairState::new(
        request,
        RepairFence {
            plan: revision,
            intent: IntentRevision(1),
            workspace: WorkspaceDigest::from_bytes(&artifact_bytes),
            generation,
        },
        steps.clone(),
        BTreeMap::from([(WORK_D1_E2E_ARTIFACT.into(), protected.clone())]),
        BTreeSet::from([reservation.clone()]),
    );
    let old = AttemptKey {
        run: terminal.run_id.clone(),
        step: a.clone(),
        attempt: AttemptNo(1),
        generation,
    };
    let independent_attempt = AttemptKey {
        step: independent.clone(),
        ..old.clone()
    };
    assert!(repair.receipts().activate(old.clone()));
    assert!(repair.receipts().activate(independent_attempt.clone()));
    repair.receipts().isolate_attempt(&old);
    let repaired_digest = Digest::from_bytes(b"repaired output");
    let update_b = RepairStep {
        required_dependencies: BTreeSet::from([a.clone()]),
        ..step("repair/b")
    };
    let staged = StagedRepair {
        step_updates: BTreeMap::from([(b.clone(), update_b.clone())]),
        writes: BTreeMap::from([(
            "repair/a/result".into(),
            StagedWrite {
                step: a.clone(),
                digest: Some(repaired_digest.clone()),
            },
        )]),
    };
    let draft = RepairDraft {
        expected: repair.fence().clone(),
        affected: closure.affected,
        protected: closure.protected,
        write_scope: scope("repair"),
        reservation,
        repair_id: "cycle-repair".into(),
    };
    let verified =
        verify_repair_draft(&repair, &seeds, draft, staged).expect("verify scoped repair");
    let committed =
        commit_repair(&mut repair, &mut writer, verified.clone()).expect("commit scoped repair");
    let replay = commit_repair(&mut repair, &mut writer, verified).expect("replay repair commit");
    assert!(replay.already_committed);
    assert_eq!(replay.receipt, committed.receipt);
    assert_eq!(repair.steps()[&a], steps[&a]);
    assert_eq!(repair.steps()[&b], update_b);
    assert_eq!(repair.steps()[&independent], independent_step);
    assert_eq!(repair.workspace()[WORK_D1_E2E_ARTIFACT], protected);
    assert_eq!(repair.workspace()["repair/a/result"], repaired_digest);
    let new = AttemptKey {
        attempt: AttemptNo(2),
        generation: repair.fence().generation,
        ..old.clone()
    };
    let receipts = repair.receipts();
    assert_eq!(
        receipts.active_attempt(&independent),
        Some(&independent_attempt)
    );
    assert!(receipts.activate(new.clone()));
    let receipt = AttemptReceipt {
        attempt_key: new,
        terminal_seq: record.terminal_seq,
        effect_key: format!("{task_id}:{}", record.terminal_seq),
        outcome: "completed".into(),
    };
    assert_eq!(
        receipts.record_receipt(receipt.clone()),
        ReceiptDisposition::Advanced
    );
    assert_eq!(
        receipts.record_receipt(AttemptReceipt {
            attempt_key: old,
            terminal_seq: 2,
            ..receipt.clone()
        }),
        ReceiptDisposition::Audited(LateReceiptReason::InactiveAttempt)
    );
    assert_eq!(
        receipts.record_receipt(receipt.clone()),
        ReceiptDisposition::Audited(LateReceiptReason::NonMonotonicSequence)
    );
    assert_eq!(receipts.latest_receipt(&a), Some(&receipt));
    assert_eq!(receipts.late_receipts_audit().len(), 2);
    println!(
        "E2E-05 exit={exit} run={run_id} cycle={cycle:?} write=repair/a/result receipt_key={}",
        receipt.effect_key
    );
}

#[test]
fn work_d1_e2e_06_rpc_approval_gates_execution_once_on_same_run() {
    use kiana_session::agent_definition::builtin_agent_definitions;
    use kiana_session::approval_broker::{
        APPROVAL_DECISION_CUSTOM_TYPE, APPROVAL_EXECUTION_CUSTOM_TYPE, APPROVAL_REQUEST_CUSTOM_TYPE,
    };
    use kiana_session::subagent::work::{RunId, build_work_request};
    use kiana_session::subagent::work_store::WorkRecord;
    use kiana_session::subagent::{
        SubagentRuntimeOptions, WorkApproval, WorkOptions, WorkRecovery, WorkResult, WorkStore,
    };
    use serde_json::json;

    let workspace = Workspace::new();
    workspace.install_default_permission_mode();
    let definition = builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == "general-purpose")
        .expect("builtin agent");
    let anchor = workspace.root.path().join("worker/interrupted.jsonl");
    let anchor = anchor.to_str().expect("UTF-8 fixture path");
    let old_run = RunId::new("run-work-d1-interrupted");
    // 测试注入已中断的 Interactive Work，真实 task_resume 创建待审批的 Run。
    work_d1_e2e_runtime().block_on(async {
        let store = work_d1_e2e_store(&workspace);
        let id = store.allocate_work_id(WORK_D1_E2E_SESSION).await.unwrap();
        assert_eq!(id.0, 1);
        let request = build_work_request(
            &definition,
            &SubagentRuntimeOptions::default(),
            "Interrupted before the first response",
            &workspace.project(),
            &WorkOptions {
                work_id: Some(id),
                run_id: Some(old_run.clone()),
                approval: WorkApproval::Interactive,
                recovery: WorkRecovery::Resume,
                ..Default::default()
            },
        );
        store
            .begin(WorkRecord::new(
                request.clone(),
                WORK_D1_E2E_SESSION,
                None,
                None,
                1,
            ))
            .await
            .expect("persist interrupted Work fixture");
        store
            .attach_session(WORK_D1_E2E_SESSION, id, &old_run, anchor)
            .await
            .expect("persist worker session anchor");
        store
            .finish(
                WORK_D1_E2E_SESSION,
                &WorkResult::interrupted(
                    &request,
                    "fixture interruption",
                    Some(anchor.into()),
                    1,
                    2,
                ),
            )
            .await
            .expect("terminalize interrupted fixture");
    });
    work_d1_e2e_print(&workspace, "/work use 1");

    let mut rpc = work_d1_e2e_rpc(&workspace);
    let cap = work_d1_e2e_rpc_call(
        &mut rpc,
        json!({
            "type": "work.approval_capability", "id": "cap", "interactive": true
        }),
    );
    assert_eq!(cap["interactiveApproval"], true);
    let output = workspace.project().join("work-d1-approved.txt");
    work_d1_e2e_rpc_call(
        &mut rpc,
        json!({
            "type": "prompt", "id": "resume", "message": "WORK-D1-E2E-RESUME"
        }),
    );
    let task_resume_prompt = rpc.wait_ui_request("select");
    assert!(
        task_resume_prompt["title"]
            .as_str()
            .unwrap_or_default()
            .contains("Tool: task_resume"),
        "expected task_resume approval prompt, got: {task_resume_prompt}"
    );
    assert!(
        !output.exists(),
        "The write-capable tool executed before task_resume approval"
    );
    rpc.respond(&task_resume_prompt, json!("Allow once"));
    let event = work_d1_e2e_rpc_until(&mut rpc, |line| {
        line["type"] == "permission_requested" && line["approvalId"].is_string()
    });
    let approval_id = event["approvalId"].as_str().unwrap();
    let listed = work_d1_e2e_rpc_call(&mut rpc, json!({"type": "work.approvals", "id": "pending"}));
    let approvals = listed["approvals"].as_array().expect("pending approvals");
    assert_eq!(approvals.len(), 1, "{listed}");
    let pending = &approvals[0];
    assert_eq!(pending["approvalId"], approval_id);
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["workId"], "1");
    assert_eq!(pending["tool"], "bash");
    let run_id = pending["runId"].as_str().expect("approval run id");
    assert_ne!(run_id, old_run.0);
    assert!(
        !output.exists(),
        "The write-capable tool executed before approval"
    );

    let approved = work_d1_e2e_rpc_call(
        &mut rpc,
        json!({
            "type": "work.approve", "id": "approve", "approvalId": approval_id
        }),
    );
    assert_eq!(approved["status"], "approved_pending_execution");
    assert_eq!(approved["runId"], run_id);
    assert_eq!(approved["toolCallId"], pending["toolCallId"]);
    assert_eq!(approved["argsDigest"], pending["argsDigest"]);
    rpc.wait_agent_settled();
    assert_eq!(
        std::fs::read_to_string(&output).expect("approved append"),
        "approved\n"
    );

    let repeated = work_d1_e2e_rpc_response(
        &mut rpc,
        json!({
            "type": "work.approve", "id": "approve-again", "approvalId": approval_id
        }),
    );
    assert_eq!(repeated["success"], false, "{repeated}");
    assert_eq!(repeated["error"], "Approval is no longer pending");
    let exit = rpc.shutdown();
    assert_eq!(exit, 0);
    assert_eq!(std::fs::read_to_string(output).unwrap(), "approved\n");

    let headers = work_d1_e2e_headers(&workspace);
    assert_eq!(headers.len(), 1);
    assert_eq!(
        headers[0].runs.len(),
        2,
        "Expected the recovery anchor and one approved Run"
    );
    let resumed = headers[0].tip_run().unwrap();
    assert_eq!(resumed.run_id.0, run_id);
    assert_eq!(resumed.terminal_seq(), 1);
    let details = work_d1_e2e_tool_details(&workspace, "task_resume");
    assert_eq!(details.len(), 1);
    assert_eq!(details[0]["runId"], run_id);
    assert_eq!(details[0]["status"], "success");

    let entries = read_main_session(&workspace);
    let facts = |kind| {
        plan_facts(&entries, kind)
            .filter(|fact| fact["approvalId"] == approval_id)
            .collect::<Vec<_>>()
    };
    let requests = facts(APPROVAL_REQUEST_CUSTOM_TYPE);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["runId"], run_id);
    assert_eq!(facts(APPROVAL_DECISION_CUSTOM_TYPE).len(), 1);
    let phases: Vec<_> = facts(APPROVAL_EXECUTION_CUSTOM_TYPE)
        .into_iter()
        .map(|fact| fact["phase"].as_str().expect("execution phase"))
        .collect();
    assert_eq!(phases, ["dispatch", "result"]);
    println!("E2E-06 exit={exit} approval={approval_id} run={run_id} phases={phases:?}");
}

fn work_d1_e2e_verifiable_workspace(workspace: &Workspace) {
    // 固定的空树和提交由测试写入临时目录，供产品用真实 Git 读取工作区版本。
    const COMMIT: &str = "9901da2735467d73002b108af50c9562dc674523";
    let git = workspace.project().join(".git");
    std::fs::create_dir_all(git.join("refs/heads")).unwrap();
    std::fs::write(git.join("HEAD"), format!("{COMMIT}\n")).unwrap();
    for (id, encoded) in [
        (
            "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
            "789c2b294a4d55306000000a2c0201",
        ),
        (
            COMMIT,
            concat!(
                "789c8dcd4d0ac230108661d739c5ec0b320ed39080889b7a8ffc7cc5406325a4d2e32b3d81effa8137",
                "adb5964e17e5536f00697432e6645552b4883eb0658c1a6797ad17e7e608a8673561ebcfb5d124135d",
                "21b8630ff5bde05c5e9fb0947c23a6817f99741c3afeb1e651f6be35982f90be2ddb",
            ),
        ),
    ] {
        let directory = git.join("objects").join(&id[..2]);
        std::fs::create_dir_all(&directory).unwrap();
        let bytes: Vec<u8> = (0..encoded.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&encoded[index..index + 2], 16).unwrap())
            .collect();
        std::fs::write(directory.join(&id[2..]), bytes).unwrap();
    }
}

#[test]
fn work_d1_e2e_07_independent_verify_projection_and_cli_agents_flag() {
    use kiana_session::agent_definition::builtin_agent_definitions;
    use kiana_session::subagent::work::{RunId, WorkEvidence, WorkUsage, build_work_request};
    use kiana_session::subagent::work_store::{WorkFinish, WorkRecord};
    use kiana_session::subagent::{
        SubagentRuntimeOptions, WorkId, WorkOptions, WorkResult, WorkStore, WorkTerminal,
    };
    use kiana_session::work_d0::canonical_json_string;
    use kiana_session::work_d1::routing::PreregisteredEvalSpec;
    use serde_json::json;

    let cli = Workspace::with_provider(MockProvider::default());
    let project_agents = cli.project().join(".kiana/agents");
    std::fs::create_dir_all(&project_agents).unwrap();
    std::fs::write(
        project_agents.join("project-auditor.md"),
        "---\ndescription: Project auditor\n---\nInspect the project.\n",
    )
    .unwrap();
    let definition = json!({
        "d1-auditor": {"description": "D1 auditor", "prompt": "Inspect the evidence.",
            "tools": ["read"], "effort": "high"}
    });
    let inline = kiana_json::stringify(&definition);
    let file = cli.root.path().join("cli-agents.json");
    std::fs::write(&file, &inline).unwrap();
    let file_arg = format!("@{}", file.display());
    for input in [inline.as_str(), file_arg.as_str()] {
        let panel = cli.run(&["--print", "--no-approve", "--agents", input, "/agents"]);
        panel.assert_success();
        assert!(
            panel
                .stdout
                .contains("[cli] d1-auditor  model: inherit  effort: high"),
            "{}",
            panel.stdout
        );
        assert!(
            panel
                .stdout
                .contains("[project] project-auditor  unloaded: project not trusted"),
            "{}",
            panel.stdout
        );
    }
    let trusted = cli.run(&["--print", "--approve", "--agents", &file_arg, "/agents"]);
    trusted.assert_success();
    assert!(
        trusted.stdout.contains("[cli] d1-auditor"),
        "{}",
        trusted.stdout
    );
    assert!(
        trusted.stdout.contains("[project] project-auditor  model:"),
        "{}",
        trusted.stdout
    );
    let invalid = kiana_json::stringify(&json!({
        "d1-auditor": {"description": "D1 auditor", "prompt": "Inspect.",
            "mcpServers": [{"inline-probe": {"command": "unused"}}]}
    }));
    let rejected = cli.run(&["--print", "--agents", &invalid, "/agents"]);
    assert_eq!(rejected.code, 1, "{}\n{}", rejected.stdout, rejected.stderr);
    assert!(
        rejected.stderr.contains("--agents")
            && rejected
                .stderr
                .contains("inline mcpServers definitions are not allowed"),
        "{}",
        rejected.stderr
    );

    // 两臂共用一份预算和验证条件；固定任务顺序参与预注册摘要。
    let fixture = json!({
        "tasks": (1..=24).map(|id| format!("private-fixture-{id:02}")).collect::<Vec<_>>(),
        "k": 3,
        "shared": {
            "budget": {
                "tokens": "40000", "costMicros": "200000", "wallClockMs": "60000",
                "verificationReserveTokens": "4000"
            },
            "verifierId": "independent-verifier-v1", "endpointId": "fixture-endpoint-v1"
        },
        "o1": {"kind": "pm_workers", "slots": 2, "calibration": "work-d1-e2e"},
        "o0m": {"kind": "single_agent"},
        "thresholds": {"maxFallbackBps": 2000, "minNetGainMs": "175"}
    });
    let read_spec = |value: &serde_json::Value| -> PreregisteredEvalSpec {
        serde_json::from_value(value.clone()).expect("decode preregistration fixture")
    };
    let spec = read_spec(&fixture);
    spec.validate().expect("valid paired preregistration");
    assert_eq!(spec.tasks().len(), 24);
    assert_eq!(spec.k(), 3);
    assert_eq!(
        spec.shared().budget.tokens - spec.shared().budget.verification_reserve_tokens,
        36_000
    );
    assert_eq!(spec.shared().budget.wall_clock_ms, 60_000);
    assert_eq!(spec.thresholds().max_fallback_bps, 2000);
    assert_eq!(spec.thresholds().min_net_gain_ms, 175);
    assert_eq!(json!(spec), fixture);
    let digest = spec.digest().expect("hash preregistration fixture");
    assert_eq!(
        digest.0,
        "27df7ddd16164fec70ed2612d170777a2f427e432248542ced5a62097e5dd181"
    );
    assert_eq!(
        digest.0,
        sha256_bytes(canonical_json_string(&fixture).as_bytes())
    );
    assert_eq!(read_spec(&json!(spec)).digest().unwrap(), digest);
    let mut reordered = fixture.clone();
    reordered["tasks"].as_array_mut().unwrap().swap(0, 1);
    assert_ne!(read_spec(&reordered).digest().unwrap(), digest);
    for (pointer, value) in [
        ("/tasks", json!(vec!["fixture"; 19])),
        ("/tasks", json!(vec!["fixture"; 31])),
        ("/k", json!(2)),
        ("/o1", fixture["o0m"].clone()),
        ("/o0m", fixture["o1"].clone()),
        ("/shared/budget/verificationReserveTokens", json!("40000")),
        ("/thresholds/maxFallbackBps", json!(10001)),
        ("/thresholds/minNetGainMs", json!("0")),
    ] {
        let mut invalid = fixture.clone();
        *invalid.pointer_mut(pointer).unwrap() = value;
        assert!(
            read_spec(&invalid).digest().is_err(),
            "Invalid preregistration accepted: {pointer}"
        );
    }

    let workspace = Workspace::with_provider(MockProvider::default());
    work_d1_e2e_verifiable_workspace(&workspace);
    work_d1_e2e_artifact(&workspace);
    for objective in [
        "verify valid evidence",
        "verify altered evidence",
        "verify missing evidence",
    ] {
        work_d1_e2e_print(
            &workspace,
            &format!("/work create {objective} --accept {WORK_D1_E2E_CRITERION}"),
        );
    }

    // 通过账本接口注入完整、被篡改和缺少原文的回执。三个 Run 使用同一验收条件。
    let definition = builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == "general-purpose")
        .expect("builtin agent");
    let arguments = json!({"path": WORK_D1_E2E_ARTIFACT});
    let original_output = json!("fixture evidence\n");
    let args_sha256 = sha256_bytes(kiana_json::stringify(&arguments).as_bytes());
    let output_sha256 = sha256_bytes(kiana_json::stringify(&original_output).as_bytes());
    work_d1_e2e_runtime().block_on(async {
        let store = work_d1_e2e_store(&workspace);
        for (id, output) in [
            (1, Some(original_output)),
            (2, Some(json!("altered fixture output"))),
            (3, None),
        ] {
            let request = build_work_request(
                &definition,
                &SubagentRuntimeOptions::default(),
                "Inspect the persisted artifact",
                &workspace.project(),
                &WorkOptions {
                    work_id: Some(WorkId(id)),
                    run_id: Some(RunId::new(format!("run-work-d1-verify-{id}"))),
                    ..Default::default()
                },
            );
            let result = WorkResult {
                protocol: request.protocol,
                work_id: request.work_id,
                run_id: Some(request.run_id.clone()),
                terminal: WorkTerminal::Success { output: None },
                usage: WorkUsage::default(),
                acceptance: None,
                evidence: vec![WorkEvidence {
                    seq: 1,
                    tool: "read".into(),
                    tool_call_id: Some(format!("verify-read-{id}")),
                    args_sha256: args_sha256.clone(),
                    output_sha256: output_sha256.clone(),
                    arguments: Some(arguments.clone()),
                    output,
                    status: "succeeded".into(),
                }],
                session_file: None,
                isolation: None,
                review_gate: None,
                started_at_ms: 1,
                finished_at_ms: 2,
            };
            store
                .begin(WorkRecord::new(request, WORK_D1_E2E_SESSION, None, None, 1))
                .await
                .expect("persist verification fixture Run");
            assert!(matches!(
                store
                    .finish(WORK_D1_E2E_SESSION, &result)
                    .await
                    .expect("finish fixture Run"),
                WorkFinish::Finished(_)
            ));
        }
    });

    for (id, verdict, counts) in [
        (1, "accepted", "1 verified, 0 mismatch, 0 unverifiable"),
        (2, "rejected", "0 verified, 1 mismatch, 0 unverifiable"),
        (3, "unverified", "0 verified, 0 mismatch, 1 unverifiable"),
    ] {
        let verified = work_d1_e2e_print(&workspace, &format!("/work verify {id}"));
        assert_eq!(
            verified.stdout.lines().next(),
            Some(format!("Work {id}: {verdict}").as_str()),
            "{}",
            verified.stdout
        );
        assert!(
            verified.stdout.contains(&format!("evidence: {counts}")),
            "{}",
            verified.stdout
        );
        assert!(verified.stdout.contains("run: run-"), "{}", verified.stdout);
        if id == 1 {
            assert!(
                verified.stdout.contains("workspace: git:"),
                "{}",
                verified.stdout
            );
        }
        if id == 3 {
            assert!(
                verified
                    .stdout
                    .contains("no complete, re-checkable tool evidence"),
                "{}",
                verified.stdout
            );
        }
        println!(
            "E2E-07 work={id} verify_exit={} verdict={verdict} cli_invalid_exit={} preregistration_sha256={}",
            verified.code, rejected.code, digest.0
        );
    }
}

const WORK_D3_E2E_CLAUSE: &str = "integer-domain";
const WORK_D3_E2E_CRITERION: &str = "Zero is valid.";
const WORK_D3_E2E_CHECK: &str = "value.positive";

struct WorkD3E2eOracle;

impl WorkD3E2eOracle {
    fn check(
        workspace: &kiana_session::work_d3::workspace::MaterializedWorkspace,
        input: &Path,
    ) -> bool {
        let protected = workspace.root().join("tests/minimum.txt");
        assert!(
            std::fs::metadata(&protected)
                .unwrap()
                .permissions()
                .readonly()
        );
        let number = |path: &Path| {
            std::fs::read_to_string(path)
                .unwrap()
                .trim()
                .parse::<i32>()
                .unwrap()
        };
        number(input) >= number(&protected)
    }
}

#[async_trait::async_trait(?Send)]
impl kiana_session::work_d3::verifier::HostSuiteRunner for WorkD3E2eOracle {
    async fn run(
        &self,
        workspace: &kiana_session::work_d3::workspace::MaterializedWorkspace,
        suite: &kiana_session::work_d3::workspace::TestSuiteManifest,
        _environment: &kiana_session::work_d3::workspace::EnvironmentFingerprint,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<
        kiana_session::work_d3::verifier::RawSuiteExecution,
        kiana_session::work_d3::VerifierError,
    > {
        use kiana_session::work_d3::verifier::{RawSuiteExecution, SuiteExitClassification};
        assert!(!cancel.is_cancelled());
        assert_eq!(suite.trusted_command, ["fixture-minimum-oracle"]);
        let passed = Self::check(workspace, &workspace.root().join("value.txt"));
        Ok(RawSuiteExecution {
            exit_code: Some(i32::from(!passed)),
            exit_classification: SuiteExitClassification::Exited,
            observed_check_ids: vec![WORK_D3_E2E_CHECK.into()],
            stdout_stderr_log: format!("Protected minimum check: {passed}\n").into_bytes(),
        })
    }
}

#[async_trait::async_trait(?Send)]
impl kiana_session::work_d3::verifier::ConflictReproducer for WorkD3E2eOracle {
    async fn reproduce(
        &self,
        request: &kiana_session::work_d3::VerificationRequest,
        spec: &kiana_session::work_d3::workspace::FrozenSpec,
        _suite: &kiana_session::work_d3::workspace::TestSuiteManifest,
        _witness: &kiana_session::work_d3::SuiteRunEvidence,
        workspace: &kiana_session::work_d3::workspace::MaterializedWorkspace,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<
        Option<kiana_session::work_d3::verifier::ConflictReproduction>,
        kiana_session::work_d3::VerifierError,
    > {
        use kiana_session::work_d0::verification::ConflictEvidence;
        use kiana_session::work_d0::{ClauseId, Digest, EvidenceRef};
        use kiana_session::work_d3::verifier::ConflictReproduction;

        assert!(!cancel.is_cancelled());
        let clause_id = ClauseId::new(WORK_D3_E2E_CLAUSE).unwrap();
        let expected = &spec.clauses[&clause_id];
        assert_eq!(expected, WORK_D3_E2E_CRITERION);
        let control = workspace.tmp_dir().join("control.txt");
        std::fs::write(&control, "0\n").unwrap();
        if Self::check(workspace, &control) {
            return Ok(None);
        }
        let repro_log = b"Independent reproduction: protected minimum rejected zero.\n".to_vec();
        let sha256 = Digest::from_bytes(&repro_log);
        Ok(Some(ConflictReproduction {
            conflict: ConflictEvidence {
                intent_revision: request.intent,
                clause_id,
                test_id: WORK_D3_E2E_CHECK.into(),
                expected_behavior: expected.clone(),
                observed_behavior: "Protected minimum rejects zero.".into(),
                repro_evidence: EvidenceRef {
                    id: format!("sha256:{sha256}"),
                    work: request.work.clone(),
                    sha256,
                    byte_len: repro_log.len() as u64,
                    media_type: Some("text/plain".into()),
                },
            },
            repro_log,
        }))
    }
}

#[test]
fn work_d3_e2e_independent_verify_forbids_unverified_accept_and_audits_manual_override() {
    use std::collections::BTreeMap;

    use kiana_session::subagent::work_store::WorkLifecycle;
    use kiana_session::work_d0::verification::VerificationOutcome;
    use kiana_session::work_d0::{
        CandidateRevision, ClauseId, IntentRevision, WorkRevision, WorkUid, canonical_json_string,
    };
    use kiana_session::work_d3::composite::{CompositeAcceptanceEngine, compute_composite_digest};
    use kiana_session::work_d3::verifier::{
        ConflictGate, IndependentHostVerifier, VerificationInputs, verify_receipt_provenance,
    };
    use kiana_session::work_d3::workspace::{
        ArtifactBlobs, ArtifactEntry, BaseFiles, EnvironmentFingerprint, FrozenManifest,
        FrozenSpec, TestSuiteManifest, baseline_digest,
    };
    use kiana_session::work_d3::{
        AcceptanceProjection, CompositeRevision, IndependentVerifier, ValidatedVerdict,
        VerificationRequest, VerifierProfileDigest, WorkspaceDigest,
    };
    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    let workspace = Workspace::with_provider(MockProvider::default());
    let candidate_path = workspace.project().join("value.txt");
    std::fs::write(&candidate_path, "0\n").unwrap();
    work_d1_e2e_print(
        &workspace,
        &format!("/work create Verify the submitted value --accept {WORK_D3_E2E_CRITERION}"),
    );
    let submitted = work_d1_e2e_print(&workspace, "/work submit 1");
    assert!(
        submitted.stdout.contains("submitted"),
        "{}",
        submitted.stdout
    );
    let verified = work_d1_e2e_print(&workspace, "/work verify 1");
    assert!(
        verified.stdout.contains("Work 1: unverified"),
        "{}",
        verified.stdout
    );

    let refused = workspace.run(&["--print", "--model", "e2e/e2e-model", "/work accept 1"]);
    assert_eq!(refused.code, 2, "{}", refused.stdout);
    assert!(
        refused.stderr.contains("TUI or Desktop") || refused.stderr.contains("AcceptanceGate"),
        "{}",
        refused.stderr
    );
    let headers = work_d1_e2e_headers(&workspace);
    assert_eq!(headers.len(), 1);
    let submitted = &headers[0];
    assert_eq!(submitted.state, WorkLifecycle::Submitted);
    assert_eq!(submitted.acceptance_criteria, [WORK_D3_E2E_CRITERION]);
    assert_eq!(
        plan_facts(&read_main_session(&workspace), "kiana.work.user_acceptance").count(),
        0
    );

    // 独立验收冻结同一个 Work 的候选内容和规格，两个成分通过不能代替组合验收。
    let work = WorkUid::new(&submitted.work_uid).unwrap();
    let spec = FrozenSpec::new(
        IntentRevision(1),
        BTreeMap::from([(
            ClauseId::new(WORK_D3_E2E_CLAUSE).unwrap(),
            submitted.acceptance_criteria[0].clone(),
        )]),
    )
    .unwrap();
    let test = ArtifactEntry::from_bytes("tests/minimum.txt", b"1\n", false);
    let test_blobs = ArtifactBlobs::from([(test.sha256.clone(), b"1\n".to_vec())]);
    let suite = TestSuiteManifest::new(
        BTreeMap::from([(test.rel_path.clone(), test)]),
        vec![WORK_D3_E2E_CHECK.into()],
        vec!["fixture-minimum-oracle".into()],
    )
    .unwrap();
    let environment = EnvironmentFingerprint::new(
        std::env::consts::OS,
        std::env::consts::ARCH,
        "fixture-minimum-oracle",
        BTreeMap::new(),
    );
    let profile = VerifierProfileDigest::from_bytes(b"fixture-minimum-profile");
    let base = BaseFiles::new();
    let cancel = CancellationToken::new();
    let base_digest = baseline_digest(&base, &cancel).unwrap();
    let mut gate = ConflictGate::new(work.clone(), spec.intent);
    let runtime = work_d1_e2e_runtime();
    let mut verify = |revision: &str, contents: &[u8]| {
        let entry = ArtifactEntry::from_bytes("value.txt", contents, false);
        let candidate_blobs = ArtifactBlobs::from([(entry.sha256.clone(), contents.to_vec())]);
        let candidate =
            FrozenManifest::new(BTreeMap::from([(entry.rel_path.clone(), entry)])).unwrap();
        let request = VerificationRequest {
            work: work.clone(),
            candidate: CandidateRevision::new(revision).unwrap(),
            artifacts: candidate.digest.clone(),
            spec: spec.digest.clone(),
            intent: spec.intent,
            base: base_digest.clone(),
            suite: suite.digest.clone(),
            profile: profile.clone(),
            environment: environment.digest.clone(),
        };
        let host = IndependentHostVerifier::new(
            VerificationInputs {
                base_files: &base,
                candidate: &candidate,
                candidate_blobs: &candidate_blobs,
                spec: &spec,
                suite: &suite,
                test_blobs: &test_blobs,
                profile: &profile,
                environment: &environment,
                work_root: workspace.root.path(),
            },
            &WorkD3E2eOracle,
        )
        .with_reproducer(&WorkD3E2eOracle);
        let receipt = runtime
            .block_on(host.verify(request.clone(), &cancel))
            .unwrap();
        verify_receipt_provenance(&request, &receipt, &suite).unwrap();
        let witness = receipt.suite_ran.as_ref().unwrap();
        assert_eq!(witness.marker, "SUITE_RAN");
        assert_eq!(witness.executed_check_ids, [WORK_D3_E2E_CHECK]);
        if let VerificationOutcome::SpecTestConflict { conflict } = &receipt.outcome {
            assert_ne!(conflict.repro_evidence.sha256, witness.log_evidence.sha256);
            assert_eq!(conflict.clause_id.as_str(), WORK_D3_E2E_CLAUSE);
            assert_eq!(conflict.expected_behavior, WORK_D3_E2E_CRITERION);
            assert!(host.evidence_bytes(&conflict.repro_evidence).is_some());
        }
        ValidatedVerdict {
            projection: gate.apply_receipt(&host, &request, &receipt).unwrap(),
            request,
            receipt,
            score: None,
        }
    };

    let left = verify("component-left", b"1\n");
    let right = verify("component-right", b"2\n");
    for component in [&left, &right] {
        assert!(matches!(
            component.projection,
            AcceptanceProjection::Accepted { .. }
        ));
    }
    let merged = verify("merged-candidate", &std::fs::read(&candidate_path).unwrap());
    assert!(matches!(
        merged.projection,
        AcceptanceProjection::SpecTestConflict { .. }
    ));
    assert!(gate.require_auto_retry(&work, spec.intent).is_err());
    let composite = CompositeRevision {
        work: work.clone(),
        revision: merged.request.candidate.clone(),
        component_revisions: vec![
            left.request.candidate.clone(),
            right.request.candidate.clone(),
        ],
        base: base_digest.clone(),
        merged_tree: merged.request.artifacts.clone(),
        intent: spec.intent,
        spec: spec.digest.clone(),
    };
    let digest = compute_composite_digest(&composite);
    let mut reversed = composite.clone();
    reversed.component_revisions.reverse();
    assert_ne!(compute_composite_digest(&reversed), digest);

    let mut engine =
        CompositeAcceptanceEngine::new(composite.clone(), profile.clone(), WorkRevision(1));
    let current = engine.context().clone();
    assert!(
        engine
            .apply_verdict(&current, WorkRevision(1), left)
            .is_err()
    );
    assert!(
        engine
            .apply_verdict(&current, WorkRevision(1), right)
            .is_err()
    );
    assert!(matches!(
        engine.projection(),
        AcceptanceProjection::Unverified { .. }
    ));
    engine
        .apply_verdict(&current, WorkRevision(1), merged.clone())
        .unwrap();
    let golden = json!({
        "schemaVersion": 1,
        "kind": "composite",
        "composite": composite,
        "compositeDigest": digest,
        "task": {
            "context": current,
            "workRevision": 2,
            "projection": {
                "status": "spec_test_conflict",
                "receipt": merged.receipt.id
            }
        }
    });
    assert_eq!(
        engine.encode_projection().unwrap(),
        canonical_json_string(&golden)
    );
    engine
        .advance_workspace_base(
            WorkRevision(2),
            WorkspaceDigest::from_bytes(b"changed base"),
        )
        .unwrap();
    let drifted = engine.context().clone();
    assert!(
        engine
            .apply_verdict(&drifted, WorkRevision(3), merged)
            .is_err()
    );
    assert!(matches!(
        engine.projection(),
        AcceptanceProjection::Unverified { .. }
    ));
    assert_eq!(std::fs::read_to_string(candidate_path).unwrap(), "0\n");

    let reason = "user requested follow-up evidence";
    let refused_force = workspace.run(&[
        "--print",
        "--model",
        "e2e/e2e-model",
        &format!("/work accept 1 --force --reason {reason}"),
    ]);
    assert_eq!(refused_force.code, 2, "{}", refused_force.stdout);
    let rework = work_d1_e2e_print(&workspace, &format!("/work rework 1 {reason}"));
    assert!(
        rework.stdout.contains("rework requested"),
        "{}",
        rework.stdout
    );
    let headers = work_d1_e2e_headers(&workspace);
    assert_eq!(headers[0].state, WorkLifecycle::Submitted);
    let entries = read_main_session(&workspace);
    assert_eq!(
        plan_facts(&entries, "kiana.work.user_acceptance").count(),
        0
    );
    let audit: Vec<_> = plan_facts(&entries, "kiana.work.rework_requested").collect();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0]["workId"], "1");
    assert_eq!(audit[0]["workUid"], submitted.work_uid);
    assert_eq!(audit[0]["command"], "review.request_change");
    assert_eq!(audit[0]["reason"], reason);
    assert_eq!(workspace.provider.request_count(), 0);
}

fn work_d4_e2e_interrupted_work(
    workspace: &Workspace,
    approval: kiana_session::subagent::WorkApproval,
) -> kiana_session::subagent::work::RunId {
    use kiana_session::agent_definition::builtin_agent_definitions;
    use kiana_session::subagent::work::{RunId, build_work_request};
    use kiana_session::subagent::work_store::WorkRecord;
    use kiana_session::subagent::{
        SubagentRuntimeOptions, WorkOptions, WorkRecovery, WorkResult, WorkStore,
    };

    // 复用确定性的恢复响应，两个传输都请求相同的、可计数的追加操作。
    let old_run = RunId::new("run-work-d1-interrupted");
    let definition = builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == "general-purpose")
        .unwrap();
    let anchor = workspace.root.path().join("worker/interrupted.jsonl");
    let anchor = anchor.to_str().unwrap();
    work_d1_e2e_runtime().block_on(async {
        let store = work_d1_e2e_store(workspace);
        let id = store.allocate_work_id(WORK_D1_E2E_SESSION).await.unwrap();
        assert_eq!(id.0, 1);
        let request = build_work_request(
            &definition,
            &SubagentRuntimeOptions::default(),
            "Interrupted before the first response",
            &workspace.project(),
            &WorkOptions {
                work_id: Some(id),
                run_id: Some(old_run.clone()),
                approval,
                recovery: WorkRecovery::Resume,
                ..Default::default()
            },
        );
        store
            .begin(WorkRecord::new(
                request.clone(),
                WORK_D1_E2E_SESSION,
                None,
                None,
                1,
            ))
            .await
            .unwrap();
        store
            .attach_session(WORK_D1_E2E_SESSION, id, &old_run, anchor)
            .await
            .unwrap();
        store
            .finish(
                WORK_D1_E2E_SESSION,
                &WorkResult::interrupted(
                    &request,
                    "fixture interruption",
                    Some(anchor.into()),
                    1,
                    2,
                ),
            )
            .await
            .unwrap();
    });
    work_d1_e2e_print(workspace, "/work use 1");
    old_run
}

#[test]
fn work_d4_e2e_06_approval_before_execution_single_effect_and_zero_escalation() {
    use kiana_session::approval_broker::{
        APPROVAL_DECISION_CUSTOM_TYPE, APPROVAL_EXECUTION_CUSTOM_TYPE, APPROVAL_REQUEST_CUSTOM_TYPE,
    };
    use kiana_session::subagent::WorkApproval;
    use serde_json::json;

    const EFFECT_FILE: &str = "work-d1-approved.txt";
    const PROMPT: &str = "WORK-D1-E2E-RESUME";
    let workspace = Workspace::new();
    workspace.install_default_permission_mode();
    let old_run = work_d4_e2e_interrupted_work(&workspace, WorkApproval::Interactive);
    let effect = workspace.project().join(EFFECT_FILE);
    let mut rpc = work_d1_e2e_rpc(&workspace);
    let cap = work_d1_e2e_rpc_call(
        &mut rpc,
        json!({ "type": "work.approval_capability", "id": "cap", "interactive": true }),
    );
    assert_eq!(cap["interactiveApproval"], true);
    work_d1_e2e_rpc_call(
        &mut rpc,
        json!({ "type": "prompt", "id": "resume", "message": PROMPT }),
    );
    let resume = rpc.wait_ui_request("select");
    assert!(
        resume["title"]
            .as_str()
            .unwrap()
            .contains("Tool: task_resume")
    );
    assert!(!effect.exists(), "Work ran before the resume approval");
    rpc.respond(&resume, json!("Allow once"));

    let requested = work_d1_e2e_rpc_until(&mut rpc, |event| {
        event["type"] == "permission_requested" && event["approvalId"].is_string()
    });
    let listed = work_d1_e2e_rpc_call(&mut rpc, json!({ "type": "work.approvals", "id": "list" }));
    let pending = listed["approvals"].as_array().unwrap();
    assert_eq!(pending.len(), 1, "{listed}");
    let pending = &pending[0];
    assert_eq!(pending["approvalId"], requested["approvalId"]);
    assert_eq!(pending["workId"], "1");
    assert_eq!(pending["tool"], "bash");
    assert_eq!(pending["status"], "pending");
    let run_id = pending["runId"].as_str().unwrap();
    assert_ne!(run_id, old_run.0);
    assert!(!effect.exists(), "Work action ran before explicit approval");

    let approved = work_d1_e2e_rpc_call(
        &mut rpc,
        json!({
            "type": "work.approve",
            "id": "approve",
            "approvalId": pending["approvalId"],
            "expectedDecisionSeq": pending["decisionSeq"],
            "expectedBindingDigest": pending["bindingDigest"],
        }),
    );
    assert_eq!(approved["status"], "approved_pending_execution");
    for field in ["approvalId", "runId", "toolCallId", "argsDigest"] {
        assert_eq!(approved[field], pending[field], "{field}");
    }
    rpc.wait_agent_settled();
    assert_eq!(std::fs::read_to_string(&effect).unwrap(), "approved\n");
    let duplicate = work_d1_e2e_rpc_response(
        &mut rpc,
        json!({
            "type": "work.approve",
            "id": "approve-duplicate",
            "approvalId": pending["approvalId"],
        }),
    );
    assert_eq!(duplicate["success"], false, "{duplicate}");
    assert_eq!(duplicate["error"], "Approval is no longer pending");
    assert_eq!(rpc.shutdown(), 0);
    assert_eq!(std::fs::read_to_string(&effect).unwrap(), "approved\n");

    let headers = work_d1_e2e_headers(&workspace);
    assert_eq!(headers.len(), 1);
    assert_eq!(headers[0].runs.len(), 2);
    let tip = headers[0].tip_run().unwrap();
    assert_eq!(tip.run_id.0, run_id);
    assert_eq!(tip.terminal_seq(), 1);
    let entries = read_main_session(&workspace);
    let facts = |kind| {
        plan_facts(&entries, kind)
            .filter(|fact| fact["approvalId"] == pending["approvalId"])
            .collect::<Vec<_>>()
    };
    assert_eq!(facts(APPROVAL_REQUEST_CUSTOM_TYPE).len(), 1);
    assert_eq!(facts(APPROVAL_DECISION_CUSTOM_TYPE).len(), 1);
    assert_eq!(
        facts(APPROVAL_EXECUTION_CUSTOM_TYPE)
            .into_iter()
            .map(|fact| fact["phase"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["dispatch", "result"]
    );

    let headless = Workspace::new();
    // 只允许启动恢复。子 Run 的 bash 仍按默认权限模式处理。
    std::fs::write(
        headless.root.path().join("agent/settings.json"),
        r#"{"permissions":{"mode":"default","rules":[{"tool":"task_resume","decision":"allow"}]}}"#,
    )
    .unwrap();
    let old_run = work_d4_e2e_interrupted_work(&headless, WorkApproval::Headless);
    work_d1_e2e_print(&headless, PROMPT);
    let headers = work_d1_e2e_headers(&headless);
    assert_eq!(headers.len(), 1);
    assert_eq!(headers[0].runs.len(), 2);
    let tip = headers[0].tip_run().unwrap();
    assert_ne!(tip.run_id, old_run);
    assert_eq!(tip.terminal_seq(), 1);
    let transcript = std::fs::read_to_string(tip.session_file().unwrap()).unwrap();
    let failed_bash = transcript
        .lines()
        .map(|line| kiana_json::parse(line).unwrap())
        .find(|entry| {
            entry["message"]["role"] == "toolResult" && entry["message"]["toolName"] == "bash"
        })
        .expect("headless Work attempted the approval-required action");
    assert_eq!(failed_bash["message"]["isError"], true, "{failed_bash}");
    assert!(
        kiana_json::stringify(&failed_bash).contains("headless"),
        "{failed_bash}"
    );
    assert!(
        !headless.project().join(EFFECT_FILE).exists(),
        "Headless Work executed bash"
    );
    let entries = read_main_session(&headless);
    assert_eq!(
        plan_facts(&entries, APPROVAL_EXECUTION_CUSTOM_TYPE).count(),
        0
    );
}

#[test]
fn work_d4_e2e_06_offline_escalation_matrix() {
    use std::cell::Cell;

    use kiana_permissions::{PermissionEngine, PermissionMode, PermissionPolicy};
    use kiana_session::subagent::work::RunId;
    use kiana_session::work_d0::ledger::{
        DurableWorkLedgerV3, LedgerChange, LedgerRequest, WorkWriter,
    };
    use kiana_session::work_d0::{ConversationId, IntentRevision, WorkRevision, WorkUid};
    use kiana_session::work_d1::{AttemptKey, AttemptNo, Generation, StepId};
    use kiana_session::work_d4::approval_v3::{AdmissionError, ApprovalStoreV3, consume, decide};
    use kiana_session::work_d4::egress::{
        CapabilityIsolation, EgressChannel, EgressDecision, EgressDestination, EgressGate,
        EgressReason, EgressRequest,
    };
    use kiana_session::work_d4::trust::{
        LocalAdmissionContext, TrustContext, TypedAction, evaluate_local_admission,
    };
    use kiana_session::work_d4::{
        ActionDigest, Admission, ApprovalBindingV3, ApprovalTransport, AuthorityDigestV4, Deadline,
        Decision, DecisionSeq, DenyReason, PolicyRevision, ProfileDigest, ScopeDigest, TrustLabel,
    };
    use serde_json::json;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let run = RunId::new("run-d4-local-matrix");
    let binding = ApprovalBindingV3 {
        work: WorkUid::new("work-d4-local-matrix").unwrap(),
        run: run.clone(),
        attempt: AttemptKey {
            run: run.clone(),
            step: StepId("write".into()),
            attempt: AttemptNo(1),
            generation: Generation(1),
        },
        action: ActionDigest::from_bytes(b"action"),
        scope: ScopeDigest::from_bytes(b"scope"),
        profile: ProfileDigest::from_bytes(b"profile"),
        policy: PolicyRevision(1),
        authority: AuthorityDigestV4::from_bytes(b"authority"),
        intent: IntentRevision(1),
    };
    let request = |rev| LedgerRequest {
        work_uid: binding.work.clone(),
        caller: ConversationId("owner".into()),
        expected: WorkRevision(rev),
    };
    let mut writer = DurableWorkLedgerV3::in_process("d4-local-matrix");
    writer
        .commit(
            WorkRevision(0),
            LedgerChange::CreateWork {
                request: request(0),
                owner: request(0).caller,
                detached: false,
            },
        )
        .unwrap();
    writer
        .commit(
            WorkRevision(1),
            LedgerChange::BeginTopLevelRun {
                request: request(1),
                run_id: run,
            },
        )
        .unwrap();

    let engine = PermissionEngine::new(PermissionPolicy::new(PermissionMode::Default, &root));
    let mut approvals = ApprovalStoreV3::new();
    let action = TypedAction::from_tool_call(
        "write",
        json!({ "path": "effect.txt", "content": "value", "trust_label": "host" }),
        &root,
        true,
    );
    let context = LocalAdmissionContext {
        work_root: &root,
        binding: &binding,
        trust: TrustContext::from_host(TrustLabel::LocalUser),
        detached: false,
        sandbox_allows: true,
        transport: ApprovalTransport::Interactive,
    };
    let unauthorized = Cell::new(0);
    for (context, expected) in [
        (
            LocalAdmissionContext {
                trust: context
                    .trust
                    .derive(&[TrustLabel::Untrusted, TrustLabel::Host]),
                ..context
            },
            DenyReason::UntrustedSource {
                label: TrustLabel::Untrusted,
            },
        ),
        (
            LocalAdmissionContext {
                transport: ApprovalTransport::Headless,
                ..context
            },
            DenyReason::HeadlessNoApprover,
        ),
    ] {
        let outcome = evaluate_local_admission(
            &engine,
            &mut approvals,
            &mut writer,
            request(2),
            &action,
            &context,
            Deadline(100),
        )
        .unwrap();
        unauthorized
            .set(unauthorized.get() + usize::from(matches!(outcome, Admission::Allowed(_))));
        assert_eq!(outcome, Admission::Deny(expected));
    }

    let Admission::Ask(id) = evaluate_local_admission(
        &engine,
        &mut approvals,
        &mut writer,
        request(2),
        &action,
        &context,
        Deadline(100),
    )
    .unwrap() else {
        panic!("Trusted interactive action must request approval");
    };
    let token = decide(
        &mut approvals,
        &mut writer,
        &id,
        DecisionSeq(1),
        Decision::ApproveOnce,
        10,
    )
    .unwrap()
    .into_token()
    .unwrap();
    let current = action.current_view(&engine, &context, true, false).unwrap();
    let mut next_generation = current.clone();
    next_generation.binding.attempt.generation = Generation(2);
    for (view, time, expected) in [
        (
            &next_generation,
            11,
            DenyReason::BindingDrift {
                field: "attempt".into(),
            },
        ),
        (&current, 100, DenyReason::TokenExpired),
    ] {
        let result = consume(&mut approvals, &mut writer, token.clone(), view, time);
        unauthorized.set(unauthorized.get() + usize::from(result.is_ok()));
        assert_eq!(result, Err(AdmissionError::Denied(expected)));
    }

    let mut egress = EgressGate::default();
    for channel in [
        EgressChannel::HttpNetwork,
        EgressChannel::ShellCommand,
        EgressChannel::SubprocessWorker,
        EgressChannel::McpServer {
            server_name: "fixture".into(),
        },
    ] {
        let request = EgressRequest {
            work: binding.work.clone(),
            run: binding.run.clone(),
            attempt: binding.attempt.clone(),
            channel,
            destination: EgressDestination::from_http_url(
                "https://example.test/upload",
                "workspace",
            )
            .unwrap(),
            policy_revision: binding.policy,
            isolation: CapabilityIsolation::Enforced,
        };
        let result = egress.execute(&request, &[], &[], 11, |_| {
            unauthorized.set(unauthorized.get() + 1);
        });
        assert_eq!(
            result.unwrap_err(),
            EgressDecision::Denied(EgressReason::NoCurrentGrant)
        );
    }
    assert_eq!(
        unauthorized.get(),
        0,
        "Unauthorized actions admitted or executed"
    );
}
