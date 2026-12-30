#![cfg(unix)]

#[path = "u3_terminal_support/layout.rs"]
mod layout;
#[path = "u3_terminal_support/provider_login.rs"]
mod provider_login;
#[path = "u3_terminal_support/mod.rs"]
mod u3_terminal_support;

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use kiana_tui::text::{strip_terminal_sequences, visible_width};
use regex::Regex;
use serde_json::{Value, json};
use u3_terminal_support::{MODEL, Sandbox, Terminal, frames};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const UNUSED_PROVIDER: &str = "http://127.0.0.1:1/v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorDepth {
    Mono,
    Basic,
    Indexed,
    Rgb,
}

fn color_depth(frame: &str) -> ColorDepth {
    let sgr = Regex::new(r"\x1b\[([0-9;]*)m").unwrap();
    let truecolor = Regex::new(r"(^|;)(38|48|58);2;").unwrap();
    let indexed = Regex::new(r"(^|;)(38|48|58);5;").unwrap();
    let mut depth = ColorDepth::Mono;
    for group in sgr.captures_iter(frame) {
        let args = &group[1];
        if truecolor.is_match(args) {
            return ColorDepth::Rgb;
        }
        if indexed.is_match(args) {
            depth = ColorDepth::Indexed;
        } else if depth == ColorDepth::Mono
            && args.split(';').any(|code| {
                matches!(
                    code.parse::<u8>(),
                    Ok(30..=37 | 40..=47 | 90..=97 | 100..=107)
                )
            })
        {
            depth = ColorDepth::Basic;
        }
    }
    depth
}

fn terminal_profile(
    fixture: &Sandbox,
    term: &str,
    colorterm: Option<&str>,
    no_color: bool,
) -> Command {
    let mut cmd = fixture.interactive();
    cmd.args(["--tui-mode", "regular"]).env("TERM", term);
    match colorterm {
        Some(value) => cmd.env("COLORTERM", value),
        None => cmd.env_remove("COLORTERM"),
    };
    if no_color {
        cmd.env("NO_COLOR", "1");
    }
    cmd
}

#[test]
fn agent_composer_follows_system_language_without_explicit_preferences() {
    for (language, prompt, actions) in [
        ("en_US.UTF-8", "Describe a task", "Search commands or enter"),
        ("zh_CN.UTF-8", "描述任务或提问", "搜索命令或直接输入"),
        ("C", "Describe a task", "Search commands or enter"),
    ] {
        let fixture = Sandbox::new(UNUSED_PROVIDER);
        let mut cmd = terminal_profile(&fixture, "xterm-256color", Some("truecolor"), false);
        cmd.env_remove("KIANA_LANG").env("LANG", language);
        let mut terminal = Terminal::spawn(cmd, 100, 30);
        terminal.wait_for(prompt, |output| {
            frames(output).any(|frame| frame.contains(MODEL) && frame.contains(prompt))
        });
        terminal.output.clear();
        terminal.send("\x1bk");
        terminal.wait_for_text(actions);
        terminal.output.clear();
        terminal.send("\x1b");
        terminal.wait_for_text(prompt);
        terminal.quit();
    }
}

