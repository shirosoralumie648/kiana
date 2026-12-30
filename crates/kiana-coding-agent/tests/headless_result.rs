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
async fn output_format_overrides_mode() {
    let cases: &[(&[&str], &str)] = &[
        (&[], "text"),
        (&["--print"], "text"),
        (&["--mode", "text"], "text"),
        (&["--mode", "json"], "stream-json"),
        (&["--mode", "json", "--output-format", "text"], "text"),
        (&["--mode", "json", "--output-format", "json"], "json"),
        (&["--output-format", "json"], "json"),
        (&["--output-format", "stream-json"], "stream-json"),
    ];
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(&server, vec![text_reply("answer"); cases.len()]).await;
    for &(flags, expected) in cases {
        let args = [flags, &["hello"]].concat();
        let output = project.run(&args).await;
        assert_exit(&output, 0);
        match expected {
            "text" => assert_eq!(output.stdout, b"answer\n", "{flags:?}"),
            "json" => assert_eq!(result(&output)["result"], "answer", "{flags:?}"),
            "stream-json" => {
                let events = lines(&output);
                assert_eq!(events[0]["type"], "session");
                assert_eq!(events.last().unwrap()["result"], "answer", "{flags:?}");
                assert!(events.iter().any(|line| line["type"] == "agent_start"));
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(requests(&server).await.len(), cases.len());
}

#[tokio::test]
async fn output_format_json_single_result_including_panel() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(&server, vec![text_reply("answer")]).await;

    let panel = project
        .run(&["--output-format", "json", "/permissions"])
        .await;
    assert_exit(&panel, 0);
    let panel = result(&panel);
    assert_eq!(panel["subtype"], "success");
    assert_eq!(panel["num_turns"], 0);
    assert!(panel["stop_reason"].is_null());
    assert!(
        panel["result"].as_str().unwrap().contains("Permission"),
        "{panel}"
    );
    assert!(requests(&server).await.is_empty());

    let output = project.run(&["--output-format", "json", "hello"]).await;
    assert_exit(&output, 0);
    assert_eq!(result(&output)["result"], "answer");
    assert_eq!(requests(&server).await.len(), 1);
}

#[tokio::test]
async fn output_format_json_panel_has_stable_result_keys() {
    let project = Project::new();
    let output = project
        .run(&["--output-format", "json", "/permissions"])
        .await;
    assert_exit(&output, 0);
    let result = result(&output);
    assert!(
        result["result"]
            .as_str()
            .unwrap()
            .starts_with("Permissions")
    );
    let keys: Vec<_> = result
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "type",
            "subtype",
            "is_error",
            "result",
            "session_id",
            "num_turns",
            "total_cost_usd",
            "usage",
            "stop_reason",
            "permission_denials",
            "structured_output",
        ]
    );
}

