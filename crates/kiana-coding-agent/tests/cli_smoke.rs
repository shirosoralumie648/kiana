//! `test/args.test.ts` 的 CLI 冒烟面 + `docs/wiki/reference/spec/ca-cli.md` §3.1/§3.2 的进程级行为。
//!
//! TS 没有同名测试文件（`--version`/`--help`/未知选项由 `args.test.ts` 与 `stdout-cleanliness`
//! 覆盖）；Rust 侧按 §7「CLI 端到端」把二进制的退出码与逐字 stdout/stderr 固定下来。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use kiana_coding_agent::cli::args::{DiagnosticKind, parse_args};
use kiana_coding_agent::package_manager_cli::{
    ConfigRoute, PackageCommandOptions, UpdateTarget, classify_config_invocation,
    parse_package_command,
};

/// 一次子进程运行的结果。
struct ChildResult {
    code: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl ChildResult {
    fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

fn package_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root")
}

fn create_workspace() -> PathBuf {
    let root = tempfile::tempdir().expect("temp dir").keep();
    fs::create_dir_all(root.join("agent")).expect("agent dir");
    fs::create_dir_all(root.join("project")).expect("project dir");
    root
}

fn run_cli(
    binary: &str,
    args: &[&str],
    root: &Path,
    envs: &[(&str, &str)],
    name: &str,
) -> ChildResult {
    let stdout_path = root.join(format!("{name}.out"));
    let stderr_path = root.join(format!("{name}.err"));
    let stdout = fs::File::create(&stdout_path).expect("stdout file");
    let stderr = fs::File::create(&stderr_path).expect("stderr file");
    let mut command = Command::new(binary);
    command
        .args(args)
        .current_dir(root.join("project"))
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", root)
        .env("KIANA_CODING_AGENT_DIR", root.join("agent"))
        .env("KIANA_PACKAGE_DIR", package_root())
        .env("KIANA_SKIP_VERSION_CHECK", "1")
        .env("KIANA_OFFLINE", "1")
        .env("FORCE_COLOR", "0")
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr));
    for (key, value) in envs {
        command.env(key, value);
    }
    let mut child = command.spawn().expect("spawn kiana");
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait") {
            break status;
        }
        if started.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("kiana did not exit within 10s");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    ChildResult {
        code: status.code().unwrap_or(-1),
        stdout: fs::read(&stdout_path).unwrap_or_default(),
        stderr: fs::read(&stderr_path).unwrap_or_default(),
    }
}

#[test]
fn print_mode_work_command_reports_state_without_a_model_request() {
    let root = create_workspace();
    let binary = env!("CARGO_BIN_EXE_kiana");

    let list = run_cli(binary, &["--print", "/work list"], &root, &[], "work-list");
    assert_eq!(list.code, 0, "stderr: {}", list.stderr_text());
    assert_eq!(
        list.stdout_text(),
        "Work ledger is not enabled for this session.\n"
    );
    assert!(list.stderr_text().is_empty(), "{}", list.stderr_text());

    let status = run_cli(binary, &["--print", "/work"], &root, &[], "work-status");
    assert_eq!(status.code, 0, "stderr: {}", status.stderr_text());
    assert_eq!(status.stdout_text(), "Active work: (none)\n");
    assert!(status.stderr_text().is_empty(), "{}", status.stderr_text());

    let usage = run_cli(
        binary,
        &["--print", "/work bogus"],
        &root,
        &[],
        "work-usage",
    );
    assert_eq!(usage.code, 1, "stderr: {}", usage.stderr_text());
    assert!(usage.stdout_text().is_empty(), "{}", usage.stdout_text());
    assert_eq!(
        usage.stderr_text().trim(),
        kiana_session::panel_commands::WORK_COMMAND_USAGE
    );
    let help = usage.stderr_text();
    assert!(help.starts_with("Usage: /work [home | team "));
    for command in [
        "evidence-preview",
        "watch <ticket>",
        "run-log <work>",
        "deny <approvalId>",
    ] {
        assert!(help.contains(command), "missing {command} in CLI help");
    }
}

#[test]
fn headless_doctor_dispatches_to_the_diagnostic_hook() {
    let root = create_workspace();
    let binary = env!("CARGO_BIN_EXE_kiana");
    for args in [
        &["--mode", "json", "/doctor --json --offline"][..],
        &[
            "-p",
            "--model",
            "openai/gpt-4o-mini",
            "/doctor --json --offline",
        ][..],
    ] {
        let result = run_cli(binary, args, &root, &[], "doctor-hook");
        let stdout = result.stdout_text();
        let report =
            kiana_json::parse(stdout.lines().last().unwrap_or_default()).unwrap_or_else(|error| {
                panic!(
                    "{error}; exit={}, stdout={}, stderr={}",
                    result.code,
                    result.stdout_text(),
                    result.stderr_text()
                );
            });
        let report = match report["result"].as_str() {
            Some(doctor_result) => {
                assert_eq!(report["type"], "result");
                assert_eq!(report["num_turns"], 0);
                kiana_json::parse(doctor_result.trim()).unwrap()
            }
            None => report,
        };
        assert!(report["checks"].is_array(), "{report}");
    }

    let human = run_cli(
        binary,
        &["-p", "--model", "openai/gpt-4o-mini", "/doctor"],
        &root,
        &[],
        "doctor-human",
    );
    assert!(
        human.stdout_text().starts_with("Kiana doctor (read-only)"),
        "{}",
        human.stderr_text()
    );
}

#[test]
fn version_prints_the_release_and_exits_zero() {
    let root = create_workspace();
    let result = run_cli(
        env!("CARGO_BIN_EXE_kiana"),
        &["--version"],
        &root,
        &[],
        "version",
    );
    assert_eq!(result.code, 0);
    assert_eq!(
        result.stdout_text(),
        concat!(env!("CARGO_PKG_VERSION"), "\n")
    );
    assert_eq!(result.stderr_text(), "");
}

