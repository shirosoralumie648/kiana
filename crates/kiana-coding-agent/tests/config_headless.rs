//! Headless permission enforcement against a scripted OpenAI-compatible provider.

use std::fs;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use kiana_json::{parse, stringify};
use serde_json::{Value, json};
use tokio::process::Command;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn write_json(path: &Path, value: &Value) {
    fs::write(path, stringify(value)).expect("write JSON fixture");
}

fn response_for(request: &Request) -> ResponseTemplate {
    let body = parse(std::str::from_utf8(&request.body).unwrap()).unwrap();
    let last = body["messages"].as_array().unwrap().last().unwrap();
    let (delta, finish_reason) = if last["role"] == "user" {
        (
            json!({"role": "assistant", "tool_calls": [{
                "index": 0,
                "id": "headless-bash",
                "type": "function",
                "function": {
                    "name": "bash",
                    "arguments": stringify(&json!({"command": "touch forbidden-marker"})),
                },
            }]}),
            "tool_calls",
        )
    } else {
        (json!({"role": "assistant", "content": "done"}), "stop")
    };
    let chunk = json!({
        "id": "chatcmpl-headless-e2e",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": "e2e-model",
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish_reason}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 1, "total_tokens": 11},
    });
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {}\n\ndata: [DONE]\n\n", stringify(&chunk)),
        "text/event-stream",
    )
}

async fn run_headless_bash_probe() {
    let root = tempfile::tempdir().unwrap();
    let agent = root.path().join("agent");
    let project = root.path().join("project");
    fs::create_dir(&agent).unwrap();
    fs::create_dir(&project).unwrap();
    let project = project.canonicalize().unwrap();

    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(response_for)
        .mount(&provider)
        .await;
    write_json(
        &agent.join("models.json"),
        &json!({"providers": {"e2e": {
            "api": "openai-completions",
            "baseUrl": format!("{}/v1", provider.uri()),
            "apiKey": "e2e-not-a-secret",
            "models": [{"id": "e2e-model", "name": "E2E Model", "contextWindow": 32000, "maxTokens": 1024}],
        }}}),
    );
    write_json(
        &agent.join("settings.json"),
        &json!({"permissions": {"rules": [{"tool": "bash", "decision": "deny", "reason": "e2e deny"}]}}),
    );
    let session = root.path().join("session.jsonl");
    let header = json!({
        "type": "session",
        "version": 3,
        "id": "headless-config-e2e",
        "timestamp": "2026-01-01T00:00:00.000Z",
        "cwd": project.to_string_lossy(),
    });
    fs::write(&session, format!("{}\n", stringify(&header))).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
    command
        .arg("--session")
        .arg(&session)
        .args([
            "--model",
            "e2e/e2e-model",
            "-p",
            "Attempt the bash tool probe",
        ])
        .current_dir(&project)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root.path())
        .env("KIANA_CODING_AGENT_DIR", &agent)
        .env(
            "KIANA_PACKAGE_DIR",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
        )
        .env("KIANA_OFFLINE", "1")
        .env("KIANA_SKIP_VERSION_CHECK", "1")
        .env("TERM", "xterm-256color")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(30), command.output())
        .await
        .expect("headless run must exit within 30s")
        .expect("run kiana");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(!stderr.contains("Error:"), "{stderr}");
    assert!(!provider.received_requests().await.unwrap().is_empty());
    assert!(!project.join("forbidden-marker").exists());
    let session_text = fs::read_to_string(&session).unwrap();
    assert!(session_text.contains("e2e deny"), "{session_text}");
    assert!(
        session_text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| parse(line).unwrap())
            .any(|entry| entry["message"]["role"] == "toolResult"
                && stringify(&entry["message"]["content"]).contains("e2e deny")),
        "missing tool denial in session: {session_text}"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("\x1b["), "{stdout:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn headless_denies_bash_with_reason() {
    run_headless_bash_probe().await;
}

#[tokio::test(flavor = "current_thread")]
async fn headless_output_has_no_ansi() {
    run_headless_bash_probe().await;
}