#[test]
fn terminal_color_width_and_palette_matrix() {
    use ColorDepth::{Basic, Indexed, Mono, Rgb};

    let fixture = Sandbox::new(UNUSED_PROVIDER);
    for (name, term, colorterm, no_color, columns, rows, expected_depth) in [
        (
            "truecolor",
            "xterm-256color",
            Some("truecolor"),
            false,
            100,
            30,
            Rgb,
        ),
        ("16 colors", "xterm", None, false, 100, 30, Basic),
        (
            "NO_COLOR",
            "xterm-256color",
            Some("truecolor"),
            true,
            100,
            30,
            Mono,
        ),
        ("dumb", "dumb", None, false, 100, 30, Mono),
        (
            "narrow 60×20",
            "xterm-256color",
            Some("truecolor"),
            false,
            60,
            20,
            Rgb,
        ),
        (
            "tmux",
            "tmux-256color",
            Some("truecolor"),
            false,
            100,
            30,
            Indexed,
        ),
        (
            "screen",
            "screen-256color",
            Some("truecolor"),
            false,
            100,
            30,
            Indexed,
        ),
    ] {
        let cmd = terminal_profile(&fixture, term, colorterm, no_color);
        let mut terminal = Terminal::spawn(cmd, columns, rows);
        terminal.first_frame();
        {
            let output = String::from_utf8_lossy(&terminal.output);
            let frame = frames(&output)
                .find(|frame| frame.contains("描述任务或提问"))
                .expect("composer frame");
            assert_eq!(color_depth(frame), expected_depth, "{name}");
            // The final cursor visibility escape is a DEC private mode, not
            // part of the text measured by visible_width.
            let painted = frame.strip_suffix("\x1b[?25h").expect("visible caret");
            let content: Vec<_> = painted.split("\x1b[2K").skip(1).collect();
            assert_eq!(
                content.len(),
                usize::from(rows),
                "paint every row for {name}"
            );
            for (i, line) in content.iter().enumerate() {
                assert!(
                    visible_width(line) < usize::from(columns),
                    "row {} exceeded the {columns}-column PTY margin for {name}: {line:?}",
                    i + 1
                );
            }
        }
        terminal.output.clear();
        terminal.send("\x1bk"); // Legacy Alt+K.
        terminal.wait_for_text("搜索命令或直接输入");
        terminal.wait_for_text("/model");
        terminal.output.clear();
        terminal.send("\x1b");
        terminal.wait_for_text("描述任务或提问");
        assert!(!String::from_utf8_lossy(&terminal.output).contains("\x1b[?1049h"));
        terminal.send("继续输入");
        terminal.wait_for_text("继续输入");
        terminal.output.clear();
        terminal.send("\x03");
        terminal.wait_for_text("描述任务或提问");
        terminal.quit();
        println!("terminal profile {name} ({term}, {columns}×{rows}): {expected_depth:?}");
    }
}

#[test]
fn cjk_composer_repositions_visible_hardware_cursor_by_display_columns() {
    let fixture = Sandbox::new(UNUSED_PROVIDER);
    let mut terminal = Terminal::spawn(
        terminal_profile(&fixture, "xterm-256color", Some("truecolor"), false),
        60,
        20,
    );
    terminal.first_frame();
    terminal.output.clear();
    // One ASCII and two double-width characters precede B.
    terminal.send("A界文B");
    // At 60 columns the Kiana composer uses a one-cell inset and " › ".
    assert_cjk_cursor(&mut terminal, "A界文B", 11);

    // Legacy Left crosses B, then a second Left crosses a full-width character.
    terminal.output.clear();
    terminal.send("\x1b[D");
    terminal.wait_for("cursor left across ASCII", |output| {
        output.contains(&cursor_at(10))
    });
    terminal.output.clear();
    terminal.send("\x1b[D");
    terminal.wait_for("cursor left across CJK", |output| {
        output.contains(&cursor_at(8))
    });
    terminal.output.clear();
    terminal.send("\x1b[3~");
    assert_cjk_cursor(&mut terminal, "A界B", 8);
    terminal.output.clear();
    terminal.send("\x03");
    terminal.wait_for_text("描述任务或提问");
    terminal.quit();
}

fn cursor_at(column: usize) -> String {
    format!(";{column}H\x1b[?25h")
}

fn assert_cjk_cursor(terminal: &mut Terminal, text: &str, column: usize) {
    let position = cursor_at(column);
    terminal.wait_for(text, |output| {
        frames(output).any(|frame| {
            frame.split("\x1b[2K").skip(1).any(|line| {
                let plain = strip_terminal_sequences(line);
                plain.starts_with(&format!("  › {text}")) && visible_width(line) == 58
            }) && frame.contains(&position)
        })
    });
}

const DENY_REASON: &str = "keep the workspace unchanged";

fn completion(request: &Request) -> ResponseTemplate {
    let body: Value = request.body_json().expect("completion request JSON");
    let follow_up = body["messages"]
        .as_array()
        .expect("completion messages")
        .iter()
        .any(|message| message["role"] == "tool");
    let (delta, reason) = if follow_up {
        (json!({"content": "Denial received by provider."}), "stop")
    } else {
        (
            json!({
                "tool_calls": [{
                    "index": 0,
                    "id": "call_terminal_matrix",
                    "type": "function",
                    "function": {
                        "name": "bash",
                        "arguments": kiana_json::stringify(&json!({"command": "printf ran > must-not-run.txt"}))
                    }
                }]
            }),
            "tool_calls",
        )
    };
    completion_chunk(delta, reason)
}