#[test]
fn help_matches_the_checked_in_golden_on_stdout() {
    let root = create_workspace();
    let result = run_cli(env!("CARGO_BIN_EXE_kiana"), &["--help"], &root, &[], "help");
    assert_eq!(result.code, 0);
    assert_eq!(
        result.stdout_text(),
        include_str!("golden/help.txt"),
        "help text differs from the Kiana golden"
    );
    assert_eq!(
        result.stderr_text(),
        "",
        "help must not write anything to stderr"
    );
}

#[test]
fn help_is_grouped_and_full_reference_is_available_without_startup() {
    let root = create_workspace();
    let short = run_cli(
        env!("CARGO_BIN_EXE_kiana"),
        &["--help"],
        &root,
        &[],
        "short-help",
    );
    let text = short.stdout_text();
    assert!(text.lines().count() < 80);
    for key in [
        "常用",
        "配置",
        "Work",
        "诊断",
        "kiana auth device-code",
        "kiana login --device-code",
    ] {
        assert!(text.contains(key), "missing {key} in {text}");
    }
    let full = run_cli(
        env!("CARGO_BIN_EXE_kiana"),
        &["--help=full"],
        &root,
        &[],
        "full-help",
    );
    assert_eq!(full.code, 0);
    assert!(full.stdout_text().contains("Environment Variables:"));
    assert!(full.stdout_text().contains("--permission-prompt-tool"));
    assert!(full.stderr_text().is_empty());
}

#[test]
fn plain_metadata_ignores_corrupt_auth_and_skips_migrations() {
    let root = create_workspace();
    let agent = root.join("agent");
    let auth = agent.join("auth.json");
    fs::write(&auth, "{invalid auth").expect("corrupt auth");
    fs::create_dir(agent.join("tools")).expect("legacy tools");
    let legacy_tool = agent.join("tools/rg");
    fs::write(&legacy_tool, "legacy binary").expect("legacy tool");
    fs::create_dir(agent.join("extensions")).expect("extensions");
    fs::write(
        agent.join("extensions/broken.ts"),
        "this is intentionally invalid TypeScript;",
    )
    .expect("broken extension");

    for binary in [env!("CARGO_BIN_EXE_kiana"), env!("CARGO_BIN_EXE_kiana-rpc")] {
        for (flag, expected) in [
            ("--version", concat!(env!("CARGO_PKG_VERSION"), "\n")),
            ("--help", include_str!("golden/help.txt")),
        ] {
            let start = Instant::now();
            let result = run_cli(
                binary,
                &[flag],
                &root,
                &[("NODE_EXTRA_CA_CERTS", "nonexistent-ca.pem")],
                "fast-metadata",
            );
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "{binary} {flag} was slow"
            );
            assert_eq!(result.code, 0, "{binary} {flag}: {}", result.stderr_text());
            assert_eq!(result.stdout_text(), expected, "{binary} {flag}");
            assert!(result.stderr.is_empty(), "{binary} {flag}");
        }
    }

    assert!(legacy_tool.is_file());
    assert!(!agent.join("bin").exists());
    assert!(!agent.join("logs").exists());
    assert_eq!(fs::read_to_string(auth).expect("auth"), "{invalid auth");
}

#[test]
fn unknown_option_is_reported_on_stderr_with_exit_one() {
    let root = create_workspace();
    let result = run_cli(
        env!("CARGO_BIN_EXE_kiana"),
        &["--bogus"],
        &root,
        &[],
        "unknown",
    );
    assert_eq!(result.code, 1);
    assert!(result.stdout.is_empty(), "stdout must stay empty");
    // TS 的 stderr 恰好只有这一行；逐字比较可以暴露启动期多出的 panic/扩展错误。
    assert_eq!(
        result.stderr_text(),
        "Error: Unknown option: --bogus\n",
        "stderr must match TS exactly"
    );
}

#[test]
fn no_config_with_value_exits_one() {
    let root = create_workspace();
    let agent = root.join("agent");
    let settings = agent.join("settings.json");
    let legacy = kiana_json::stringify(&serde_json::json!({
        "apiKeys": {"anthropic": "sk-test"},
    }));
    fs::write(&settings, &legacy).expect("legacy settings fixture");
    for flag in ["--no-config=true", "--no-config=false", "--no-config="] {
        let result = run_cli(
            env!("CARGO_BIN_EXE_kiana"),
            &[flag],
            &root,
            &[],
            "no-config-value",
        );
        assert_eq!(result.code, 1, "{flag}");
        assert!(result.stdout.is_empty(), "{flag}");
        assert_eq!(
            result.stderr_text(),
            "Error: --no-config does not take a value\n",
            "{flag}"
        );
        assert_eq!(fs::read(&settings).unwrap(), legacy.as_bytes());
        assert!(
            !agent.join("auth.json").exists(),
            "{flag}: settings migration ran"
        );
    }
}

/// 回归：迁移阶段的 Node fs 异常在 kiana-rpc 里同样必须映射为 `Error: <message>` + 退出码 1。
///
/// TS 的 `rpc-entry.ts` 不调用 `setupCli()`，但仍然没有 catch `main()` 的错误：迁移抛出的
/// 同步 fs 异常会作为 Node 未捕获异常打印并以 1 退出。Rust 侧若忘记安装
/// `install_fatal_startup_panic_hook`，同样的场景会以 101 退出并打印 `Box<dyn Any>`。
#[cfg(unix)]
#[test]
fn rpc_binary_maps_fatal_startup_errors_to_node_style_exit() {
    use std::os::unix::fs::PermissionsExt;

    let root = create_workspace();
    let agent = root.join("agent");
    fs::write(
        agent.join("settings.json"),
        r#"{"apiKeys":{"anthropic":"sk-test"}}"#,
    )
    .expect("legacy settings");

    let original_permissions = fs::metadata(&agent).expect("stat agent dir").permissions();
    let mut read_only = original_permissions.clone();
    read_only.set_mode(0o555);
    fs::set_permissions(&agent, read_only).expect("chmod agent dir");

    // root 无视目录权限（测试也可能以 root 运行）：此时该回归无法复现，跳过断言。
    let probe = agent.join(".write-probe");
    if fs::write(&probe, b"x").is_ok() {
        let _ = fs::remove_file(&probe);
        fs::set_permissions(&agent, original_permissions).expect("restore agent dir");
        return;
    }

    let result = run_cli(
        env!("CARGO_BIN_EXE_kiana-rpc"),
        &[],
        &root,
        &[],
        "rpc-fatal",
    );
    fs::set_permissions(&agent, original_permissions).expect("restore agent dir");

    assert_eq!(result.code, 1, "exit code must be Node's 1, not Rust's 101");
    assert!(result.stdout.is_empty());
    let stderr = result.stderr_text();
    assert!(
        !stderr.contains("panicked"),
        "panic leaked to stderr: {stderr}"
    );
    let auth_json = agent.join("auth.json");
    assert_eq!(
        stderr,
        format!(
            "Error: EACCES: permission denied, open '{}'\n",
            auth_json.display()
        )
    );
}

