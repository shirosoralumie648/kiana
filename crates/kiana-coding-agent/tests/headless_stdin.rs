//! #463 / #475：无头模式 `kiana -p` 的 stdin 读取与拼接契约（真实二进制 + 本地 mock 模型）。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const WAIT: Duration = Duration::from_secs(15);

struct Project(tempfile::TempDir);

impl Project {
    fn new(context_window: u64) -> Self {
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
        project.configure_model("http://127.0.0.1:1/v1", context_window);
        project
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn model(&self, server: &MockServer, context_window: u64) {
        self.configure_model(&format!("{}/v1", server.uri()), context_window);
    }

    fn configure_model(&self, base_url: &str, context_window: u64) {
        fs::write(
            self.root().join("agent/models.json"),
            json!({"providers":{"e2e":{
                "api":"openai-completions", "baseUrl":base_url,
                "apiKey":"mock-key", "models":[{
                    "id":"headless-model", "name":"Headless E2E", "contextWindow":context_window,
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
}

fn completion(delta: Value, finish: &str, input: u64, output: u64) -> ResponseTemplate {
    let chunk = json!({
        "id":"chatcmpl-stdin", "object":"chat.completion.chunk", "created":0,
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

async fn requests(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|request| request.url.path().ends_with("/chat/completions"))
        .map(|request| serde_json::from_slice(&request.body).unwrap())
        .collect()
}

fn binary_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_kiana"))
}

/// 调用方持有 `child.stdin` 写端不关也不写数据，`kiana -p "hi"` 仍须 5 秒内开始回答。
#[tokio::test]
async fn open_stdin_pipe_with_cli_question_starts_within_five_seconds() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(text_reply("done"))
        .mount(&server)
        .await;
    let project = Project::new(32000);
    project.model(&server, 32000);

    let mut child = project
        .command(&["-p", "hi"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let open_stdin = child.stdin.take().unwrap();
    let output = tokio::time::timeout(Duration::from_secs(5), child.wait_with_output())
        .await
        .expect("kiana -p hi must not wait on an open, empty stdin pipe")
        .unwrap();
    drop(open_stdin);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "done");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("stdin"),
        "stderr must mention waiting on stdin: {stderr}"
    );
    let bodies = requests(&server).await;
    assert_eq!(bodies.len(), 1);
    assert!(serde_json::to_string(&bodies[0]).unwrap().contains("hi"));
}

/// Python 和 Node 调用方用没关的 stdin 管道启动 `kiana -p "hi"`，5 秒内拿到回答且 stderr 有提示。
#[cfg(unix)]
#[tokio::test]
async fn python_and_node_callers_with_open_stdin_finish_within_five_seconds() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(text_reply("from-mock"))
        .mount(&server)
        .await;
    let project = Project::new(32000);
    project.model(&server, 32000);

    let base = project
        .command(&[])
        .as_std()
        .get_envs()
        .filter_map(|(key, value)| value.map(|value| (key.to_os_string(), value.to_os_string())))
        .collect::<Vec<_>>();
    let extra_args = project_args(&project);

    for (program, script) in [
        (
            "python3",
            r#"
import json, subprocess, sys
cmd = [sys.argv[1]] + json.loads(sys.argv[2])
p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
try:
    out, err = p.communicate(timeout=5)
except subprocess.TimeoutExpired:
    p.kill()
    print("kiana timed out with open stdin", file=sys.stderr)
    sys.exit(99)
print(json.dumps({"code": p.returncode, "stdout": out, "stderr": err}))
"#,
        ),
        (
            "node",
            r#"
const { spawn } = require('child_process');
const args = [process.argv[1], ...JSON.parse(process.argv[2])];
const child = spawn(args[0], args.slice(1), { stdio: ['pipe', 'pipe', 'pipe'] });
let out = '', err = '';
child.stdout.on('data', (d) => out += d);
child.stderr.on('data', (d) => err += d);
const timer = setTimeout(() => {
  child.kill('SIGKILL');
  console.error('kiana timed out with open stdin');
  process.exit(99);
}, 5000);
child.on('close', (code) => {
  clearTimeout(timer);
  console.log(JSON.stringify({ code, stdout: out, stderr: err }));
});
child.stdin.on('error', () => {});
"#,
        ),
    ] {
        if which(program).is_none() {
            eprintln!("skipping {program}: interpreter not installed");
            continue;
        }
        let args_json = serde_json::to_string(&extra_args).unwrap();
        let flag = if program == "node" { "-e" } else { "-c" };
        let mut command = Command::new(program);
        let output = tokio::time::timeout(
            Duration::from_secs(10),
            command
                .env_clear()
                .envs(base.clone())
                .current_dir(project.root().join("project"))
                .arg(flag)
                .arg(script)
                .arg(binary_path())
                .arg(args_json)
                .output(),
        )
        .await
        .unwrap_or_else(|_| panic!("{program} caller did not finish in 10s"))
        .unwrap();
        assert!(
            output.status.success(),
            "{program} runner failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
            panic!(
                "{program} invalid json ({e}): {:?}",
                String::from_utf8_lossy(&output.stdout)
            )
        });
        assert_eq!(result["code"], 0, "{program} stderr: {}", result["stderr"]);
        assert_eq!(result["stdout"].as_str().unwrap().trim(), "from-mock");
        let stderr = result["stderr"].as_str().unwrap();
        assert!(
            stderr.contains("stdin"),
            "{program} stderr missing hint: {stderr}"
        );
    }
}

#[cfg(unix)]
fn which(program: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

fn project_args(project: &Project) -> Vec<String> {
    vec![
        "-p".into(),
        "hi".into(),
        "--model".into(),
        "e2e/headless-model".into(),
        "--session-dir".into(),
        project
            .root()
            .join("sessions")
            .to_string_lossy()
            .into_owned(),
    ]
}

/// 3 秒内数据分几次慢慢写进管道，必须读到 EOF 再开始，内容完整不中途截断。
#[tokio::test]
async fn slow_chunked_stdin_is_read_to_eof_before_starting() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(text_reply("ok"))
        .mount(&server)
        .await;
    let project = Project::new(32000);
    project.model(&server, 32000);

    let mut command = project.command(&["-p", "summarize"]);
    command.stdin(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let writer = tokio::spawn(async move {
        for chunk in ["part-one\n", "part-two\n", "part-three\n"] {
            stdin.write_all(chunk.as_bytes()).await.unwrap();
            stdin.flush().await.unwrap();
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
        drop(stdin);
    });
    let output = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
        .await
        .expect("slow stdin run timed out")
        .unwrap();
    writer.await.unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let bodies = requests(&server).await;
    assert_eq!(bodies.len(), 1);
    let serialized = serde_json::to_string(&bodies[0]).unwrap();
    for word in ["part-one", "part-two", "part-three", "summarize"] {
        assert!(serialized.contains(word), "missing {word}: {serialized}");
    }
}

/// `--output-format json` 时提示只走 stderr，stdout 仍是合法 JSON。
#[tokio::test]
async fn json_output_stays_valid_with_open_stdin() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(text_reply("json answer"))
        .mount(&server)
        .await;
    let project = Project::new(32000);
    project.model(&server, 32000);

    let mut child = project
        .command(&["-p", "--output-format", "json", "hi"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let open_stdin = child.stdin.take().unwrap();
    let output = tokio::time::timeout(Duration::from_secs(6), child.wait_with_output())
        .await
        .expect("json run waited on stdin")
        .unwrap();
    drop(open_stdin);

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines().filter(|line| !line.trim().is_empty()) {
        let _: Value = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("stdout line is not valid JSON ({e}): {line}"));
    }
    assert!(String::from_utf8_lossy(&output.stderr).contains("stdin"));
}

/// 没给问题、只靠 stdin 时，3 秒后不能擅自开始；stdin 关闭后才开始。
#[tokio::test]
async fn questionless_stdin_waits_past_three_seconds_for_eof() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(text_reply("ok"))
        .mount(&server)
        .await;
    let project = Project::new(32000);
    project.model(&server, 32000);

    let mut command = project.command(&["-p"]);
    command.stdin(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"only from stdin\n").await.unwrap();
    stdin.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert!(
        child.try_wait().unwrap().is_none(),
        "questionless kiana -p must keep waiting for stdin EOF past 3s"
    );
    assert!(requests(&server).await.is_empty());
    drop(stdin);

    let output = tokio::time::timeout(Duration::from_secs(8), child.wait_with_output())
        .await
        .expect("questionless run did not start after stdin closed")
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("stdin"));
    let serialized = serde_json::to_string(&requests(&server).await).unwrap();
    assert!(serialized.contains("only from stdin"));
}