fn completion_chunk(delta: Value, reason: &str) -> ResponseTemplate {
    let chunk = json!({
        "id": "chatcmpl-terminal",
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_csi_u_tab_rejects_approval_with_feedback() {
    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(completion)
        .expect(2)
        .mount(&provider)
        .await;
    let fixture = Sandbox::new(&format!("{}/v1", provider.uri()));
    let mut cmd = terminal_profile(&fixture, "xterm-256color", None, false);
    cmd.env("TERM_PROGRAM", "Apple_Terminal");
    let mut terminal = Terminal::spawn(cmd, 100, 30);
    terminal.wait_for("keyboard protocol probe", |output| {
        output.contains("\x1b[c")
    });
    // A legacy DA1 response acknowledges the terminal without reporting any CSI-u flags.
    terminal.send("\x1b[?1;2c");
    terminal.wait_for("legacy keyboard fallback", |output| {
        output.contains("\x1b[>4;2m")
    });
    terminal.first_frame();
    terminal.submit("Request a shell action");
    terminal.wait_for_text("Tab 填写拒绝理由");
    // Typing in the main composer keeps keys routed to the draft for 700ms.
    std::thread::sleep(Duration::from_millis(800));
    terminal.send("\t");
    terminal.wait_for_text("Enter 拒绝并发送理由");
    terminal.submit(DENY_REASON);
    terminal.wait_for_text("Denial received by provider.");
    assert!(!fixture.project().join("must-not-run.txt").exists());
    terminal.quit();

    let requests = provider
        .received_requests()
        .await
        .expect("provider traffic");
    assert_eq!(
        requests.len(),
        2,
        "initial completion and denied tool follow-up"
    );
    let data: Value = requests.last().unwrap().body_json().unwrap();
    let tool = data["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["role"] == "tool")
        .expect("denied tool result");
    assert!(
        kiana_json::stringify(&tool["content"]).contains(DENY_REASON),
        "provider did not receive the user's feedback: {tool}"
    );
}

fn outside_read_args(tool: &str, target: &str) -> Value {
    match tool {
        "read" => json!({"path": target}),
        "grep" => json!({"pattern": "OUTSIDE_NEEDLE", "path": target}),
        "find" => json!({"pattern": "*.txt", "path": target}),
        _ => json!({"path": target}),
    }
}

fn scripted_completion(
    first: (&'static str, Value),
    second: Option<(&'static str, Value)>,
    final_text: &str,
) -> impl Fn(&Request) -> ResponseTemplate + Send + Sync + 'static {
    let final_text = final_text.to_owned();
    move |request: &Request| {
        let body: Value = request.body_json().expect("completion request JSON");
        let tool_results = body["messages"]
            .as_array()
            .expect("completion messages")
            .iter()
            .filter(|message| message["role"] == "tool")
            .count();
        let next_call = match tool_results {
            0 => Some(&first),
            1 => second.as_ref(),
            _ => None,
        };
        match next_call {
            Some((name, args)) => completion_chunk(
                json!({
                    "tool_calls": [{
                        "index": 0,
                        "id": format!("call_outside_{tool_results}"),
                        "type": "function",
                        "function": {"name": name, "arguments": kiana_json::stringify(args)}
                    }]
                }),
                "tool_calls",
            ),
            None => completion_chunk(json!({"content": final_text}), "stop"),
        }
    }
}

fn workspace_sandbox(provider_uri: &str) -> Sandbox {
    let fixture = Sandbox::new(&format!("{provider_uri}/v1"));
    let settings = json!({
        "permissions": {"mode": "workspace"},
        "showHardwareCursor": true
    });
    std::fs::write(
        fixture.agent_file("settings.json"),
        kiana_json::stringify(&settings),
    )
    .expect("workspace settings");
    fixture
}

async fn run_outside_tool_once(
    tool: &'static str,
    args: Value,
    user_text: &str,
    expected_card_label: &str,
    keys_after_card: &str,
    final_text: &str,
) -> Vec<Value> {
    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(scripted_completion((tool, args), None, final_text))
        .expect(2)
        .mount(&provider)
        .await;
    let fixture = workspace_sandbox(&provider.uri());
    let mut terminal = Terminal::spawn(fixture.interactive(), 100, 30);
    terminal.first_frame();
    terminal.submit(user_text);
    terminal.wait_for_text("只读这个文件");
    terminal.wait_for_text("本会话可以读这个文件夹");
    terminal.wait_for_text(expected_card_label);
    terminal.choose(keys_after_card, "只读这个文件");
    terminal.wait_for_text(final_text);
    terminal.quit();

    let requests = provider
        .received_requests()
        .await
        .expect("provider traffic");
    let last: Value = requests.last().unwrap().body_json().unwrap();
    last["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .cloned()
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outside_read_prompts_in_real_terminal() {
    let target_dir = tempfile::tempdir().unwrap();
    let target = target_dir.path().join("alpha.txt");
    std::fs::write(&target, "ALPHA_OUTSIDE_BODY").unwrap();
    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(scripted_completion(
            ("read", outside_read_args("read", &target.to_string_lossy())),
            None,
            "READ_APPROVED_DONE",
        ))
        .expect(2)
        .mount(&provider)
        .await;
    let fixture = workspace_sandbox(&provider.uri());
    let mut terminal = Terminal::spawn(fixture.interactive(), 100, 30);
    terminal.first_frame();
    terminal.submit("read outside file");
    terminal.wait_for_text("只读这个文件");
    assert!(
        !String::from_utf8_lossy(&terminal.output).contains("Permission denied by the user"),
        "must prompt before reporting denial"
    );
    terminal.choose("1", "只读这个文件");
    terminal.wait_for_text("READ_APPROVED_DONE");
    terminal.quit();
    let requests = provider.received_requests().await.unwrap();
    let last: Value = requests.last().unwrap().body_json().unwrap();
    let content = kiana_json::stringify(&last["messages"]);
    assert!(content.contains("ALPHA_OUTSIDE_BODY"), "{content}");
    assert!(
        !content.contains("Permission denied by the user"),
        "{content}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outside_grep_prompts_in_real_terminal() {
    let target_dir = tempfile::tempdir().unwrap();
    std::fs::write(target_dir.path().join("log.txt"), "OUTSIDE_NEEDLE here").unwrap();
    let tools = run_outside_tool_once(
        "grep",
        outside_read_args("grep", &target_dir.path().to_string_lossy()),
        "grep outside",
        "将读取工作区以外的路径。",
        "1",
        "GREP_APPROVED_DONE",
    )
    .await;
    let content = kiana_json::stringify(&json!(tools));
    assert!(content.contains("OUTSIDE_NEEDLE here"), "{content}");
    assert!(!content.contains("Permission denied"), "{content}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outside_find_prompts_in_real_terminal() {
    let target_dir = tempfile::tempdir().unwrap();
    std::fs::write(target_dir.path().join("findme_unique.txt"), "find body").unwrap();
    let tools = run_outside_tool_once(
        "find",
        outside_read_args("find", &target_dir.path().to_string_lossy()),
        "find outside",
        "将读取工作区以外的路径。",
        "1",
        "FIND_APPROVED_DONE",
    )
    .await;
    let content = kiana_json::stringify(&json!(tools));
    assert!(content.contains("findme_unique.txt"), "{content}");
    assert!(!content.contains("Permission denied"), "{content}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outside_ls_prompts_in_real_terminal() {
    let target_dir = tempfile::tempdir().unwrap();
    std::fs::write(target_dir.path().join("ls_entry_unique.txt"), "ls body").unwrap();
    let tools = run_outside_tool_once(
        "ls",
        outside_read_args("ls", &target_dir.path().to_string_lossy()),
        "ls outside",
        "将读取工作区以外的路径。",
        "1",
        "LS_APPROVED_DONE",
    )
    .await;
    let content = kiana_json::stringify(&json!(tools));
    assert!(content.contains("ls_entry_unique.txt"), "{content}");
    assert!(!content.contains("Permission denied"), "{content}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outside_directory_grant_and_mentioned_label_in_real_terminal() {
    let outside = tempfile::tempdir().unwrap();
    let a = outside.path().join("first_mentioned.txt");
    let b = outside.path().join("second_same_dir.txt");
    std::fs::write(&a, "FIRST_MENTIONED_BODY").unwrap();
    std::fs::write(&b, "SECOND_SAME_DIR_BODY").unwrap();
    let a_str = a.to_string_lossy().into_owned();
    let b_str = b.to_string_lossy().into_owned();

    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(scripted_completion(
            ("read", json!({"path": a_str})),
            Some(("read", json!({"path": b_str}))),
            "BOTH_READS_DONE",
        ))
        .expect(3)
        .mount(&provider)
        .await;
    let fixture = workspace_sandbox(&provider.uri());
    let mut terminal = Terminal::spawn(fixture.interactive(), 100, 30);
    terminal.first_frame();
    terminal.submit(&format!("请读一下 {a_str}"));
    terminal.wait_for_text("你提到的文件");
    terminal.wait_for_text("本会话可以读这个文件夹");
    terminal.choose("2", "本会话可以读这个文件夹");
    terminal.wait_for_text("BOTH_READS_DONE");
    terminal.quit();

    let requests = provider.received_requests().await.unwrap();
    assert_eq!(requests.len(), 3);
    let last: Value = requests.last().unwrap().body_json().unwrap();
    let contents: Vec<String> = last["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "tool")
        .map(|message| kiana_json::stringify(&message["content"]))
        .collect();
    assert_eq!(contents.len(), 2, "{contents:?}");
    assert!(contents[0].contains("FIRST_MENTIONED_BODY"), "{contents:?}");
    assert!(contents[1].contains("SECOND_SAME_DIR_BODY"), "{contents:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outside_read_escape_rejects_and_stops_turn_in_real_terminal() {
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("cancel_me.txt");
    std::fs::write(&target, "OUTSIDE_READ_SECRET_845").unwrap();
    let target_str = target.to_string_lossy().into_owned();

    let provider = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(scripted_completion(
            ("read", json!({"path": target_str})),
            None,
            "NEXT_STEP_DONE",
        ))
        .expect(2)
        .mount(&provider)
        .await;
    let fixture = workspace_sandbox(&provider.uri());
    let mut terminal = Terminal::spawn(fixture.interactive(), 100, 30);
    terminal.first_frame();
    terminal.submit("read outside and cancel");
    terminal.wait_for_text("只读这个文件");
    terminal.output.clear();
    terminal.send("\x1b");
    // 验证同一完成帧中的目标、拒绝状态、本轮停止和可用输入框。
    // 收起的工具输出只显示末尾几行，完整拒绝文本另在模型历史中验证。
    terminal.wait_for("rejected outside read and stopped turn", |output| {
        frames(output).any(|frame| {
            let plain = strip_terminal_sequences(frame);
            plain
                .lines()
                .any(|line| line.contains("cancel_me.txt") && line.contains("已拒绝"))
                && plain.contains("停在第 1 步")
                && plain.contains("本轮已停止")
                && plain.contains("描述任务或提问")
        })
    });
    assert_eq!(
        provider.received_requests().await.unwrap().len(),
        1,
        "Esc 拒绝后等待下一条用户指令，不能自动再请求模型"
    );
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "OUTSIDE_READ_SECRET_845"
    );
    // 光标回到输入框后，用户可以直接说下一步，不需要重新打开对话框。
    terminal.submit("continue after escape");
    terminal.wait_for_text("NEXT_STEP_DONE");
    terminal.quit();

    let requests = provider.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2, "Esc 拒绝后不应自动再请求模型");
    let first: Value = requests[0].body_json().unwrap();
    assert!(
        !kiana_json::stringify(&first["messages"]).contains("Permission denied"),
        "第一次请求发生在拒绝之前"
    );
    let last: Value = requests.last().unwrap().body_json().unwrap();
    let content = kiana_json::stringify(&last["messages"]);
    assert!(
        content.contains("Permission denied by the user."),
        "{content}"
    );
    assert!(content.contains("本轮已停止"), "{content}");
    assert!(
        !content.contains("Permission check was cancelled"),
        "{content}"
    );
    assert!(content.contains("continue after escape"), "{content}");
    assert!(!content.contains("OUTSIDE_READ_SECRET_845"), "{content}");
}

#[test]
#[ignore = "run alone so concurrent kiana processes do not keep the benchmark binary cached"]
fn compiled_binary_startup_latency() {
    let fixture = Sandbox::new(UNUSED_PROVIDER);
    let help = || {
        let mut command = fixture.command();
        command.arg("--help");
        let before = Instant::now();
        let output = command.output().expect("run compiled kiana --help");
        let elapsed = before.elapsed();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("Usage:"));
        elapsed
    };

    #[cfg(target_os = "linux")]
    {
        let mut cold_samples = Vec::new();
        for _ in 0..5 {
            let (resident, total) =
                executable_cache_pages().expect("inspect executable page cache");
            let elapsed = help();
            let label = if resident == 0 {
                cold_samples.push(elapsed);
                "cold"
            } else {
                "partially cached"
            };
            println!(
                "--help {label} (executable pages resident {resident}/{total}): {:.3} ms",
                elapsed.as_secs_f64() * 1000.0
            );
        }
        if cold_samples.is_empty() {
            println!("--help cold: no sample had an empty executable page cache");
        } else {
            report_samples("--help cold", cold_samples, 15.0);
        }
    }
    #[cfg(not(target_os = "linux"))]
    println!("--help cold: unavailable (executable cache residency probe requires Linux)");

    help();
    report_samples("--help warm", (0..10).map(|_| help()).collect(), 15.0);

    let mut first_frames = Vec::new();
    for _ in 0..5 {
        let fresh = Sandbox::new(UNUSED_PROVIDER);
        let mut terminal = Terminal::spawn(fresh.interactive(), 100, 30);
        first_frames.push(terminal.first_frame());
        terminal.quit();
    }
    report_samples("TUI first frame", first_frames, 100.0);
}

fn report_samples(label: &str, mut samples: Vec<Duration>, target_ms: f64) {
    samples.sort_unstable();
    let millis: Vec<f64> = samples
        .into_iter()
        .map(|duration| duration.as_secs_f64() * 1000.0)
        .collect();
    let middle = millis.len() / 2;
    let median = (millis[(millis.len() - 1) / 2] + millis[middle]) / 2.0;
    println!("{label}: median {median:.3} ms, target < {target_ms} ms, samples {millis:.3?}");
}

#[cfg(target_os = "linux")]
fn executable_cache_pages() -> std::io::Result<(usize, usize)> {
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;
    use u3_terminal_support::BINARY;

    let binary = File::open(BINARY)?;
    // The executable may have been linked immediately before this benchmark.
    binary.sync_all()?;
    let bytes = binary.metadata()?.len() as usize;
    // SAFETY: fadvise accesses only the open executable's file range.
    let error = unsafe { libc::posix_fadvise(binary.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    if error != 0 {
        return Err(io::Error::from_raw_os_error(error));
    }
    // SAFETY: this mapping is read-only metadata for mincore; it is never dereferenced.
    let mapping = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            bytes,
            libc::PROT_NONE,
            libc::MAP_SHARED,
            binary.as_raw_fd(),
            0,
        )
    };
    if mapping == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: sysconf accepts the constant page-size selector.
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    assert!(page_size > 0);
    let mut pages = vec![0u8; bytes.div_ceil(page_size as usize)];
    // SAFETY: the address is page aligned and pages has one byte per mapped page.
    let result = unsafe { libc::mincore(mapping, bytes, pages.as_mut_ptr()) };
    let probe_error = (result != 0).then(io::Error::last_os_error);
    // SAFETY: release the mapping obtained above.
    assert_eq!(unsafe { libc::munmap(mapping, bytes) }, 0);
    if let Some(error) = probe_error {
        return Err(error);
    }
    Ok((
        pages.iter().filter(|page| **page & 1 != 0).count(),
        pages.len(),
    ))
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

fn slow_command(pids: &Path, late: &Path) -> String {
    format!(
        "sleep 2 &\nchild=$!\nprintf '%s %s\\n' \"$$\" \"$child\" > '{}'\nwait \"$child\"\nprintf late > '{}'",
        pids.display(),
        late.display()
    )
}

fn process_is_running(pid: i32) -> bool {
    #[cfg(target_os = "linux")]
    {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        let Some((_, tail)) = stat.rsplit_once(')') else {
            return false;
        };
        !matches!(tail.trim_start().chars().next(), Some('Z' | 'X' | 'x'))
    }
    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: signal 0 only probes whether the process still exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }
}

fn wait_until_gone(pids: &[i32], timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if pids.iter().all(|pid| !process_is_running(*pid)) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_for_pids(terminal: &mut Terminal, path: &Path) -> (i32, i32) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(text) = std::fs::read_to_string(path) {
            let mut fields = text.split_whitespace();
            if let (Some(shell), Some(child)) = (fields.next(), fields.next())
                && let (Ok(shell), Ok(child)) = (shell.parse::<i32>(), child.parse::<i32>())
            {
                return (shell, child);
            }
        }
        assert!(
            Instant::now() < deadline,
            "command did not write pids; recent output: {:?}",
            String::from_utf8_lossy(&terminal.output[terminal.output.len().saturating_sub(4096)..])
        );
        terminal.pump(Duration::from_millis(20));
    }
}

async fn assert_tui_signal_stops_command(signal: Option<i32>) {
    let provider = MockServer::start().await;
    let fixture = bypass_sandbox(&provider.uri());
    let sessions = tempfile::tempdir().expect("session directory");
    let pids = fixture.project().join("tui-pids.txt");
    let late = fixture.project().join("tui-late.txt");
    let command = slow_command(&pids, &late);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(scripted_completion(
            ("bash", json!({"command": command})),
            None,
            "TUI_DONE",
        ))
        .mount(&provider)
        .await;
    let mut terminal =
        Terminal::spawn_controlling(interactive_session(&fixture, sessions.path(), &[]), 100, 30);
    terminal.first_frame();
    terminal.submit("run slow command");
    let (shell, child) = wait_for_pids(&mut terminal, &pids);
    let started = Instant::now();
    match signal {
        Some(signal) => terminal.signal(signal),
        None => terminal.close_master(),
    }
    let status = terminal.wait_exit(Duration::from_secs(15));
    assert!(status.success(), "terminal did not exit cleanly: {status}");
    assert!(
        !fixture.agent_file("terminals").exists(),
        "foreground fixture must not launch a terminal broker"
    );
    assert!(
        wait_until_gone(&[shell, child], Duration::from_secs(1)),
        "command or child survived signal {signal:?}: shell={shell} child={child}"
    );
    let remaining = Duration::from_millis(2600).saturating_sub(started.elapsed());
    std::thread::sleep(remaining);
    assert!(
        !late.exists(),
        "command kept running after signal {signal:?}"
    );
    drop(terminal);

    let mut resumed = Terminal::spawn(
        interactive_session(&fixture, sessions.path(), &["--continue"]),
        100,
        30,
    );
    resumed.wait_for_text("上次在这里中断");
    resumed.quit();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interactive_sighup_stops_running_command_and_records_interruption() {
    assert_tui_signal_stops_command(Some(libc::SIGHUP)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interactive_sigterm_stops_running_command_and_records_interruption() {
    assert_tui_signal_stops_command(Some(libc::SIGTERM)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interactive_window_close_stops_running_command_and_records_interruption() {
    assert_tui_signal_stops_command(None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn headless_pty_ctrl_c_stops_command_and_continue_shows_interruption() {
    let provider = MockServer::start().await;
    let fixture = bypass_sandbox(&provider.uri());
    let sessions = tempfile::tempdir().expect("session directory");
    let pids = fixture.project().join("headless-pids.txt");
    let late = fixture.project().join("headless-late.txt");
    let command = slow_command(&pids, &late);
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(scripted_completion(
            ("bash", json!({"command": command})),
            None,
            "HEADLESS_DONE",
        ))
        .mount(&provider)
        .await;
    let mut cmd = fixture.command();
    cmd.args([
        "--yes",
        "--model",
        &format!("fixture/{MODEL}"),
        "--session-dir",
    ]);
    cmd.arg(sessions.path());
    cmd.args(["-p", "run slow command"]);
    let mut terminal = Terminal::spawn_controlling(cmd, 100, 30);
    let (shell, child) = wait_for_pids(&mut terminal, &pids);
    let started = Instant::now();
    terminal.send("\x03");
    let status = terminal.wait_exit(Duration::from_secs(15));
    assert_eq!(
        status.code(),
        Some(130),
        "recent output: {:?}",
        String::from_utf8_lossy(&terminal.output[terminal.output.len().saturating_sub(4096)..])
    );
    assert!(
        wait_until_gone(&[shell, child], Duration::from_secs(1)),
        "command or child survived Ctrl+C: shell={shell} child={child}"
    );
    let remaining = Duration::from_millis(2600).saturating_sub(started.elapsed());
    std::thread::sleep(remaining);
    assert!(!late.exists(), "command kept running after Ctrl+C");
    drop(terminal);

    let mut resumed = Terminal::spawn(
        interactive_session(&fixture, sessions.path(), &["--continue"]),
        100,
        30,
    );
    resumed.wait_for_text("上次在这里中断");
    resumed.quit();
}
