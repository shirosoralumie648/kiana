//! `kiana work auto` 批量执行及离线崩溃恢复的入口测试。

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

const OFFLINE_GOAL: &str = "核对一张已排队的工单";

fn seed_offline_handoff(
    w: &Workspace,
    version: u32,
    pending: bool,
) -> (std::path::PathBuf, String) {
    let dir = w.root().join("offline-state");
    let sessions = dir.join("profile").join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let dir = dir.canonicalize().unwrap();
    let root = kiana_session::workspace_home::root(&w.agent, Some(&sessions));
    let project = w.cwd.canonicalize().unwrap();
    kiana_session::personal_home::portfolio::link(&root, &project, "work-auto").unwrap();
    let id = kiana_session::personal_home::portfolio::enqueue(
        &root,
        "work-auto",
        OFFLINE_GOAL,
        vec!["file:never.txt exists".to_owned()],
    )
    .unwrap();
    let pending_take = pending.then(|| json!({ "ticket": id, "token": "previous-launch" }));
    let state = json!({
        "version": version,
        "alias": "work-auto",
        "stateDir": dir,
        "goal": OFFLINE_GOAL,
        "project": project,
        "planningDone": true,
        "maxRework": 2,
        "maxParallel": 4,
        "tickets": [{ "id": id, "state": "queued", "attempts": u32::from(pending) }],
        "pendingTake": pending_take,
    });
    fs::write(dir.join("state.json"), kiana_json::stringify(&state)).unwrap();
    (dir, id)
}

fn auto_state(dir: &Path) -> Value {
    kiana_json::parse(&fs::read_to_string(dir.join("state.json")).unwrap()).unwrap()
}

#[test]
fn auto_recovery_fences_a_delayed_take_before_it_can_claim() {
    let w = Workspace::new();
    let (dir, id) = seed_offline_handoff(&w, 2, true);
    let worker =
        kiana_core::file_lock::FileLock::try_acquire_exclusive(dir.join("take-worker.lock"))
            .unwrap()
            .unwrap();
    let mut saved = auto_state(&dir);
    saved["elapsedMs"] = json!(700);
    fs::write(dir.join("state.json"), kiana_json::stringify(&saved)).unwrap();
    let out = run_long(auto_command(&w, &dir, OFFLINE_GOAL, true).args(["--max-time", "1s"]));
    ops_support::code(&out, 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("previous work auto worker still owns"));
    let after_timeout = auto_state(&dir);
    assert!(after_timeout["elapsedMs"].as_u64().unwrap() >= 1000);
    // With the remaining budget spent, another retry must fail without
    // consuming the whole timeout again or changing the outstanding launch.
    let another = run_long(auto_command(&w, &dir, OFFLINE_GOAL, true).args(["--max-time", "1s"]));
    ops_support::code(&another, 1);
    assert!(
        String::from_utf8_lossy(&another.stderr).contains("previous work auto worker still owns")
    );
    let after_retry = auto_state(&dir);
    assert_eq!(after_retry, after_timeout);
    assert_eq!(after_timeout["pendingTake"], saved["pendingTake"]);
    assert_eq!(after_timeout["tickets"][0]["state"], "queued");
    assert_eq!(after_timeout["tickets"][0]["attempts"], 1);
    assert_eq!(after_timeout["tickets"][0]["exhausted"], false);
    assert_eq!(after_timeout["limitReached"], false);
    assert_eq!(fs::read_dir(dir.join("logs")).unwrap().count(), 0);

    drop(worker);
    let launch_without_parent = run_long(
        w.command()
            .args(["--offline", "--internal-work-auto-take"])
            .arg(&dir)
            .args(["previous-launch", "work", "take", &id]),
    );
    ops_support::code(&launch_without_parent, 1);
    assert!(
        String::from_utf8_lossy(&launch_without_parent.stderr)
            .contains("parent of this work auto take has exited")
    );
    assert_eq!(auto_state(&dir), after_retry);

    // Keep this fixture entirely offline. The confirmation-only entry must
    // revoke the abandoned launch without executing the now-ready handoff.
    let out = run_long(&mut auto_command(&w, &dir, OFFLINE_GOAL, false));
    ops_support::code(&out, 1);
    let recovered = auto_state(&dir);
    assert_eq!(recovered["phase"], "awaiting-confirmation");
    assert_eq!(recovered["pendingTake"], Value::Null);
    assert_eq!(recovered["tickets"][0]["attempts"], 0);
    assert_eq!(recovered["tickets"][0]["state"], "queued");

    // A current controller could already own its parent lease. The delayed
    // child still needs its own persisted launch token to begin.
    let _parent =
        kiana_core::file_lock::FileLock::try_acquire_exclusive(dir.join("take-parent.lock"))
            .unwrap()
            .unwrap();
    let out = run_long(
        w.command()
            .args(["--offline", "--internal-work-auto-take"])
            .arg(&dir)
            .args(["previous-launch", "work", "take", &id]),
    );
    ops_support::code(&out, 1);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no longer authorized by its launch record")
    );
    assert_eq!(auto_state(&dir), recovered);
    assert!(!w.cwd.join("never.txt").exists());
}