#[test]
fn rpc_mode_rejects_file_arguments() {
    let root = create_workspace();
    let file = root.join("prompt.txt");
    fs::write(&file, "hello").expect("write file");
    let file_arg = format!("@{}", file.to_string_lossy());
    let result = run_cli(
        env!("CARGO_BIN_EXE_kiana"),
        &["--mode", "rpc", &file_arg],
        &root,
        &[],
        "rpc-file",
    );
    assert_eq!(result.code, 1);
    assert!(result.stdout.is_empty());
    assert_eq!(
        result.stderr_text(),
        "Error: @file arguments are not supported in RPC mode\n"
    );
}

#[test]
fn json_mode_help_keeps_stdout_empty_and_prints_usage_on_stderr() {
    let root = create_workspace();
    let result = run_cli(
        env!("CARGO_BIN_EXE_kiana"),
        &["--mode", "json", "--help"],
        &root,
        &[],
        "json-help",
    );
    assert_eq!(result.code, 0);
    assert!(result.stdout.is_empty(), "stdout must stay empty");
    assert!(result.stderr_text().contains("Usage:"));
    assert!(
        !result.stderr_text().contains("panicked at"),
        "stderr was: {}",
        result.stderr_text()
    );
}

#[test]
fn rpc_binary_prints_the_same_version() {
    let root = create_workspace();
    let result = run_cli(
        env!("CARGO_BIN_EXE_kiana-rpc"),
        &["--version"],
        &root,
        &[],
        "rpc-version",
    );
    assert_eq!(result.code, 0);
    assert_eq!(
        result.stdout_text(),
        concat!(env!("CARGO_PKG_VERSION"), "\n")
    );
    assert_eq!(result.stderr_text(), "");
}

/// Protocol stdout remains empty when `--resume` has no terminal to open the
/// selector on: the text session list is written to stderr instead of TUI frames.
#[test]
fn resume_with_closed_stdin_exits_zero_and_keeps_protocol_stdout_clean() {
    let root = create_workspace();
    let result = run_cli(
        env!("CARGO_BIN_EXE_kiana"),
        &["--mode", "json", "--resume"],
        &root,
        &[],
        "json-resume-eof",
    );
    assert_eq!(result.code, 0, "stdin EOF must exit 0 like Node");
    assert!(result.stdout.is_empty(), "protocol stdout must stay empty");
    let stderr = result.stderr_text();
    assert!(
        stderr.contains("No sessions"),
        "the text session list must be written to stderr while stdout is taken over: {stderr}"
    );
    assert!(
        stderr.contains("kiana --session <id>"),
        "the list must tell the user how to open a session: {stderr}"
    );
    assert!(
        !stderr.contains('\x1b'),
        "non-terminal output must not contain terminal control sequences: {stderr}"
    );
    assert!(
        !stderr.contains("panicked"),
        "unexpected panic on stderr: {stderr}"
    );
}

/// `--mode rpc` 与 json 同样接管 stdout：`--resume` 的文字会话清单也必须进 stderr。
#[test]
fn rpc_resume_with_closed_stdin_exits_zero_and_keeps_protocol_stdout_clean() {
    let root = create_workspace();
    let result = run_cli(
        env!("CARGO_BIN_EXE_kiana"),
        &["--mode", "rpc", "--resume"],
        &root,
        &[],
        "rpc-resume-eof",
    );
    assert_eq!(result.code, 0, "stdin EOF must exit 0 like Node");
    assert!(result.stdout.is_empty(), "protocol stdout must stay empty");
    let stderr = result.stderr_text();
    assert!(stderr.contains("No sessions"), "{stderr}");
    assert!(!stderr.contains('\x1b'), "{stderr}");
}

/// 两个资源配置入口在 stdout 不是终端时输出纯文字清单，不打开 TUI。
///
/// 只有旧入口 `config` 在 stderr 打印弃用提示；stdout 是文字清单，不含屏幕控制序列。
#[test]
fn config_with_closed_stdin_prints_text_listing() {
    for (command, stderr) in [
        (
            "config",
            "\"kiana config\" is deprecated; use \"kiana packages\"\n",
        ),
        ("packages", ""),
    ] {
        let root = create_workspace();
        let result = run_cli(env!("CARGO_BIN_EXE_kiana"), &[command], &root, &[], command);
        assert_eq!(result.code, 0, "{command}: stdin EOF must exit 0 like Node");
        assert_eq!(result.stderr_text(), stderr, "{command}");
        let stdout = result.stdout_text();
        assert!(stdout.contains("Global resources:"), "{command}: {stdout}");
        assert!(stdout.contains("Extensions:"), "{command}: {stdout}");
        assert!(stdout.contains("[x] llama.cpp"), "{command}: {stdout}");
        assert!(
            !stdout.contains("Project resources:"),
            "{command}: empty project must not repeat global resources: {stdout}"
        );
        assert!(
            !result.stdout.contains(&0x1b),
            "{command}: non-terminal output must not contain terminal control sequences"
        );
    }
}