#[tokio::test]
async fn mode_json_appends_result_after_legacy_event_frames() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(&server, vec![text_reply("legacy answer"); 2]).await;
    let session = project.root().join("legacy.jsonl");
    let mut header = json!({
        "type":"session","version":3,"id":"legacy-stream",
        "timestamp":"2026-01-01T00:00:00.000Z","cwd":project.root().join("project")
    });
    let legacy_header = kiana_json::stringify(&header);
    header["version"] = json!(4);
    let migrated_header = kiana_json::stringify(&header);
    let mut prefixes = Vec::new();
    for flags in [["--mode", "json"], ["--output-format", "stream-json"]] {
        fs::write(&session, format!("{legacy_header}\n")).unwrap();
        let args = [
            &flags[..],
            &["--session", session.to_str().unwrap(), "hello"],
        ]
        .concat();
        let output = project.run(&args).await;
        assert_exit(&output, 0);
        let raw = std::str::from_utf8(&output.stdout).unwrap();
        assert_eq!(raw.lines().next(), Some(migrated_header.as_str()));
        assert!(raw.ends_with('\n'));
        assert!(!raw.contains("\n\n"));
        assert!(raw.lines().any(|line| line == r#"{"type":"agent_start"}"#));
        let mut events = lines(&output);
        let result = events.pop().unwrap();
        assert_result(&result, "success", "stop");
        assert_eq!(result["result"], "legacy answer");
        assert!(events.iter().all(|event| event["type"] != "result"));
        assert!(
            events
                .iter()
                .any(|event| event["type"] == "message_end"
                    && event["message"]["role"] == "assistant")
        );
        prefixes.push(
            events
                .into_iter()
                .map(|event| event["type"].clone())
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(prefixes[0], prefixes[1]);
}

#[tokio::test]
async fn json_error_exit_codes_and_length() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(
        &server,
        vec![
            completion(
                json!({"role":"assistant","content":"partial"}),
                "length",
                10,
                2,
            ),
            text_reply("complete"),
            completion(
                json!({"role":"assistant","content":"partial"}),
                "length",
                10,
                2,
            ),
            provider_error(),
            provider_error(),
        ],
    )
    .await;

    let text = project.run(&["-p", "hello"]).await;
    assert_exit(&text, 1);
    assert_eq!(text.stdout, b"partial\n");
    assert_eq!(stderr(&text).matches("Response was truncated").count(), 1);

    for (format, code, subtype, reason) in [
        ("json", 0, "success", "stop"),
        ("json", 1, "error_during_execution", "length"),
        ("json", 1, "error_during_execution", "error"),
        ("stream-json", 1, "error_during_execution", "error"),
    ] {
        let output = project.run(&["--output-format", format, "hello"]).await;
        assert_exit(&output, code);
        let result = if format == "json" {
            result(&output)
        } else {
            lines(&output).pop().unwrap()
        };
        assert_result(&result, subtype, reason);
        assert!(
            !stderr(&output)
                .lines()
                .any(|line| line.starts_with("Error:")),
            "{}",
            stderr(&output)
        );
        if reason == "length" {
            assert_eq!(result["result"], "partial");
            assert_eq!(stderr(&output).matches("Response was truncated").count(), 1);
        }
        if reason == "error" {
            assert_eq!(result["result"], "");
        }
    }
}

#[tokio::test]
async fn result_usage_delta_across_resume() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    let chunk = json!({
        "id":"chatcmpl-headless", "object":"chat.completion.chunk", "created":0,
        "model":"headless-model",
        "choices":[{"index":0,"delta":{"role":"assistant","content":"second"},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":20,"completion_tokens":3,"total_tokens":23,
                 "prompt_tokens_details":{"cached_tokens":4,"cache_write_tokens":2}}
    });
    let cached = ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    );
    mount(&server, vec![text_reply("first"), cached]).await;

    let first = project.run(&["--output-format", "json", "one"]).await;
    assert_exit(&first, 0);
    let second = project
        .run(&["--continue", "--output-format", "json", "two"])
        .await;
    assert_exit(&second, 0);
    let first = result(&first);
    let second = result(&second);
    assert_eq!(second["session_id"], first["session_id"]);
    assert_eq!(second["num_turns"], 1);
    for (key, value) in [
        ("input", 14),
        ("output", 3),
        ("cacheRead", 4),
        ("cacheWrite", 2),
        ("totalTokens", 23),
    ] {
        assert_eq!(second["usage"][key], value);
    }
    assert!((second["usage"]["cost"].as_f64().unwrap() - 0.0214).abs() < 1e-9);
    assert_eq!(second["total_cost_usd"], second["usage"]["cost"]);
    assert_eq!(first["usage"]["totalTokens"], 12);
    assert!(first["total_cost_usd"].as_f64().unwrap() > 0.0);
}

#[tokio::test]
async fn result_permission_denials_order_and_reset() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(
        &server,
        vec![
            tool_reply(vec![call("read", json!({"path":"blocked.txt"}), 0)]),
            tool_reply(vec![call(
                "write",
                json!({"path":"out.txt","content":"blocked"}),
                0,
            )]),
            text_reply("denied"),
            text_reply("next turn"),
        ],
    )
    .await;
    let output = project
        .run(&[
            "--output-format",
            "json",
            "--permission-mode",
            "default",
            "--deny",
            "Read",
            "first prompt",
            "second prompt",
        ])
        .await;
    assert_exit(&output, 0);
    let results: Vec<_> = lines(&output)
        .into_iter()
        .filter(|event| event["type"] == "result")
        .collect();
    assert_eq!(results.len(), 2);
    let denials = results[0]["permission_denials"].as_array().unwrap();
    assert_eq!(denials.len(), 2, "{denials:?}");
    assert_eq!(denials[0]["tool_name"], "read");
    assert!(!denials[0]["reason"].as_str().unwrap().is_empty());
    assert!(
        denials[0]["target"]
            .as_str()
            .unwrap()
            .contains("blocked.txt")
    );
    assert_eq!(denials[1]["tool_name"], "write");
    assert_eq!(denials[1]["target"], "");
    assert!(
        denials[1]["reason"]
            .as_str()
            .unwrap()
            .ends_with(" No interactive UI is available to approve this action.")
    );
    let raw = std::str::from_utf8(&output.stdout).unwrap();
    assert!(raw.contains(r#""permission_denials":[{"tool_name":"read","reason":"#));
    assert_eq!(results[1]["permission_denials"], json!([]));
}

#[tokio::test]
async fn headless_no_ui_denial() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(
        &server,
        vec![
            tool_reply(vec![call(
                "write",
                json!({"path":"out.txt","content":"blocked"}),
                0,
            )]),
            text_reply("no write"),
        ],
    )
    .await;
    let output = project
        .run(&[
            "--output-format",
            "json",
            "--permission-mode",
            "default",
            "write",
        ])
        .await;
    assert_exit(&output, 0);
    let result = result(&output);
    assert_result(&result, "success", "stop");
    let denials = result["permission_denials"].as_array().unwrap();
    assert_eq!(denials.len(), 1);
    assert_eq!(denials[0]["tool_name"], "write");
    assert_eq!(denials[0]["target"], "");
    assert!(
        denials[0]["reason"]
            .as_str()
            .unwrap()
            .ends_with(" No interactive UI is available to approve this action.")
    );
    assert!(!project.root().join("project/out.txt").exists());
}

#[tokio::test]
async fn result_without_assistant_text() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    mount(
        &server,
        vec![
            tool_reply(vec![call(
                "write",
                json!({"path":"out.txt","content":"tool output"}),
                0,
            )]),
            completion(json!({"role":"assistant"}), "stop", 10, 2),
        ],
    )
    .await;
    let output = project
        .run(&[
            "--output-format",
            "json",
            "--permission-mode",
            "accept-edits",
            "write",
        ])
        .await;
    assert_exit(&output, 1);
    let result = result(&output);
    assert_result(&result, "error_during_execution", "stop");
    assert!(
        result["result"]
            .as_str()
            .unwrap()
            .contains("模型没有给出回答")
    );
    assert_eq!(requests(&server).await.len(), 2);
    assert_eq!(
        fs::read(project.root().join("project/out.txt")).unwrap(),
        b"tool output"
    );
}

