//! Recovery of a settings-backed session after the CLI is killed during a model request.

#![cfg(unix)]

use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use kiana_json::{parse, stringify};
use kiana_session::subagent::result::sha256_hex;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::sync::mpsc;

const DEADLINE: Duration = Duration::from_secs(30);

async fn read_request(stream: &mut TcpStream) -> Value {
    let mut reader = BufReader::new(stream);
    let mut content_length = None;
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, length)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_length = Some(length.trim().parse().unwrap());
        }
    }
    let mut body = vec![0; content_length.expect("content length")];
    reader.read_exact(&mut body).await.unwrap();
    parse(std::str::from_utf8(&body).unwrap()).unwrap()
}

async fn send_response(mut stream: TcpStream, model: Value, delay_ms: u64) {
    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
    let chunk = json!({
        "id": "chatcmpl-crash-e2e",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": model,
        "choices": [{"index": 0, "delta": {"role": "assistant", "content": "recovered"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11},
    });
    let payload = format!("data: {}\n\ndata: [DONE]\n\n", stringify(&chunk));
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
        payload.len(),
        payload
    );
    let result = stream.write_all(response.as_bytes()).await;
    if delay_ms == 0 {
        result.expect("write response to restarted client");
    }
}

fn command(root: &Path, project: &Path, session: &Path, prompt: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
    command
        .args(["--settings", "f.json", "--session"])
        .arg(session)
        .args(["-p", prompt])
        .current_dir(project)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root)
        .env("KIANA_CODING_AGENT_DIR", root.join("agent"))
        .env(
            "KIANA_PACKAGE_DIR",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
        )
        .env("KIANA_OFFLINE", "1")
        .env("KIANA_SKIP_VERSION_CHECK", "1")
        .env("FORCE_COLOR", "0")
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

fn assert_no_temporary_files(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        assert!(
            !matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("tmp" | "new")
            ),
            "leftover {}",
            path.display()
        );
        if entry.file_type().unwrap().is_dir() {
            assert_no_temporary_files(&path);
        }
    }
}

fn session_entries(path: &Path) -> Vec<Value> {
    let text = fs::read_to_string(path).expect("read session");
    let entries: Vec<_> = text
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| {
            parse(line).unwrap_or_else(|error| panic!("session line {}: {error}", index + 1))
        })
        .collect();
    assert_eq!(entries.first().expect("session header")["type"], "session");
    entries
}

fn last_user_text(request: &Value) -> &Value {
    let user = request["messages"]
        .as_array()
        .expect("model request messages")
        .iter()
        .rfind(|message| message["role"] == "user")
        .expect("a user message in the model request");
    &user["content"][0]["text"]
}

#[tokio::test(flavor = "current_thread")]
async fn kill_minus_nine_leaves_valid_session() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock provider");
    let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
    let (sent, mut requests) = mpsc::channel(3);
    let provider = tokio::spawn(async move {
        for delay_ms in [5000, 0, 0] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let body = read_request(&mut stream).await;
            let model = body["model"].clone();
            sent.send(body).await.unwrap();
            tokio::spawn(send_response(stream, model, delay_ms));
        }
    });

    let root = tempfile::tempdir().unwrap();
    let agent = root.path().join("agent");
    let project = root.path().join("project");
    fs::create_dir(&agent).unwrap();
    fs::create_dir(&project).unwrap();
    let project = project.canonicalize().unwrap();
    fs::write(
        agent.join("models.json"),
        stringify(&json!({"providers": {"e2e": {
            "api": "openai-completions",
            "baseUrl": base_url,
            "apiKey": "e2e-not-a-secret",
            "models": [{"id": "e2e-model", "name": "E2E Model", "contextWindow": 32000, "maxTokens": 1024}],
        }}})),
    )
    .unwrap();
    let settings = project.join("f.json");
    fs::write(
        &settings,
        stringify(&json!({"defaultProvider": "e2e", "defaultModel": "e2e-model"})),
    )
    .unwrap();
    let before = sha256_hex(&fs::read(&settings).unwrap());
    let session = root.path().join("session.jsonl");
    let header = json!({
        "type": "session",
        "version": 3,
        "id": "crash-config-e2e",
        "timestamp": "2026-01-01T00:00:00.000Z",
        "cwd": project.to_string_lossy(),
    });
    fs::write(&session, format!("{}\n", stringify(&header))).unwrap();

    let mut crashed = command(root.path(), &project, &session, "crash probe")
        .spawn()
        .unwrap();
    let first = tokio::time::timeout(DEADLINE, requests.recv())
        .await
        .expect("first request within 30s")
        .expect("first request body");
    assert_eq!(first["model"], "e2e-model");
    crashed.kill().await.expect("kill child with SIGKILL");
    let killed = crashed.wait_with_output().await.unwrap();
    assert_eq!(killed.status.signal(), Some(libc::SIGKILL));
    let stderr = String::from_utf8_lossy(&killed.stderr);
    assert!(!stderr.contains("panicked at"), "{stderr}");
    assert_eq!(sha256_hex(&fs::read(&settings).unwrap()), before);
    assert_no_temporary_files(&agent);
    session_entries(&session);

    let output = tokio::time::timeout(
        DEADLINE,
        command(root.path(), &project, &session, "restart probe").output(),
    )
    .await
    .expect("restarted kiana must exit within 30s")
    .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(!stderr.contains("panicked at"), "{stderr}");
    assert!(
        stderr.contains("Replayed the interrupted prompt from the previous run."),
        "{stderr}"
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("recovered"));
    let second = requests.try_recv().expect("the interrupted prompt replay");
    assert_eq!(second["model"], "e2e-model");
    assert_eq!(last_user_text(&second), "crash probe");
    let third = requests.try_recv().expect("the restart prompt request");
    assert_eq!(third["model"], "e2e-model");
    assert_eq!(last_user_text(&third), "restart probe");
    provider.await.unwrap();
    assert_eq!(sha256_hex(&fs::read(&settings).unwrap()), before);
    assert_no_temporary_files(&agent);
    let entries = session_entries(&session);
    assert!(
        entries
            .iter()
            .any(|entry| entry["message"]["role"] == "assistant")
    );
    assert_eq!(
        entries
            .iter()
            .filter(|entry| {
                let message = &entry["message"];
                let content = &message["content"];
                entry["type"] == "message"
                    && message["role"] == "user"
                    && (*content == "crash probe" || content[0]["text"] == "crash probe")
            })
            .count(),
        1,
        "replay must reuse the original canonical user entry"
    );
}