/// 非终端下 `kiana packages` 列出全局与项目资源（项目通过 `--approve` 受信）。
#[test]
fn packages_with_closed_stdin_lists_resources() {
    let root = create_workspace();
    let global_ext = root.join("agent/extensions/global.ts");
    fs::create_dir_all(global_ext.parent().expect("global ext parent")).expect("global ext dir");
    fs::write(&global_ext, "export default {};\n").expect("write global ext");
    let project_ext = root.join("project/.kiana/extensions/project.ts");
    fs::create_dir_all(project_ext.parent().expect("project ext parent")).expect("project ext dir");
    fs::write(&project_ext, "export default {};\n").expect("write project ext");

    let result = run_cli(
        env!("CARGO_BIN_EXE_kiana"),
        &["packages", "--approve"],
        &root,
        &[],
        "packages-listing",
    );
    assert_eq!(result.code, 0, "{}", result.stderr_text());
    assert_eq!(result.stderr_text(), "");
    let stdout = result.stdout_text();
    assert!(stdout.contains("Global resources:"), "{stdout}");
    assert!(stdout.contains("Project resources:"), "{stdout}");
    assert!(stdout.contains("[x] global.ts"), "{stdout}");
    assert!(stdout.contains("[x] project.ts"), "{stdout}");
    let global_ext_text = global_ext.to_string_lossy().into_owned();
    assert!(stdout.contains(&global_ext_text), "{stdout}");
    assert!(
        !result.stdout.contains(&0x1b),
        "non-terminal output must not contain terminal control sequences"
    );
}

/// 回归（`main.ts:299-336`）：空串 `--session` 在 TS 里是假值，等价于未提供；它不能触发
/// `--fork` / `--session-id` 的冲突错误。
/// 回归：会话目录创建失败时，`Error: <message>` 必须是 Node/libuv 的 fs 文案
/// （`ENOTDIR: not a directory, mkdir '<dir>'`），而不是 Rust 的
/// `Not a directory (os error 20)`。TS 把 `mkdirSync` 的异常原样抛出，CLI 打印它。
#[test]
fn session_directory_creation_errors_use_node_fs_messages() {
    let root = create_workspace();
    let blocker = root.join("blocker");
    fs::write(&blocker, "not a directory").expect("blocker file");
    let session_dir = format!("{}/sessions", blocker.to_string_lossy());
    let result = run_cli(
        env!("CARGO_BIN_EXE_kiana"),
        &["--session-dir", &session_dir, "-p"],
        &root,
        &[],
        "session-dir-error",
    );
    assert_eq!(result.code, 1);
    assert!(result.stdout.is_empty(), "stdout must stay empty");
    assert_eq!(
        result.stderr_text(),
        format!("Error: ENOTDIR: not a directory, mkdir '{session_dir}'\n")
    );
}

#[test]
fn empty_session_value_is_falsy_for_conflict_validation() {
    let root = create_workspace();

    // `--fork <path> --session ''`：不报冲突，直接走 fork 路径（文件无效 → 退出 1）。
    let fork = run_cli(
        env!("CARGO_BIN_EXE_kiana"),
        &["--fork", "/nope/missing.jsonl", "--session", "", "-p"],
        &root,
        &[],
        "empty-session-fork",
    );
    assert_eq!(fork.code, 1);
    assert_eq!(
        fork.stderr_text(),
        "Error: Cannot fork: source session file is empty or invalid: /nope/missing.jsonl\n"
    );

    // `--session-id abc --session ''`：不报冲突，进入“创建新会话”的警告路径。
    let session_id = run_cli(
        env!("CARGO_BIN_EXE_kiana"),
        &["--session-id", "abc", "--session", "", "--help"],
        &root,
        &[],
        "empty-session-id",
    );
    assert_eq!(session_id.code, 0);
    assert!(
        !session_id.stderr_text().contains("cannot be combined"),
        "empty --session must not conflict: {}",
        session_id.stderr_text()
    );
}