#[tokio::test]
async fn budget_exhaustion_result_and_settings_merge() {
    for (flag, arg, kind, reason, limit) in [
        ("--max-turns", "1", "turn", "turnCapped", 1.0),
        ("--max-tokens", "5", "token", "tokenCapped", 5.0),
        ("--max-cost-usd", "0.001", "cost", "costCapped", 0.001),
        (
            "--max-wall-clock-ms",
            "4000",
            "wallClock",
            "timeCapped",
            4000.0,
        ),
        ("--max-turns", "20", "cost", "costCapped", 0.001),
    ] {
        let server = MockServer::start().await;
        let project = Project::new();
        project.model(&server);
        fs::write(project.root().join("project/input.txt"), "data").unwrap();
        if arg == "20" {
            fs::write(
                project.root().join("agent/settings.json"),
                r#"{"budget":{"maxCostUsd":0.001,"maxTurns":1}}"#,
            )
            .unwrap();
        }
        let mut first = tool_reply(vec![call("read", json!({"path":"input.txt"}), 0)]);
        if kind == "wallClock" {
            // Give the CLI time to reach the provider, then hold the response beyond the cap.
            first = first.set_delay(Duration::from_millis(4500));
        }
        mount(&server, vec![first, text_reply("final")]).await;
        let output = project
            .run(&["--output-format", "json", flag, arg, "read"])
            .await;
        assert_exit(&output, 1);
        let result = result(&output);
        assert_result(&result, "error_budget", reason);
        assert_eq!(result["budget"]["kind"], kind);
        assert_eq!(result["budget"]["limit"].as_f64(), Some(limit));
        assert!(
            result["budget"]["used"].as_f64().unwrap() >= limit,
            "{result}"
        );
        assert_eq!(
            requests(&server).await.len(),
            if matches!(kind, "token" | "cost") {
                2
            } else {
                1
            },
            "{kind} budget delivered an unexpected number of provider requests"
        );
    }
}

#[tokio::test]
async fn text_budget_error_keeps_legacy_diagnostic() {
    let server = MockServer::start().await;
    let project = Project::new();
    project.model(&server);
    fs::write(project.root().join("project/input.txt"), "data").unwrap();
    mount(
        &server,
        vec![tool_reply(vec![call(
            "read",
            json!({"path":"input.txt"}),
            0,
        )])],
    )
    .await;
    let output = project
        .run(&["--mode", "text", "--max-turns", "1", "read"])
        .await;
    assert_exit(&output, 1);
    assert!(
        stderr(&output)
            .lines()
            .any(|line| line == "Request stopped: the turn budget was exhausted.")
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains(r#""type":"result""#));
}
