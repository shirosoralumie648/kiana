#![cfg(unix)]

#[path = "u3_terminal_support/mod.rs"]
mod u3_terminal_support;

use std::process::Command;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use kiana_tui::text::{strip_terminal_sequences, visible_width};
use regex::Regex;
use serde_json::{Value, json};
use u3_terminal_support::{MODEL, Sandbox, Terminal, frames};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn completion_chunk(delta: Value, reason: &str) -> ResponseTemplate {
    let chunk = json!({
        "id": "chatcmpl-pending",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": "terminal-fixture",
        "choices": [{"index": 0, "delta": delta, "finish_reason": reason}]
    });
    ResponseTemplate::new(200).set_body_raw(
        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        "text/event-stream",
    )
}

fn bypass_sandbox(provider_uri: &str) -> Sandbox {
    let fixture = Sandbox::new(&format!("{provider_uri}/v1"));
    let settings = json!({
        "permissions": {"mode": "bypass"},
        "showHardwareCursor": true
    });
    std::fs::write(
        fixture.agent_file("settings.json"),
        kiana_json::stringify(&settings),
    )
    .expect("bypass settings");
    fixture
}

fn interactive_session(fixture: &Sandbox, sessions: &std::path::Path, extra: &[&str]) -> Command {
    let mut cmd = fixture.command();
    cmd.args([
        "--approve",
        "--model",
        &format!("fixture/{MODEL}"),
        "--use-theme",
        "dark",
        "--session-dir",
    ]);
    cmd.arg(sessions);
    cmd.args(extra);
    cmd
}

fn body_text(request: &Request) -> Value {
    request.body_json().expect("completion request JSON")
}

fn last_user_text(body: &Value) -> String {
    body["messages"]
        .as_array()
        .expect("completion messages")
        .iter()
        .rev()
        .find(|message| message["role"] == "user")
        .map(|message| kiana_json::stringify(&message["content"]))
        .unwrap_or_default()
}

fn last_frame_text(output: &str) -> String {
    frames(output)
        .last()
        .map(strip_terminal_sequences)
        .unwrap_or_default()
}