#[tokio::test]
async fn acp_stdio_negotiates_and_creates_fresh_workspace_sessions() {
    use serde_json::{Value, json};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::time::timeout;

    let root = tempfile::tempdir().unwrap();
    let agent_dir = root.path().join("agent");
    let workspace = root.path().join("workspace");
    fs::create_dir(&agent_dir).unwrap();
    fs::create_dir(&workspace).unwrap();
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_kiana"))
        .args(["--acp", "--offline", "--no-config", "--no-mcp", "-ne"])
        .current_dir(root.path())
        .env_clear()
        .env("HOME", root.path())
        .env("KIANA_CODING_AGENT_DIR", &agent_dir)
        .env("KIANA_PACKAGE_DIR", package_root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut replies = Vec::new();
    for (id, method, params) in [
        (
            1,
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": {}}),
        ),
        (
            2,
            "session/new",
            json!({"cwd": "relative", "mcpServers": []}),
        ),
        (
            3,
            "session/new",
            json!({"cwd": workspace, "mcpServers": []}),
        ),
        (
            4,
            "session/new",
            json!({"cwd": workspace, "mcpServers": []}),
        ),
    ] {
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let frame = kiana_json::stringify_native(&request);
        stdin.write_all(frame.as_bytes()).await.unwrap();
        stdin.write_all(b"\n").await.unwrap();
        let line = timeout(Duration::from_secs(10), stdout.next_line())
            .await
            .expect("ACP response timed out")
            .unwrap()
            .expect("ACP stdout closed");
        let reply: Value = kiana_json::parse_native(&line).expect("ACP protocol-only stdout");
        assert_eq!(reply["id"], id);
        replies.push(reply);
    }
    drop(stdin);
    let output = timeout(Duration::from_secs(10), child.wait_with_output())
        .await
        .expect("ACP process did not exit")
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    assert_eq!(replies[0]["result"]["protocolVersion"], 1);
    assert!(replies[1]["error"].is_object());
    let first = replies[2]["result"]["sessionId"].as_str().expect(&errors);
    let second = replies[3]["result"]["sessionId"].as_str().expect(&errors);
    assert_ne!(first, second);
}

/// I-05：`--serve` 的真实产品路径。启动二进制 → 读取监听地址 → HTTP `/healthz` 与
/// `/events/latest` → SIGINT 走 dispose 并以 0 退出。
#[cfg(unix)]
#[test]
fn serve_mode_serves_health_and_events_then_shuts_down_on_sigint() {
    match std::net::TcpListener::bind("127.0.0.1:0") {
        Ok(_) => {
            exercise_daemon(false);
            exercise_daemon(true);
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            assert_ne!(
                std::env::var("KIANA_TEST_REQUIRE_DAEMON_SOCKET").as_deref(),
                Ok("1"),
                "The required daemon TCP listener could not bind: {error}",
            );
            let root = create_workspace();
            let daemon = run_cli(
                env!("CARGO_BIN_EXE_kiana"),
                &["--serve", "--serve-control"],
                &root,
                &[],
                "serve-denied",
            );
            let stderr = daemon.stderr_text();
            assert_eq!(daemon.code, 1, "{stderr}");
            assert!(stderr.contains("failed to start daemon"), "{stderr}");
            assert!(!stderr.contains("Daemon pairing code"), "{stderr}");
        }
        Err(error) => panic!("Cannot open a loopback TCP listener: {error}"),
    }
}

#[cfg(unix)]
fn exercise_daemon(control: bool) {
    use std::io::{Read, Write};
    use std::net::TcpStream;

    let root = create_workspace();
    let stdout_path = root.join("serve.out");
    let stderr_path = root.join("serve.err");
    let stdout = fs::File::create(&stdout_path).expect("stdout file");
    let stderr = fs::File::create(&stderr_path).expect("stderr file");
    let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
    command.args(["--serve", "--serve-token", "cli-smoke-token"]);
    if control {
        command.arg("--serve-control");
    }
    let mut child = command
        .current_dir(root.join("project"))
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", &root)
        .env("KIANA_CODING_AGENT_DIR", root.join("agent"))
        .env("KIANA_PACKAGE_DIR", package_root())
        .env("KIANA_SKIP_VERSION_CHECK", "1")
        .env("KIANA_OFFLINE", "1")
        .env("FORCE_COLOR", "0")
        .env("TERM", "dumb")
        .stdin(Stdio::piped())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .expect("spawn kiana --serve");

    let started = Instant::now();
    let address = loop {
        let text = fs::read_to_string(&stderr_path).unwrap_or_default();
        if let Some(index) = text.find("Daemon listening on http://") {
            let rest = &text[index + "Daemon listening on http://".len()..];
            let address = rest.split_whitespace().next().expect("address").to_string();
            break address;
        }
        if let Some(status) = child.try_wait().expect("wait") {
            panic!(
                "daemon exited before listening: {status:?}\nstderr={}",
                fs::read_to_string(&stderr_path).unwrap_or_default()
            );
        }
        if started.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "daemon did not start within 10s; stderr={}",
                fs::read_to_string(&stderr_path).unwrap_or_default()
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    };

    let exchange = |method: &str, path: &str, headers: &str, body: &str| {
        let mut stream = TcpStream::connect(&address).expect("connect daemon");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}",
            body.len(),
        )
        .expect("write request");
        let mut response = Vec::new();
        stream.read_to_end(&mut response).expect("read response");
        String::from_utf8_lossy(&response).into_owned()
    };

    let health = exchange("GET", "/healthz", "", "");
    assert!(health.starts_with("HTTP/1.1 200"), "{health}");
    assert!(health.ends_with("ok"), "{health}");

    let latest = exchange(
        "GET",
        "/events/latest?limit=5",
        "Authorization: Bearer cli-smoke-token\r\n",
        "",
    );
    assert!(latest.starts_with("HTTP/1.1 200"), "{latest}");
    let body = latest.split("\r\n\r\n").nth(1).expect("body");
    let value: serde_json::Value = serde_json::from_str(body).expect("latest json");
    assert!(value["events"].is_array(), "latest payload: {value}");

    let stderr = fs::read_to_string(&stderr_path).unwrap();
    let code = stderr
        .lines()
        .find_map(|line| line.strip_prefix("Daemon pairing code (valid for 60 seconds): "));
    assert_eq!(code.is_some(), control, "{stderr}");
    let headers = format!("Origin: http://{address}\r\nContent-Type: application/json\r\n");
    if let Some(code) = code {
        let pairing = exchange(
            "POST",
            "/pair",
            &headers,
            &format!(r#"{{"code":"{code}"}}"#),
        );
        assert!(pairing.starts_with("HTTP/1.1 200"), "{pairing}");
        let (response_headers, body) = pairing.split_once("\r\n\r\n").unwrap();
        let cookie = response_headers
            .lines()
            .find_map(|line| line.strip_prefix("set-cookie: "))
            .and_then(|value| value.split(';').next())
            .expect("pairing response cookie");
        let body = kiana_json::parse_native(body).unwrap();
        let client_id = body["result"]["client_id"].as_str().unwrap();
        let headers = format!("{headers}X-Kiana-Client: {client_id}\r\nCookie: {cookie}\r\n");
        let hello = exchange(
            "POST",
            "/rpc",
            &headers,
            r#"{"v":1,"schema_version":3,"id":"hello","method":"hello","params":{"protocol":{"min":1,"max":1},"protocol_schema":{"min":3,"max":3},"client":{"purpose":"daemon-rpc"}}}"#,
        );
        assert!(hello.starts_with("HTTP/1.1 200"), "{hello}");
        let snapshot = exchange(
            "POST",
            "/rpc",
            &headers,
            r#"{"v":1,"schema_version":3,"id":"snapshot","method":"foreground.snapshot","params":{}}"#,
        );
        assert!(snapshot.starts_with("HTTP/1.1 200"), "{snapshot}");
        let (_, body) = snapshot.split_once("\r\n\r\n").unwrap();
        let snapshot = kiana_json::parse_native(body).unwrap();
        assert!(snapshot["result"]["session_id"].is_string(), "{snapshot}");
    } else {
        let absent = exchange("POST", "/pair", &headers, "{}");
        assert!(absent.starts_with("HTTP/1.1 404"), "{absent}");
    }

    // SIGINT：daemon 必须走 dispose 路径并正常退出。
    // SAFETY: `child.id()` 是仍然存活的子进程 pid；只发送 SIGINT。
    let result = unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    assert_eq!(result, 0, "failed to send SIGINT");
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait after SIGINT") {
            break status;
        }
        if started.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("daemon did not exit after SIGINT");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(0), "SIGINT must exit cleanly");
    let stderr_text = fs::read_to_string(&stderr_path).unwrap_or_default();
    assert!(
        stderr_text.contains("Daemon shutting down."),
        "stderr: {stderr_text}"
    );
}

