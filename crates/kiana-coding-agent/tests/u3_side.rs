#![cfg(unix)]

#[path = "u3_terminal_support/mod.rs"]
mod u3_terminal_support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use kiana_tui::text::strip_terminal_sequences;
use serde_json::{Value, json};
use u3_terminal_support::{MODEL, Sandbox, Terminal, frames};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn completion_chunk(delta: Value, reason: &str) -> ResponseTemplate {
    let chunk = json!({
        "id": "chatcmpl-side",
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

fn interactive_session(fixture: &Sandbox, sessions: &Path, extra: &[&str]) -> Command {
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

fn frame_rows(frame: &str) -> Vec<String> {
    frame
        .split('\x1b')
        .filter_map(|part| part.split_once("[2K").map(|(_, row)| row.to_string()))
        .collect()
}

fn last_frame_text(output: &str) -> String {
    frames(output)
        .last()
        .map(strip_terminal_sequences)
        .unwrap_or_default()
}

fn any_frame_has(output: &str, needles: &[&str]) -> bool {
    frames(output).any(|frame| {
        let text = strip_terminal_sequences(frame);
        needles.iter().all(|needle| text.contains(needle))
    })
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("read sessions directory") {
            let entry = entry.expect("sessions directory entry");
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let relative = path
                    .strip_prefix(root)
                    .expect("relative session path")
                    .to_path_buf();
                files.insert(relative, std::fs::read(&path).expect("read session file"));
            }
        }
    }
    files
}

fn gate_command(pids: &Path, release: &Path) -> String {
    format!(
        "printf '%s %s\\n' \"$$\" \"$$\" > '{}'\nwhile [ ! -f '{}' ]; do sleep 0.05; done\nprintf MAIN_GATE_OK",
        pids.display(),
        release.display()
    )
}

fn wait_for_gate(terminal: &mut Terminal, path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if path.exists() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "gate command did not write its pid file; recent output: {:?}",
            String::from_utf8_lossy(&terminal.output[terminal.output.len().saturating_sub(4096)..])
        );
        terminal.pump(Duration::from_millis(20));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn side_questions_run_while_the_main_task_is_busy_and_leave_it_untouched() {
    let provider = MockServer::start().await;
    let fixture = bypass_sandbox(&provider.uri());
    let sessions = tempfile::tempdir().expect("session directory");
    let pids = fixture.project().join("side-gate-pids.txt");
    let release = fixture.project().join("side-gate-release.txt");
    let router_gate = gate_command(&pids, &release);

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(move |request: &Request| {
            let body = body_text(request);
            let last = last_user_text(&body);
            for index in 1..=5 {
                if last.contains(&format!("SIDE_QUESTION_{index}")) {
                    return completion_chunk(
                        json!({"content": format!("SIDE_ANSWER_{index}")}),
                        "stop",
                    );
                }
            }
            if last.contains("FOLLOW_UP") {
                return completion_chunk(json!({"content": "FOLLOWUP_DONE"}), "stop");
            }
            if last.contains("MAIN_TASK") {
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
                                "id": "call_side_gate",
                                "type": "function",
                                "function": {
                                    "name": "bash",
                                    "arguments": kiana_json::stringify(&json!({"command": router_gate}))
                                }
                            }]
                        }),
                        "tool_calls",
                    );
                }
                return completion_chunk(json!({"content": "MAIN_DONE"}), "stop");
            }
            completion_chunk(json!({"content": "UNEXPECTED_REQUEST"}), "stop")
        })
        .mount(&provider)
        .await;

    let mut terminal =
        Terminal::spawn(interactive_session(&fixture, sessions.path(), &[]), 100, 30);
    terminal.first_frame();
    terminal.submit("MAIN_TASK");
    wait_for_gate(&mut terminal, &pids);

    terminal.submit("/side SIDE_QUESTION_1");
    terminal.wait_for_text("SIDE_ANSWER_1");
    terminal.wait_for("side overlay with main progress", |output| {
        any_frame_has(output, &["旁路提问", "执行工具"])
    });

    for index in 2..=5 {
        terminal.submit(&format!("SIDE_QUESTION_{index}"));
        terminal.wait_for_text(&format!("SIDE_ANSWER_{index}"));
    }
    terminal.wait_for("side overlay still shows main progress", |output| {
        any_frame_has(output, &["旁路提问", "执行工具"])
    });
    terminal.send("\x1b");
    terminal.wait_for("side overlay closed", |output| {
        let text = last_frame_text(output);
        !text.is_empty() && !text.contains("旁路提问")
    });

    std::fs::write(&release, "go").expect("release gate");
    terminal.wait_for_text("MAIN_DONE");
    terminal.submit("FOLLOW_UP");
    terminal.wait_for_text("FOLLOWUP_DONE");
    terminal.quit();

    let requests = provider
        .received_requests()
        .await
        .expect("provider traffic");
    let mut main = Vec::new();
    let mut side = 0usize;
    for request in &requests {
        let body = body_text(request);
        if last_user_text(&body).contains("SIDE_QUESTION_") {
            side += 1;
        } else {
            main.push(body);
        }
    }
    assert_eq!(side, 5, "five side questions reached the provider");
    assert_eq!(
        main.len(),
        3,
        "the main session kept its own request sequence"
    );
    for body in &main {
        let text = kiana_json::stringify(body);
        assert!(
            !text.contains("SIDE_"),
            "main request leaked side text: {text}"
        );
    }
    let tool_calls: Vec<&Value> = main[1]["messages"]
        .as_array()
        .expect("completion messages")
        .iter()
        .filter(|message| message["tool_calls"].is_array())
        .collect();
    assert_eq!(tool_calls.len(), 1);
    assert!(kiana_json::stringify(tool_calls[0]).contains("bash"));
    assert!(kiana_json::stringify(&main[1]).contains("MAIN_GATE_OK"));
    assert!(kiana_json::stringify(&main[2]).contains("MAIN_DONE"));

    for (name, bytes) in snapshot(sessions.path()) {
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains("SIDE_QUESTION"),
            "session file {name:?} leaked a side question"
        );
        assert!(
            !text.contains("SIDE_ANSWER"),
            "session file {name:?} leaked a side answer"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn side_bring_back_sends_only_the_visible_answer_to_the_main_conversation() {
    let provider = MockServer::start().await;
    let fixture = bypass_sandbox(&provider.uri());
    let sessions = tempfile::tempdir().expect("session directory");

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|request: &Request| {
            let body = body_text(request);
            let last = last_user_text(&body);
            if last.contains("SIDE_Q_2") {
                return completion_chunk(json!({"content": "SIDE_VISIBLE_ANSWER"}), "stop");
            }
            if last.contains("SIDE_Q_1") {
                return completion_chunk(json!({"content": "SIDE_OLD_ANSWER"}), "stop");
            }
            if last.contains("NEXT_MAIN") {
                return completion_chunk(json!({"content": "NEXT_MAIN_DONE"}), "stop");
            }
            if last.contains("HELLO_MAIN") {
                return completion_chunk(json!({"content": "HELLO_MAIN_DONE"}), "stop");
            }
            completion_chunk(json!({"content": "UNEXPECTED_REQUEST"}), "stop")
        })
        .mount(&provider)
        .await;

    let mut terminal =
        Terminal::spawn(interactive_session(&fixture, sessions.path(), &[]), 100, 30);
    terminal.first_frame();
    terminal.submit("HELLO_MAIN");
    terminal.wait_for_text("HELLO_MAIN_DONE");
    terminal.submit("/side SIDE_Q_1");
    terminal.wait_for_text("SIDE_OLD_ANSWER");
    terminal.submit("SIDE_Q_2");
    terminal.wait_for_text("SIDE_VISIBLE_ANSWER");
    terminal.send("\x02");
    terminal.wait_for_text("已把这段结论带回主对话");
    terminal.send("\x1b");
    terminal.wait_for("side overlay closed", |output| {
        let text = last_frame_text(output);
        !text.is_empty() && !text.contains("旁路提问")
    });
    terminal.submit("NEXT_MAIN");
    terminal.wait_for_text("NEXT_MAIN_DONE");
    terminal.quit();

    let requests = provider
        .received_requests()
        .await
        .expect("provider traffic");
    let mut side = 0usize;
    let mut main = Vec::new();
    for request in &requests {
        let body = body_text(request);
        if last_user_text(&body).contains("SIDE_Q_") {
            side += 1;
        } else {
            main.push(body);
        }
    }
    assert_eq!(side, 2);
    assert_eq!(main.len(), 2, "bring back must not start a new main turn");
    let last = main.last().expect("next main request");
    let messages = last["messages"].as_array().expect("completion messages");
    let carried: Vec<&Value> = messages
        .iter()
        .filter(|message| {
            kiana_json::stringify(&message["content"]).contains("SIDE_VISIBLE_ANSWER")
        })
        .collect();
    assert_eq!(
        carried.len(),
        1,
        "exactly one conclusion message is carried back"
    );
    assert_eq!(carried[0]["role"], "user");
    assert_eq!(
        kiana_json::stringify(&carried[0]["content"]),
        r#"[{"type":"text","text":"SIDE_VISIBLE_ANSWER"}]"#
    );
    let all = kiana_json::stringify(last);
    assert!(!all.contains("SIDE_OLD_ANSWER"), "{all}");
    assert!(!all.contains("SIDE_Q_1"), "{all}");
    assert!(!all.contains("SIDE_Q_2"), "{all}");

    let saved: String = snapshot(sessions.path())
        .values()
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        .collect();
    assert!(
        saved.contains("kiana.side.conclusion"),
        "the conclusion is recorded as its own message"
    );
    assert!(saved.contains("SIDE_VISIBLE_ANSWER"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn side_exit_leaves_no_extra_session_files_or_side_text() {
    let provider = MockServer::start().await;
    let fixture = bypass_sandbox(&provider.uri());
    let sessions = tempfile::tempdir().expect("session directory");

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|request: &Request| {
            let body = body_text(request);
            let last = last_user_text(&body);
            if last.contains("SIDE_Q") {
                return completion_chunk(json!({"content": "SIDE_A"}), "stop");
            }
            if last.contains("MAIN_START") {
                return completion_chunk(json!({"content": "MAIN_START_DONE"}), "stop");
            }
            completion_chunk(json!({"content": "UNEXPECTED_REQUEST"}), "stop")
        })
        .mount(&provider)
        .await;

    let mut terminal =
        Terminal::spawn_controlling(interactive_session(&fixture, sessions.path(), &[]), 100, 30);
    terminal.first_frame();
    terminal.submit("MAIN_START");
    terminal.wait_for_text("MAIN_START_DONE");
    terminal.pump(Duration::from_millis(200));
    let before = snapshot(sessions.path());
    assert!(!before.is_empty(), "the main session file exists");

    terminal.submit("/side SIDE_Q");
    terminal.wait_for_text("旁路提问");
    terminal.wait_for_text("SIDE_A");
    let during = snapshot(sessions.path());
    assert_eq!(
        during, before,
        "opening the side overlay must not add or change session files"
    );

    terminal.close_master();
    let status = terminal.wait_exit(Duration::from_secs(15));
    assert!(status.success(), "terminal did not exit cleanly: {status}");
    let after = snapshot(sessions.path());
    // Closing the main session releases its writer lease and removes its two
    // per-session sidecars. The directory coordination lock remains in place.
    let session_files: Vec<_> = before
        .keys()
        .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .collect();
    assert_eq!(session_files.len(), 1, "exactly one main session");
    let session = session_files[0];
    let mut lock_name = std::ffi::OsString::from(".");
    lock_name.push(session.file_name().expect("session filename"));
    lock_name.push(".lock");
    let lock_path = session.with_file_name(&lock_name);
    lock_name.push(".owner.json");
    let owner_path = session.with_file_name(&lock_name);
    let mut expected_after = before.clone();
    assert!(
        expected_after.remove(&lock_path).is_some(),
        "main writer lock exists before exit"
    );
    assert!(
        expected_after.remove(&owner_path).is_some(),
        "main writer owner exists before exit"
    );
    assert_eq!(
        after, expected_after,
        "exit removes only the main writer sidecars; session data and other files stay unchanged"
    );

    for (name, bytes) in &after {
        let text = String::from_utf8_lossy(bytes);
        assert!(
            !text.contains("SIDE_Q"),
            "session file {name:?} leaked the side question"
        );
        assert!(
            !text.contains("SIDE_A"),
            "session file {name:?} leaked the side answer"
        );
        assert!(
            !name.to_string_lossy().contains("side"),
            "unexpected side session file {name:?}"
        );
    }
}
