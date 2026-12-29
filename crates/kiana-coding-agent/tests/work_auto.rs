//! `kiana work auto` 假模型验收测试：一条命令无人值守跑完一组 Work。

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use crate::ops_support::{self, Workspace};

fn completion(delta: Value, finish: &str) -> ResponseTemplate {
    let chunk = json!({
        "id": "chatcmpl-work-auto",
        "object": "chat.completion.chunk",
        "created": 0,
        "model": "work-auto-test",
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 2, "total_tokens": 12}
    });
    ResponseTemplate::new(200).set_body_raw(
        format!(
            "data: {}\n\ndata: [DONE]\n\n",
            kiana_json::stringify(&chunk)
        ),
        "text/event-stream",
    )
}

fn text_reply(text: &str) -> ResponseTemplate {
    completion(json!({"role": "assistant", "content": text}), "stop")
}

fn call(name: &str, arguments: Value, index: usize) -> Value {
    // The index is local to one model response; call IDs must remain unique
    // across successive responses in the same PM request.
    static NEXT_CALL_ID: AtomicU64 = AtomicU64::new(0);
    let id = NEXT_CALL_ID.fetch_add(1, Ordering::Relaxed);
    json!({
        "index": index,
        "id": format!("call_{id}"),
        "type": "function",
        "function": {"name": name, "arguments": arguments.to_string()}
    })
}

fn tool_reply(calls: Vec<Value>) -> ResponseTemplate {
    completion(
        json!({"role": "assistant", "tool_calls": calls}),
        "tool_calls",
    )
}

fn body(request: &Request) -> Value {
    serde_json::from_slice(&request.body).unwrap()
}

fn is_planner(input: &Value) -> bool {
    input["tools"].as_array().is_some_and(|tools| {
        tools
            .iter()
            .any(|tool| tool["function"]["name"] == "dispatch_project")
    })
}

fn tool_turns(input: &Value) -> usize {
    input["messages"].as_array().map_or(0, |messages| {
        messages
            .iter()
            .filter(|message| message["role"] == "tool")
            .count()
    })
}

fn messages_text(input: &Value) -> String {
    serde_json::to_string(&input["messages"]).unwrap_or_default()
}

// User-origin text can mention several deliverables. Route the fake worker by
// the specific handoff's delivery field, and fail if it is missing or ambiguous.
fn worker_target<'a>(input: &Value, first: &'a str, second: &'a str) -> &'a str {
    let text = messages_text(input);
    let first_match = text.contains(&format!("交付物：{first}.txt 文件"));
    let second_match = text.contains(&format!("交付物：{second}.txt 文件"));
    match (first_match, second_match) {
        (true, false) => first,
        (false, true) => second,
        _ => panic!("worker request must identify exactly one handoff: {text}"),
    }
}

fn tool_text(input: &Value) -> String {
    let Some(messages) = input["messages"].as_array() else {
        return String::new();
    };
    messages
        .iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| match &message["content"] {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn find_uuid(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.len() < 36 {
        return None;
    }
    for start in 0..=bytes.len().saturating_sub(36) {
        let candidate = &bytes[start..start + 36];
        if candidate[8] != b'-'
            || candidate[13] != b'-'
            || candidate[18] != b'-'
            || candidate[23] != b'-'
        {
            continue;
        }
        let hex = candidate
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 8 | 13 | 18 | 23) || byte.is_ascii_hexdigit());
        if hex {
            if let Ok(text) = std::str::from_utf8(candidate) {
                return Some(text.to_owned());
            }
        }
    }
    None
}

fn read_file(mut file: fs::File) -> Vec<u8> {
    file.seek(SeekFrom::Start(0)).unwrap();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
    bytes
}

fn run_long(command: &mut Command) -> Output {
    let (mut child, stdout, stderr) = ops_support::launch(command);
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > Duration::from_secs(240) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("kiana work auto exceeded 240 seconds");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Output {
        status,
        stdout: read_file(stdout),
        stderr: read_file(stderr),
    }
}