/// S0-A 产品入口：没有权限配置的默认会话必须报告 `workspace` 模式，而不是 `off`。
#[test]
fn print_mode_reports_the_default_workspace_permission_mode() {
    let root = create_workspace();
    let binary = env!("CARGO_BIN_EXE_kiana");
    let permissions = run_cli(
        binary,
        &["--print", "/permissions"],
        &root,
        &[],
        "permissions",
    );
    assert_eq!(permissions.code, 0, "stderr: {}", permissions.stderr_text());
    let text = permissions.stdout_text();
    assert!(
        text.contains("mode: workspace"),
        "default session must expose the workspace engine: {text}"
    );
    assert!(
        text.contains("workspace roots:"),
        "workspace roots must be reported: {text}"
    );

    // 显式 off 仍然是唯一的关闭方式。
    let off = run_cli(
        binary,
        &["--print", "/permissions"],
        &root,
        &[("KIANA_PERMISSIONS", "off")],
        "permissions-off",
    );
    assert_eq!(off.code, 0, "stderr: {}", off.stderr_text());
    assert!(
        off.stdout_text().contains("mode: off"),
        "explicit off must keep the legacy no-engine behaviour: {}",
        off.stdout_text()
    );
}

const HELP_GOLDEN: &str = include_str!("golden/help.txt");
const HELP_SECTIONS: [&str; 3] = ["常用", "配置", "诊断"];
const HELP_VERSION_MARKER: &[&str] = &[env!("CARGO_PKG_VERSION")];
const HELP_ARGUMENT_ERROR_MARKERS: &[&str] = &[
    "Unknown option",
    "Unknown argument",
    "Unexpected argument",
    "Missing value for",
    "Usage:",
    "unknown doctor argument",
    "Standalone update options",
    "cannot be combined",
    "Invalid stats argument",
    "Unknown subcommand",
    "unexpected argument",
    "未知选项",
    "未知子命令",
    "Error: a sessions subcommand is required",
];

#[derive(Clone, Copy)]
enum HelpCode {
    Exact(i32),
    OneOf(&'static [i32]),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HelpSetup {
    Plain,
    FileCredentials,
}

#[derive(Clone, Copy)]
struct HelpCase {
    args: &'static [&'static str],
    code: HelpCode,
    stdout: &'static [&'static str],
    stderr: &'static [&'static str],
    setup: HelpSetup,
}

struct HelpPattern {
    pattern: &'static str,
    parse_only: bool,
    cases: Vec<HelpCase>,
}

impl HelpCase {
    fn expect_stdout(self, markers: &'static [&'static str]) -> Self {
        Self {
            stdout: markers,
            ..self
        }
    }

    fn expect_stderr(self, markers: &'static [&'static str]) -> Self {
        Self {
            stderr: markers,
            ..self
        }
    }

    fn with_setup(self, setup: HelpSetup) -> Self {
        Self { setup, ..self }
    }
}

fn parse_only(pattern: &'static str, args: &'static [&'static str]) -> HelpPattern {
    HelpPattern {
        pattern,
        parse_only: true,
        cases: vec![exec_case(args, 0)],
    }
}

fn exec_case(args: &'static [&'static str], code: i32) -> HelpCase {
    HelpCase {
        args,
        code: HelpCode::Exact(code),
        stdout: &[],
        stderr: &[],
        setup: HelpSetup::Plain,
    }
}

fn exec_any_case(args: &'static [&'static str], codes: &'static [i32]) -> HelpCase {
    HelpCase {
        args,
        code: HelpCode::OneOf(codes),
        ..exec_case(args, 0)
    }
}

fn run_cases(pattern: &'static str, cases: Vec<HelpCase>) -> HelpPattern {
    HelpPattern {
        pattern,
        parse_only: false,
        cases,
    }
}

/// 从 `golden/help.txt` 的“常用”“配置”“诊断”三节提取命令模式。
///
/// 节标题行不缩进；命令行以 `  kiana` 开头，命令与说明之间至少两个空格。
/// 配置节里的全局选项行不以 `kiana` 开头，跳过；`Work` 节不属于本次检查范围。
fn help_command_patterns() -> Vec<String> {
    let mut section = "";
    let mut patterns = Vec::new();
    for line in HELP_GOLDEN.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() && !line.starts_with(' ') {
            section = trimmed;
            continue;
        }
        if !HELP_SECTIONS.contains(&section) || !line.starts_with("  kiana") {
            continue;
        }
        let Some(description_start) = trimmed.find("  ") else {
            continue;
        };
        let command = trimmed[..description_start].trim();
        for alternative in command.split(" / ") {
            let alternative = alternative.trim();
            let alternative = alternative
                .strip_prefix("kiana")
                .unwrap_or(alternative)
                .trim();
            patterns.push(alternative.to_string());
        }
    }
    patterns
}