#[test]
fn auto_busy_pm_home_preserves_a_legacy_queued_handoff() {
    use kiana_session_core::session_writer_lease::SessionWriterLease;

    let w = Workspace::new();
    let (dir, _) = seed_offline_handoff(&w, 1, false);
    let mut legacy = auto_state(&dir);
    legacy["tickets"][0]["attempts"] = json!(1);
    fs::write(dir.join("state.json"), kiana_json::stringify(&legacy)).unwrap();

    let unknown = run_long(&mut auto_command(&w, &dir, OFFLINE_GOAL, true));
    ops_support::code(&unknown, 1);
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("--confirm-legacy-workers-stopped"));
    assert_eq!(auto_state(&dir), legacy);
    assert_eq!(fs::read_dir(dir.join("logs")).unwrap().count(), 0);

    let sessions = dir.join("profile").join("sessions");
    let root = kiana_session::workspace_home::root(&w.agent, Some(&sessions));
    let project = w.cwd.canonicalize().unwrap();
    let home = kiana_session::workspace_home::directory(&root, &project).unwrap();
    fs::create_dir_all(&home).unwrap();
    let journal = home.join("session.jsonl");
    let writer = SessionWriterLease::acquire(&journal).unwrap();

    let out = run_long(
        auto_command(&w, &dir, OFFLINE_GOAL, true).arg("--confirm-legacy-workers-stopped"),
    );
    ops_support::code(&out, 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("Work Home is busy. Run the same"));
    let state = auto_state(&dir);
    assert_eq!(state["version"], 2);
    assert_eq!(state["pendingTake"], Value::Null);
    assert_eq!(state["limitReached"], false);
    assert_eq!(state["tickets"][0]["state"], "queued");
    assert_eq!(state["tickets"][0]["attempts"], 1);
    assert_eq!(state["tickets"][0]["exhausted"], false);
    assert!(state["elapsedMs"].as_u64().unwrap() > 0);

    drop(writer);
    // An I/O error reaching the same session-open code path must still
    // surface as a failure. A directory is never a valid session journal.
    fs::create_dir(&journal).unwrap();
    let out = run_long(auto_command(&w, &dir, OFFLINE_GOAL, true).arg("--json"));
    ops_support::code(&out, 1);
    let report = ops_support::json_output(&out);
    assert_eq!(report["phase"], "stopped");
    assert_eq!(report["tickets"][0]["state"], "queued");
    assert_eq!(report["tickets"][0]["attempts"], 2);
    assert_eq!(report["tickets"][0]["exhausted"], true);
    assert!(!w.cwd.join("never.txt").exists());
}