fn configure_model(w: &Workspace, server: &MockServer) {
    fs::write(
        w.agent.join("models.json"),
        kiana_json::stringify(&json!({
            "providers": {"fixture": {
                "api": "openai-completions",
                "baseUrl": format!("{}/v1", server.uri()),
                "apiKey": "fixture-key",
                "models": [{
                    "id": "work-auto-test",
                    "name": "Work auto test",
                    "contextWindow": 64000,
                    "maxTokens": 2048,
                    "input": ["text"]
                }]
            }}
        })),
    )
    .unwrap();
    fs::write(
        w.agent.join("settings.json"),
        r#"{"defaultProvider":"fixture","defaultModel":"work-auto-test"}"#,
    )
    .unwrap();
}

fn git_init(dir: &Path) {
    fs::write(dir.join("README.md"), "fixture\n").unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q"]);
    git(&["add", "README.md"]);
    git(&[
        "-c",
        "user.email=test@example.org",
        "-c",
        "user.name=Test",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-qm",
        "fixture",
    ]);
}

fn auto_command(w: &Workspace, state_dir: &Path, goal: &str, unattended: bool) -> Command {
    let mut command = w.command();
    command
        .args(["work", "auto", "--goal", goal])
        .arg("--project")
        .arg(&w.cwd)
        .args(["--max-cost", "5", "--max-time", "600s"])
        .arg("--state-dir")
        .arg(state_dir)
        .arg("--offline");
    if unattended {
        command.arg("--unattended");
    }
    command
}

fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                let key = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                out.push((key, fs::read(&path).unwrap_or_default()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort_by(|left, right| left.0.cmp(&right.0));
    out
}

fn ticket<'a>(report: &'a Value, needle: &str) -> &'a Value {
    report["tickets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ticket| {
            ticket["objective"]
                .as_str()
                .unwrap_or_default()
                .contains(needle)
        })
        .unwrap_or_else(|| panic!("no ticket containing {needle}: {report}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_waits_for_prerequisite_acceptance_before_dependent_handoff() {
    let w = Workspace::new();
    let state_dir = w.root().join("state");
    let server = MockServer::start().await;
    configure_model(&w, &server);
    git_init(&w.cwd);

    let project = w.cwd.canonicalize().unwrap();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_for_mock = Arc::clone(&seen);
    Mock::given(method("POST"))
        .respond_with(move |request: &Request| {
            let input = body(request);
            if is_planner(&input) {
                return match tool_turns(&input) {
                    0 => tool_reply(vec![call(
                        "dispatch_project",
                        json!({
                            "project": "work-auto",
                            "objective": "写 one.txt",
                            "deliverable": "one.txt 文件",
                            "out_of_scope": [],
                            "acceptanceCriteria": ["file:one.txt exists"]
                        }),
                        0,
                    )]),
                    1 => {
                        let id = find_uuid(&tool_text(&input)).expect("first ticket id");
                        tool_reply(vec![call(
                            "dispatch_project",
                            json!({
                                "project": "work-auto",
                                "objective": "写 two.txt",
                                "deliverable": "two.txt 文件",
                                "out_of_scope": [],
                                "acceptanceCriteria": ["file:two.txt exists"],
                                "after": [id]
                            }),
                            0,
                        )])
                    }
                    _ => text_reply("已排好两张单。"),
                };
            }
            let label = worker_target(&input, "one", "two");
            seen_for_mock.lock().unwrap().push(label.to_owned());
            if tool_turns(&input) == 0 {
                let path = project.join(format!("{label}.txt"));
                tool_reply(vec![call(
                    "write",
                    json!({"path": path.to_string_lossy().to_string(), "content": label}),
                    0,
                )])
            } else {
                text_reply("done")
            }
        })
        .mount(&server)
        .await;

    let mut command = auto_command(&w, &state_dir, "做出 one.txt 和 two.txt", true);
    command.arg("--json");
    let out = run_long(&mut command);
    ops_support::code(&out, 0);
    let report = ops_support::json_output(&out);

    assert_eq!(report["phase"], "completed");
    assert_eq!(report["exitCode"], 0);
    assert_eq!(report["tickets"].as_array().unwrap().len(), 2);
    let first = ticket(&report, "one.txt");
    let second = ticket(&report, "two.txt");
    assert_eq!(first["state"], "accepted");
    assert_eq!(first["attempts"], 1);
    assert_eq!(first["reworks"], 0);
    assert_eq!(second["state"], "accepted");
    assert_eq!(second["attempts"], 1);
    assert_eq!(second["after"], json!([first["id"].as_str().unwrap()]));
    assert_eq!(
        seen.lock().unwrap().clone(),
        vec![
            "one".to_string(),
            "one".to_string(),
            "two".to_string(),
            "two".to_string()
        ]
    );
    assert_eq!(fs::read_to_string(w.cwd.join("one.txt")).unwrap(), "one");
    assert_eq!(fs::read_to_string(w.cwd.join("two.txt")).unwrap(), "two");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_sends_a_rejected_handoff_back_with_its_reason() {
    let w = Workspace::new();
    let state_dir = w.root().join("state");
    let server = MockServer::start().await;
    configure_model(&w, &server);
    git_init(&w.cwd);

    let project = w.cwd.canonicalize().unwrap();
    Mock::given(method("POST"))
        .respond_with(move |request: &Request| {
            let input = body(request);
            if is_planner(&input) {
                return match tool_turns(&input) {
                    0 => tool_reply(vec![call(
                        "dispatch_project",
                        json!({
                            "project": "work-auto",
                            "objective": "写 answer.txt",
                            "deliverable": "answer.txt 文件",
                            "out_of_scope": [],
                            "acceptanceCriteria": ["file:answer.txt exists"]
                        }),
                        0,
                    )]),
                    _ => text_reply("已排好。"),
                };
            }
            if messages_text(&input).contains("退回原因") {
                if tool_turns(&input) == 0 {
                    return tool_reply(vec![call(
                        "write",
                        json!({
                            "path": project.join("answer.txt").to_string_lossy().to_string(),
                            "content": "ok"
                        }),
                        0,
                    )]);
                }
                return text_reply("done");
            }
            text_reply("done")
        })
        .mount(&server)
        .await;

    let mut command = auto_command(&w, &state_dir, "写 answer.txt", true);
    command.arg("--json");
    let out = run_long(&mut command);
    ops_support::code(&out, 0);
    let report = ops_support::json_output(&out);

    assert_eq!(report["phase"], "completed");
    let ticket = ticket(&report, "answer.txt");
    assert_eq!(ticket["state"], "accepted");
    assert_eq!(ticket["attempts"], 2);
    assert_eq!(ticket["reworks"], 1);
    assert_eq!(
        ticket["returnReasons"],
        json!(["验收未通过：文件存在（未通过）"])
    );
    assert!(w.cwd.join("answer.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_denies_undeclared_commands_and_continues_other_handoffs() {
    let w = Workspace::new();
    let state_dir = w.root().join("state");
    let server = MockServer::start().await;
    configure_model(&w, &server);
    git_init(&w.cwd);

    let project = w.cwd.canonicalize().unwrap();
    Mock::given(method("POST"))
        .respond_with(move |request: &Request| {
            let input = body(request);
            if is_planner(&input) {
                return match tool_turns(&input) {
                    0 => tool_reply(vec![call(
                        "dispatch_project",
                        json!({
                            "project": "work-auto",
                            "objective": "写 alpha.txt",
                            "deliverable": "alpha.txt 文件",
                            "out_of_scope": [],
                            "acceptanceCriteria": ["file:alpha.txt exists"]
                        }),
                        0,
                    )]),
                    1 => tool_reply(vec![call(
                        "dispatch_project",
                        json!({
                            "project": "work-auto",
                            "objective": "写 beta.txt",
                            "deliverable": "beta.txt 文件",
                            "out_of_scope": [],
                            "acceptanceCriteria": ["file:beta.txt exists"]
                        }),
                        0,
                    )]),
                    _ => text_reply("已排好两张单。"),
                };
            }
            if worker_target(&input, "alpha", "beta") == "alpha" {
                return tool_reply(vec![call(
                    "bash",
                    json!({"command": "touch forbidden.txt"}),
                    0,
                )]);
            }
            if tool_turns(&input) == 0 {
                tool_reply(vec![call(
                    "write",
                    json!({
                        "path": project.join("beta.txt").to_string_lossy().to_string(),
                        "content": "beta"
                    }),
                    0,
                )])
            } else {
                text_reply("done")
            }
        })
        .mount(&server)
        .await;

    let mut command = auto_command(&w, &state_dir, "做出 alpha.txt 和 beta.txt", true);
    command.arg("--json");
    let out = run_long(&mut command);
    ops_support::code(&out, 1);
    let report = ops_support::json_output(&out);

    assert_eq!(report["phase"], "stopped");
    assert_eq!(report["exitCode"], 1);
    let alpha = ticket(&report, "alpha.txt");
    assert_eq!(alpha["exhausted"], true);
    assert_eq!(alpha["failureReason"], "执行者要运行没有声明的命令，已拒绝");
    assert!(
        alpha["rejectedCommands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|command| command == "touch forbidden.txt")
    );
    assert!(
        alpha["notDone"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item == "未声明的命令：touch forbidden.txt")
    );
    assert!(
        alpha["notDone"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item == "执行者要运行没有声明的命令，已拒绝")
    );
    assert_eq!(ticket(&report, "beta.txt")["state"], "accepted");
    assert!(!w.cwd.join("forbidden.txt").exists());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_resumes_after_the_process_is_killed() {
    use std::os::unix::process::CommandExt;
    use std::sync::atomic::{AtomicBool, Ordering};

    let w = Workspace::new();
    let state_dir = w.root().join("state");
    let server = MockServer::start().await;
    configure_model(&w, &server);
    git_init(&w.cwd);

    let project = w.cwd.canonicalize().unwrap();
    let hang = Arc::new(AtomicBool::new(false));
    let hang_for_mock = Arc::clone(&hang);
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_for_mock = Arc::clone(&seen);
    Mock::given(method("POST"))
        .respond_with(move |request: &Request| {
            let input = body(request);
            if is_planner(&input) {
                return match tool_turns(&input) {
                    0 => tool_reply(vec![call(
                        "dispatch_project",
                        json!({
                            "project": "work-auto",
                            "objective": "写 one.txt",
                            "deliverable": "one.txt 文件",
                            "out_of_scope": [],
                            "acceptanceCriteria": ["file:one.txt exists"]
                        }),
                        0,
                    )]),
                    1 => {
                        let id = find_uuid(&tool_text(&input)).expect("first ticket id");
                        tool_reply(vec![call(
                            "dispatch_project",
                            json!({
                                "project": "work-auto",
                                "objective": "写 two.txt",
                                "deliverable": "two.txt 文件",
                                "out_of_scope": [],
                                "acceptanceCriteria": ["file:two.txt exists"],
                                "after": [id]
                            }),
                            0,
                        )])
                    }
                    _ => text_reply("已排好两张单。"),
                };
            }
            let text = messages_text(&input);
            let label = worker_target(&input, "one", "two");
            seen_for_mock.lock().unwrap().push(label.to_owned());
            if label == "two" && !text.contains("退回原因") && tool_turns(&input) == 0 {
                hang_for_mock.store(true, Ordering::SeqCst);
                return text_reply("slow").set_delay(Duration::from_secs(60));
            }
            if tool_turns(&input) == 0 {
                let path = project.join(format!("{label}.txt"));
                tool_reply(vec![call(
                    "write",
                    json!({"path": path.to_string_lossy().to_string(), "content": label}),
                    0,
                )])
            } else {
                text_reply("done")
            }
        })
        .mount(&server)
        .await;

    let mut command = auto_command(&w, &state_dir, "做出 one.txt 和 two.txt", true);
    command.arg("--json");
    command.process_group(0);
    let (mut child, stdout, stderr) = ops_support::launch(&mut command);
    let pid = child.id();
    let started = Instant::now();
    while !hang.load(Ordering::SeqCst) {
        if child.try_wait().unwrap().is_some() {
            panic!("kiana work auto finished before the second handoff hung");
        }
        if started.elapsed() > Duration::from_secs(180) {
            let _ = child.kill();
            panic!("kiana work auto did not reach the hanging handoff");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
    let status = child.wait().unwrap();
    assert!(!status.success());
    drop(stdout);
    drop(stderr);

    // The detached take still owns the project session. This is a temporary
    // lease conflict, distinguishable from an invalid handoff below.
    let profile = state_dir.join("profile");
    let reconcile = |id: &str| {
        let mut command = w.command();
        command
            .env("HOME", profile.join("home"))
            .env("KIANA_CODING_AGENT_DIR", profile.join("agent"))
            .env("KIANA_CODING_AGENT_SESSION_DIR", profile.join("sessions"))
            .args(["work", "reconcile", id]);
        ops_support::run(&mut command)
    };
    let busy = reconcile("00000000-0000-4000-8000-000000000000");
    ops_support::code(&busy, 75);

    let mut command = auto_command(&w, &state_dir, "做出 one.txt 和 two.txt", true);
    command.arg("--json");
    let out = run_long(&mut command);
    ops_support::code(&out, 0);
    let report = ops_support::json_output(&out);

    assert_eq!(report["phase"], "completed");
    let one = ticket(&report, "one.txt");
    assert_eq!(one["state"], "accepted");
    assert_eq!(one["attempts"], 1);
    assert_eq!(one["reworks"], 0);
    let two = ticket(&report, "two.txt");
    assert_eq!(two["state"], "accepted");
    assert_eq!(two["attempts"], 2);
    assert_eq!(two["reworks"], 1);
    assert!(!two["returnReasons"].as_array().unwrap().is_empty());
    assert!(w.cwd.join("one.txt").exists());
    assert!(w.cwd.join("two.txt").exists());
    assert_eq!(
        seen.lock()
            .unwrap()
            .iter()
            .filter(|label| *label == "one")
            .count(),
        2
    );
    let requests_before = server.received_requests().await.unwrap().len();
    let accepted = reconcile(one["id"].as_str().unwrap());
    ops_support::code(&accepted, 0);
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        requests_before
    );
    let permanent = reconcile("00000000-0000-4000-8000-000000000000");
    ops_support::code(&permanent, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_without_unattended_stops_at_the_confirmation_step() {
    let w = Workspace::new();
    let state_dir = w.root().join("state");
    let server = MockServer::start().await;
    configure_model(&w, &server);
    git_init(&w.cwd);

    Mock::given(method("POST"))
        .respond_with(|request: &Request| {
            let input = body(request);
            assert!(is_planner(&input), "worker ran without --unattended");
            match tool_turns(&input) {
                0 => tool_reply(vec![call(
                    "dispatch_project",
                    json!({
                        "project": "work-auto",
                        "objective": "写 one.txt",
                        "deliverable": "one.txt 文件",
                        "out_of_scope": [],
                        "acceptanceCriteria": ["file:one.txt exists"]
                    }),
                    0,
                )]),
                1 => tool_reply(vec![call(
                    "dispatch_project",
                    json!({
                        "project": "work-auto",
                        "objective": "写 two.txt",
                        "deliverable": "two.txt 文件",
                        "out_of_scope": [],
                        "acceptanceCriteria": ["file:two.txt exists"]
                    }),
                    0,
                )]),
                _ => text_reply("已排好两张单。"),
            }
        })
        .mount(&server)
        .await;

    let out = run_long(&mut auto_command(
        &w,
        &state_dir,
        "做出 one.txt 和 two.txt",
        false,
    ));
    ops_support::code(&out, 1);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("已拆成 2 张派工单（还没有派工）"),
        "{stdout}"
    );
    assert!(stdout.contains("没有 --unattended：还没派工"), "{stdout}");

    let state: Value =
        serde_json::from_slice(&fs::read(state_dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["phase"], "awaiting-confirmation");
    assert!(state["exitCode"].is_null());
    for ticket in state["tickets"].as_array().unwrap() {
        assert_eq!(ticket["state"], "queued");
        assert_eq!(ticket["attempts"], 0);
    }
    assert_eq!(server.received_requests().await.unwrap().len(), 3);
    assert!(!w.cwd.join("one.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_keeps_the_users_own_profile_untouched() {
    let w = Workspace::new();
    let state_dir = w.root().join("state");
    let server = MockServer::start().await;
    configure_model(&w, &server);
    git_init(&w.cwd);

    let user_profile = w.agent.join("http-daemon").join("personal-pm");
    fs::create_dir_all(&user_profile).unwrap();
    fs::write(user_profile.join("notes.md"), "PRIVATE_USER_MEMORY_482").unwrap();
    let before = snapshot(&w.agent.join("http-daemon"));

    let project = w.cwd.canonicalize().unwrap();
    Mock::given(method("POST"))
        .respond_with(move |request: &Request| {
            let input = body(request);
            if is_planner(&input) {
                return match tool_turns(&input) {
                    0 => tool_reply(vec![call(
                        "dispatch_project",
                        json!({
                            "project": "work-auto",
                            "objective": "写 note.txt",
                            "deliverable": "note.txt 文件",
                            "out_of_scope": [],
                            "acceptanceCriteria": ["file:note.txt exists"]
                        }),
                        0,
                    )]),
                    _ => text_reply("已排好。"),
                };
            }
            if tool_turns(&input) == 0 {
                tool_reply(vec![call(
                    "write",
                    json!({
                        "path": project.join("note.txt").to_string_lossy().to_string(),
                        "content": "note"
                    }),
                    0,
                )])
            } else {
                text_reply("done")
            }
        })
        .mount(&server)
        .await;

    let mut command = auto_command(&w, &state_dir, "写 note.txt", true);
    command.arg("--json");
    let out = run_long(&mut command);
    ops_support::code(&out, 0);

    let after = snapshot(&w.agent.join("http-daemon"));
    assert_eq!(before, after);
    let requests = server.received_requests().await.unwrap();
    assert!(requests.iter().all(|request| {
        !String::from_utf8_lossy(&request.body).contains("PRIVATE_USER_MEMORY_482")
    }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_stops_at_a_limit_with_exit_three() {
    let w = Workspace::new();
    let state_dir = w.root().join("state");
    let server = MockServer::start().await;
    configure_model(&w, &server);
    git_init(&w.cwd);

    let mut command = auto_command(&w, &state_dir, "做出 one.txt", true);
    command.args(["--max-cost", "0"]).arg("--json");
    let out = run_long(&mut command);
    ops_support::code(&out, 3);
    let report = ops_support::json_output(&out);

    assert_eq!(report["phase"], "limit");
    assert_eq!(report["exitCode"], 3);
    assert_eq!(report["limitReached"], true);
    assert_eq!(report["tickets"].as_array().unwrap().len(), 0);
    assert_eq!(server.received_requests().await.unwrap().len(), 0);
}

#[test]
fn auto_reports_usage_errors_with_exit_two() {
    let w = Workspace::new();

    let missing = w.run(&["work", "auto", "--goal", "x"]);
    ops_support::code(&missing, 2);
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(stderr.contains("Error: --max-cost is required"), "{stderr}");
    assert!(stderr.contains("Usage: kiana work auto"), "{stderr}");

    let unknown = w.run(&["work", "auto", "--goal", "x", "--bogus"]);
    ops_support::code(&unknown, 2);
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown option: --bogus"));

    let escape = w.run(&[
        "work",
        "auto",
        "--goal",
        "x",
        "--max-cost",
        "5",
        "--max-time",
        "600s",
        "--state-dir",
        "..",
    ]);
    ops_support::code(&escape, 2);
    assert!(String::from_utf8_lossy(&escape.stderr).contains("--state-dir must not contain '..'"));

    let help = w.run(&["work", "auto", "--help"]);
    ops_support::code(&help, 0);
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage: kiana work auto"));
}