/// 帮助里每条命令对应的安全调用方式与预期结果。
///
/// 会开 TUI、等输入或联网的命令只走到参数解析层；其余命令在隔离工作区里
/// 用只读参数（或离线必然快速失败的参数）真的执行一次。
fn help_pattern_table() -> Vec<HelpPattern> {
    vec![
        parse_only("", &[]),
        parse_only("--app agent", &["--app", "agent"]),
        parse_only("@README.md \"说明用法\"", &["@README.md", "说明用法"]),
        parse_only("-p \"检查变更\"", &["-p", "检查变更"]),
        parse_only("-c", &["-c"]),
        run_cases(
            "-r",
            vec![exec_case(&["-r"], 0).expect_stderr(&["No sessions", "kiana --session <id>"])],
        ),
        parse_only("terminal --name dev", &["terminal", "--name", "dev"]),
        run_cases(
            "sessions list",
            vec![exec_case(&["sessions", "list"], 0).expect_stdout(&["No sessions"])],
        ),
        run_cases(
            "--version",
            vec![exec_case(&["--version"], 0).expect_stdout(HELP_VERSION_MARKER)],
        ),
        run_cases(
            "--list-models [关键词]",
            vec![exec_case(&["--list-models"], 0)],
        ),
        run_cases(
            "auth login --provider <名称>",
            vec![
                exec_case(&["auth", "login", "--provider", "anthropic"], 1)
                    .expect_stderr(&["no tty: pass --api-key-stdin"])
                    .with_setup(HelpSetup::FileCredentials),
            ],
        ),
        run_cases(
            "auth device-code",
            vec![exec_case(&["auth", "device-code"], 1).expect_stderr(&[
                "Cloud connection is disabled in offline mode",
                "Turn off offline mode and try again.",
            ])],
        ),
        run_cases(
            "login --device-code",
            vec![exec_case(&["login", "--device-code"], 1).expect_stderr(&[
                "Cloud connection is disabled in offline mode",
                "Turn off offline mode and try again.",
            ])],
        ),
        run_cases(
            "config get <键>",
            vec![exec_case(&["config", "get", "telemetry.product"], 0)],
        ),
        run_cases(
            "config set telemetry.product true|false",
            vec![
                exec_case(&["config", "set", "telemetry.product", "true"], 0)
                    .expect_stdout(&["telemetry.product = true"]),
                exec_case(&["config", "set", "telemetry.product", "false"], 0)
                    .expect_stdout(&["telemetry.product = false"]),
            ],
        ),
        run_cases(
            "mcp list",
            vec![exec_case(&["mcp", "list"], 0).expect_stdout(&["No MCP servers configured."])],
        ),
        run_cases(
            "ide install jetbrains",
            vec![
                exec_case(&["ide", "install", "jetbrains", "--yes"], 0)
                    .expect_stdout(&["状态：新增"]),
            ],
        ),
        run_cases(
            "ide uninstall jetbrains",
            vec![exec_case(&["ide", "uninstall", "jetbrains", "--yes"], 0)],
        ),
        parse_only("install <来源>", &["install", "some-source"]),
        run_cases(
            "packages",
            vec![exec_case(&["packages"], 0).expect_stdout(&[
                "Global resources:",
                "Extensions:",
                "[x] llama.cpp",
            ])],
        ),
        run_cases(
            "skill lint [路径…]",
            vec![exec_case(&["skill", "lint"], 0).expect_stdout(&["已检查 0 个技能"])],
        ),
        run_cases(
            "update --check",
            vec![
                exec_case(&["update", "--check"], 1)
                    .expect_stderr(&["Could not determine latest Kiana version"]),
            ],
        ),
        run_cases(
            "doctor [--json]",
            vec![exec_any_case(&["doctor", "--json"], &[0, 1])],
        ),
        run_cases(
            "doctor --bundle-preview",
            vec![exec_case(&["doctor", "--bundle-preview"], 0)],
        ),
        run_cases(
            "protocol assistants",
            vec![exec_case(&["protocol", "assistants"], 0).expect_stdout(&[
                "Codex CLI",
                "Claude Code",
                "Gemini CLI",
                "用量未知",
            ])],
        ),
        run_cases(
            "sessions doctor",
            vec![exec_case(&["sessions", "doctor"], 0).expect_stdout(&[
                "0 loadable, 0 with malformed lines, 0 invalid, 0 empty, 0 unreadable",
            ])],
        ),
        run_cases(
            "auth check --provider <名称>",
            vec![
                exec_case(&["auth", "check", "--provider", "anthropic"], 1)
                    .expect_stdout(&["not_ready"])
                    .with_setup(HelpSetup::FileCredentials),
            ],
        ),
        run_cases(
            "stats",
            vec![exec_case(&["stats"], 0).expect_stdout(&["0 sessions, 0 messages, 0 tokens"])],
        ),
        run_cases(
            "daemon --executor --allow-root <目录>",
            vec![
                exec_case(&["daemon", "--executor", "--allow-root", "{project}"], 2)
                    .expect_stderr(&["离线模式不能连接派工中继。"]),
            ],
        ),
        run_cases(
            "daemon status|pause|resume|stop",
            vec![
                exec_case(&["daemon", "status"], 0),
                exec_case(&["daemon", "pause"], 0).expect_stdout(&["已暂停接单"]),
                exec_case(&["daemon", "resume"], 0).expect_stdout(&["已解除接单暂停。"]),
                exec_case(&["daemon", "stop"], 0).expect_stdout(&["执行者未启动。"]),
            ],
        ),
        run_cases(
            "backup status|now|restore",
            vec![
                exec_case(&["backup", "status"], 0).expect_stdout(&["离线模式，未连接云端。"]),
                exec_case(&["backup", "now"], 1).expect_stderr(&["离线模式下不会上传或下载备份。"]),
                exec_case(&["backup", "restore"], 1)
                    .expect_stderr(&["离线模式下不会上传或下载备份。"]),
            ],
        ),
        run_cases(
            "telemetry show|clear",
            vec![
                exec_case(&["telemetry", "show"], 0).expect_stdout(&["[]"]),
                exec_case(&["telemetry", "clear"], 0).expect_stdout(&["已清空产品遥测队列。"]),
            ],
        ),
        parse_only("rpc", &["rpc"]),
        parse_only("host", &["host"]),
    ]
}