#[test]
fn auto_legacy_migration_preserves_ownership_uncertainty_after_terminal_publication() {
    let w = Workspace::new();
    let (dir, id) = seed_offline_handoff(&w, 1, false);
    let mut legacy = auto_state(&dir);
    legacy["tickets"][0]["attempts"] = json!(1);
    fs::write(dir.join("state.json"), kiana_json::stringify(&legacy)).unwrap();
    let sessions = dir.join("profile").join("sessions");
    let root = kiana_session::workspace_home::root(&w.agent, Some(&sessions));
    kiana_session::personal_home::portfolio::cancel(&root, &id).unwrap();

    let out = run_long(&mut auto_command(&w, &dir, OFFLINE_GOAL, true));
    ops_support::code(&out, 1);
    assert!(String::from_utf8_lossy(&out.stderr).contains("--confirm-legacy-workers-stopped"));
    assert_eq!(auto_state(&dir), legacy);
    assert_eq!(fs::read_dir(dir.join("logs")).unwrap().count(), 0);

    let out = run_long(
        auto_command(&w, &dir, OFFLINE_GOAL, true)
            .args(["--confirm-legacy-workers-stopped", "--json"]),
    );
    ops_support::code(&out, 1);
    let report = ops_support::json_output(&out);
    assert_eq!(report["version"], 2);
    assert_eq!(report["tickets"][0]["state"], "cancelled");
    assert_eq!(report["tickets"][0]["attempts"], 1);
    assert_eq!(fs::read_dir(dir.join("logs")).unwrap().count(), 0);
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
    // Check the lease while the worker is still running. Once its controller
    // exits, the worker watches the parent lock and can release the session.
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

    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
    let status = child.wait().unwrap();
    assert!(!status.success());
    drop(stdout);
    drop(stderr);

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

    let goal = "做出 one.txt 和 two.txt，别加无关功能。不要改测试文件";
    let out = run_long(&mut auto_command(&w, &state_dir, goal, false));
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
    // Validate the queued contract, not just the model's proposal. Both
    // tickets inherit the user's exclusions, including ones the model omitted.
    let profile = state_dir.join("profile");
    let root = kiana_session::workspace_home::root(
        &profile.join("agent"),
        Some(&profile.join("sessions")),
    );
    let plan = kiana_session::personal_home::portfolio::inspect(&root).unwrap();
    let tickets = plan["tickets"].as_array().unwrap();
    assert_eq!(tickets.len(), 2);
    for ticket in tickets {
        assert_eq!(
            ticket["deliverySpec"]["userExclusions"],
            json!(["别加无关功能", "不要改测试文件"])
        );
    }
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

#[test]
fn auto_exports_the_same_isolated_receipt_after_confirmation_and_limit() {
    let w = Workspace::new();
    let (dir, id) = seed_offline_handoff(&w, 2, true);
    let plan = run_long(&mut auto_command(&w, &dir, OFFLINE_GOAL, false));
    ops_support::code(&plan, 1);
    let stdout = String::from_utf8(plan.stdout).unwrap();
    let run_id = stdout
        .lines()
        .find_map(|line| line.strip_prefix("运行编号："))
        .unwrap();
    let mut saved = auto_state(&dir);
    saved["limitReached"] = json!(true);
    fs::write(dir.join("state.json"), kiana_json::stringify(&saved)).unwrap();
    let out = run_long(auto_command(&w, &dir, OFFLINE_GOAL, true).arg("--json"));
    ops_support::code(&out, 3);
    assert_eq!(ops_support::json_output(&out)["runId"], run_id);
    let file = w.root().join("export.json");
    let export = run_long(
        w.command()
            .args(["work", "export", run_id, "--state-dir"])
            .arg(&dir)
            .arg("--out")
            .arg(&file),
    );
    ops_support::code(&export, 0);
    let raw = fs::read_to_string(&file).unwrap();
    assert!(!raw.contains(OFFLINE_GOAL));
    assert!(!raw.contains("previous-launch"));
    assert!(!raw.contains(dir.to_string_lossy().as_ref()));
    let bundle = kiana_json::parse(&raw).unwrap();
    assert_eq!(bundle["payload"]["tickets"][0]["id"], id);
    assert_eq!(bundle["payload"]["attempts"], json!([]));
    assert_eq!(bundle["payload"]["totals"]["usageStatus"], "unknown");
    assert!(
        bundle["payload"]["finalReport"]["text"]
            .as_str()
            .unwrap()
            .contains("上限")
    );
    let verify = run_long(w.command().args(["work", "export", "--verify"]).arg(&file));
    ops_support::code(&verify, 0);
    let personal = run_long(w.command().args(["work", "export", run_id]));
    ops_support::code(&personal, 2);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let alias = w.root().join("alias");
        std::os::unix::fs::symlink(&dir, &alias).unwrap();
        let out = run_long(
            w.command()
                .args(["work", "export", run_id, "--state-dir"])
                .arg(alias),
        );
        ops_support::code(&out, 2);
    }
}