static ADDRESS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[(\d+);1H").unwrap());

/// Find the pending question row in the last painted frame: its clickable x
/// (a visible column) and its zero-based row.
fn pending_row(output: &str) -> Option<(usize, usize)> {
    let frame = frames(output).last()?;
    let source = frame.strip_suffix("\x1b[?25h").unwrap_or(frame);
    let mut chunks = ADDRESS.split(source).skip(1);
    for address in ADDRESS.captures_iter(source) {
        let Some(chunk) = chunks.next() else {
            continue;
        };
        let Some((_, content)) = chunk.split_once("\x1b[2K") else {
            continue;
        };
        let text = strip_terminal_sequences(content);
        if let Some(byte) = text.find("待回答") {
            let y = address[1].parse::<usize>().unwrap() - 1;
            return Some((visible_width(&text[..byte]), y));
        }
    }
    None
}

fn click(terminal: &mut Terminal, x: usize, y: usize) {
    terminal.output.clear();
    let report = format!("\x1b[<0;{};{}", x + 1, y + 1);
    terminal.send(&format!("{report}M{report}m"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_default_question_stays_out_of_the_way_until_the_user_answers() {
    let provider = MockServer::start().await;
    let fixture = bypass_sandbox(&provider.uri());
    let sessions = tempfile::tempdir().expect("session directory");

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|request: &Request| {
            let body = body_text(request);
            if kiana_json::stringify(&body).contains("用户回答了之前挂起的提问") {
                return completion_chunk(json!({"content": "CHANGED_DONE"}), "stop");
            }
            let last = last_user_text(&body);
            if last.contains("ASK_DEFAULT") {
                let tool_results = body["messages"]
                    .as_array()
                    .expect("completion messages")
                    .iter()
                    .filter(|message| message["role"] == "tool")
                    .count();
                if tool_results == 0 {
                    return completion_chunk(
                        json!({
                            "tool_calls": [{
                                "index": 0,
                                "id": "call_ask_default",
                                "type": "function",
                                "function": {
                                    "name": "AskUserQuestion",
                                    "arguments": kiana_json::stringify(&json!({
                                        "mode": "default",
                                        "questions": [{
                                            "question": "用哪个库？",
                                            "header": "库",
                                            "options": [{"label": "A"}, {"label": "B"}],
                                            "default": "A"
                                        }]
                                    }))
                                }
                            }]
                        }),
                        "tool_calls",
                    );
                }
                return completion_chunk(json!({"content": "DEFAULT_DONE"}), "stop");
            }
            if last.contains("SECOND_TURN") {
                return completion_chunk(json!({"content": "SECOND_DONE"}), "stop");
            }
            completion_chunk(json!({"content": "UNEXPECTED_REQUEST"}), "stop")
        })
        .mount(&provider)
        .await;

    let mut terminal =
        Terminal::spawn(interactive_session(&fixture, sessions.path(), &[]), 100, 30);
    terminal.first_frame();
    terminal.submit("ASK_DEFAULT");
    terminal.wait_for_text("DEFAULT_DONE");
    terminal.wait_for("pending question row", |output| {
        last_frame_text(output).contains("待回答 1 个问题")
    });
    assert!(
        !last_frame_text(&String::from_utf8_lossy(&terminal.output)).contains("↑↓ 选择"),
        "a pending default question must not open a modal dialog"
    );

    terminal.send("DRAFT");
    terminal.wait_for("draft text while a question is pending", |output| {
        last_frame_text(output).contains("DRAFT")
    });
    terminal.send("\x7f\x7f\x7f\x7f\x7f");
    terminal.wait_for("draft cleared", |output| {
        !last_frame_text(output).contains("DRAFT")
    });

    terminal.submit("SECOND_TURN");
    terminal.wait_for_text("SECOND_DONE");
    terminal.wait_for("pending row survives the next turn", |output| {
        last_frame_text(output).contains("待回答 1 个问题")
    });
    let output = String::from_utf8_lossy(&terminal.output).into_owned();
    let (x, y) = pending_row(&output).expect("pending question row is on screen");
    click(&mut terminal, x, y);
    terminal.wait_for("pending question dialog", |output| {
        let text = last_frame_text(output);
        text.contains("↑↓ 选择") && text.contains("用哪个库？")
    });
    terminal.send("\x1b[B");
    terminal.wait_for("second option highlighted", |output| {
        last_frame_text(output).contains("› B")
    });
    terminal.send("\r");
    terminal.wait_for("pending row gone after answering", |output| {
        let text = last_frame_text(output);
        !text.is_empty() && !text.contains("待回答") && !text.contains("↑↓ 选择")
    });

    let deadline = Instant::now() + Duration::from_secs(30);
    let changed = loop {
        let requests = provider
            .received_requests()
            .await
            .expect("provider traffic");
        if let Some(body) = requests.iter().rev().find_map(|request| {
            let body = body_text(request);
            kiana_json::stringify(&body)
                .contains("用户回答了之前挂起的提问")
                .then_some(body)
        }) {
            break body;
        }
        assert!(
            Instant::now() < deadline,
            "the changed answer never reached the provider"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let changed_text = kiana_json::stringify(&changed);
    assert!(changed_text.contains("用哪个库？"), "{changed_text}");
    assert!(changed_text.contains("默认：A"), "{changed_text}");
    assert!(changed_text.contains("用户回答：B"), "{changed_text}");

    let requests = provider
        .received_requests()
        .await
        .expect("provider traffic");
    assert!(
        requests
            .iter()
            .map(body_text)
            .flat_map(|body| body["messages"].as_array().cloned().unwrap_or_default())
            .filter(|message| message["role"] == "tool")
            .filter_map(|message| {
                message["content"]
                    .as_str()
                    .and_then(|content| serde_json::from_str::<Value>(content).ok())
            })
            .any(|result| result["usedDefaults"] == true && result["pending"] == true),
        "the model saw the pending default result"
    );
    terminal.quit();
}