fn resolve_help_args(root: &Path, args: &[&str]) -> Vec<String> {
    let project = root.join("project");
    args.iter()
        .map(|arg| {
            if *arg == "{project}" {
                project.to_string_lossy().into_owned()
            } else {
                (*arg).to_string()
            }
        })
        .collect()
}

fn assert_no_package_parse_errors(pattern: &str, options: &PackageCommandOptions) {
    for (name, value) in [
        ("invalid_option", &options.invalid_option),
        ("invalid_argument", &options.invalid_argument),
        ("missing_option_value", &options.missing_option_value),
        ("conflicting_options", &options.conflicting_options),
    ] {
        assert!(value.is_none(), "{pattern}: {name} = {value:?}");
    }
}

fn assert_help_args_parse(pattern: &str, args: &[String]) {
    let parsed = parse_args(args);
    let errors: Vec<&str> = parsed
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.kind == DiagnosticKind::Error)
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert!(
        errors.is_empty(),
        "{pattern}: parse_args errors: {errors:?}"
    );
    match pattern {
        "update --check" => {
            let options = parse_package_command(args).expect("update package command");
            assert!(options.native_update.check, "{pattern}: --check missing");
            assert_eq!(
                options.update_target,
                Some(UpdateTarget::SelfOnly),
                "{pattern}"
            );
            assert_no_package_parse_errors(pattern, &options);
        }
        "install <来源>" => {
            let options = parse_package_command(args).expect("install package command");
            assert_eq!(options.source.as_deref(), Some("some-source"), "{pattern}");
            assert_no_package_parse_errors(pattern, &options);
        }
        "packages" => {
            assert!(
                matches!(
                    classify_config_invocation(args),
                    ConfigRoute::Packages {
                        local: false,
                        trust: None,
                        deprecated: false,
                    }
                ),
                "{pattern}: unexpected config route"
            );
        }
        _ => {}
    }
}

fn assert_help_case_runs(pattern: &str, case: &HelpCase, index: usize) {
    let root = create_workspace();
    if case.setup == HelpSetup::FileCredentials {
        fs::write(
            root.join("agent/settings.json"),
            r#"{"defaultProvider":"anthropic","credentials":{"store":"file"}}"#,
        )
        .expect("write settings");
    }
    let argv = resolve_help_args(&root, case.args);
    let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
    let result = run_cli(
        env!("CARGO_BIN_EXE_kiana"),
        &refs,
        &root,
        &[],
        &format!("help-{index}"),
    );
    let stdout = result.stdout_text();
    let stderr = result.stderr_text();
    match case.code {
        HelpCode::Exact(code) => assert_eq!(
            result.code, code,
            "{pattern}: stdout={stdout:?} stderr={stderr:?}"
        ),
        HelpCode::OneOf(codes) => assert!(
            codes.contains(&result.code),
            "{pattern}: exit {} not in {codes:?}; stdout={stdout:?} stderr={stderr:?}",
            result.code
        ),
    }
    for marker in case.stdout {
        assert!(
            stdout.contains(*marker),
            "{pattern}: stdout missing {marker:?}: {stdout}"
        );
    }
    for marker in case.stderr {
        assert!(
            stderr.contains(*marker),
            "{pattern}: stderr missing {marker:?}: {stderr}"
        );
    }
    for marker in HELP_ARGUMENT_ERROR_MARKERS {
        assert!(
            !stderr.contains(*marker),
            "{pattern}: argument error marker {marker:?} in stderr: {stderr}"
        );
    }
    assert!(
        !stdout.contains('\x1b') && !stderr.contains('\x1b'),
        "{pattern}: non-terminal output must not contain terminal control sequences"
    );
    assert!(
        !stdout.contains("panicked") && !stderr.contains("panicked"),
        "{pattern}: unexpected panic: stdout={stdout:?} stderr={stderr:?}"
    );
    if case.args == &["doctor", "--json"][..] {
        let value: serde_json::Value =
            serde_json::from_str(stdout.trim()).expect("doctor --json output");
        assert!(value["checks"].is_array(), "{pattern}: {stdout}");
    } else if case.args == &["doctor", "--bundle-preview"][..] {
        let value: serde_json::Value =
            serde_json::from_str(stdout.trim()).expect("doctor --bundle-preview output");
        assert_eq!(value["format"], "zip", "{pattern}: {stdout}");
        assert!(value["entries"].is_array(), "{pattern}: {stdout}");
    }
}

/// 帮助三节里列出的命令与测试表必须一一对应，新增命令不能漏测。
#[test]
fn help_golden_commands_are_all_covered() {
    let mut documented = help_command_patterns();
    documented.sort();
    let mut tested: Vec<String> = help_pattern_table()
        .iter()
        .map(|pattern| pattern.pattern.to_string())
        .collect();
    tested.sort();
    assert_eq!(documented.len(), 34, "documented: {documented:?}");
    assert_eq!(tested, documented);
}

/// 帮助里每条命令的示例参数都能通过参数解析层，不报参数错误。
#[test]
fn help_commands_parse_without_argument_errors() {
    for pattern in help_pattern_table() {
        assert!(!pattern.cases.is_empty(), "{}: no cases", pattern.pattern);
        for case in &pattern.cases {
            let argv = resolve_help_args(Path::new("help-root"), case.args);
            assert_help_args_parse(pattern.pattern, &argv);
        }
    }
}

/// 帮助里的每条命令都在隔离工作区里用安全参数真的执行一次，不报参数错误。
#[test]
fn help_commands_execute_without_argument_errors() {
    let mut index = 0;
    for pattern in help_pattern_table() {
        if pattern.parse_only {
            continue;
        }
        for case in &pattern.cases {
            assert_help_case_runs(pattern.pattern, case, index);
            index += 1;
        }
    }
}
