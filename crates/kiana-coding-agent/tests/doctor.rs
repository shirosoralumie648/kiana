//! `kiana doctor` 的进程级行为：只读、退出码与隐私边界。
//!
//! TS 没有 `doctor` 子命令；这些用例固定 `docs/guide/troubleshooting.md` 里描述的契约：
//! 全部 `OK`/`WARN` 退出 0、任一 `FAIL` 退出 1、运行时不创建日志/会话目录、任何凭据
//! 值都不出现在输出里。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use kiana_coding_agent::doctor::{CheckStatus, collect_checks, exit_code, render_json_report};
use kiana_config::logging::timestamp_now;
use kiana_config::settings::watch::{heartbeat_path, write_heartbeat};

/// 一次子进程运行的结果。
struct ChildResult {
    code: i32,
    stdout: String,
    stderr: String,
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

fn run_doctor(root: &Path, args: &[&str], name: &str) -> ChildResult {
    let stdout_path = root.join(format!("{name}.out"));
    let stderr_path = root.join(format!("{name}.err"));
    let stdout = fs::File::create(&stdout_path).expect("stdout file");
    let stderr = fs::File::create(&stderr_path).expect("stderr file");
    let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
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
        // 固定沙箱后端选择，避免测试机是否安装 bwrap 影响结果（单元测试覆盖各分支）。
        .env("KIANA_SANDBOX", "none")
        .env("FORCE_COLOR", "0")
        .env("TERM", "xterm-256color")
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr));
    let mut child = command.spawn().expect("spawn kiana");
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait") {
            break status;
        }
        if started.elapsed() > Duration::from_secs(10) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("kiana doctor did not exit within 10s");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    ChildResult {
        code: status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&fs::read(&stdout_path).unwrap_or_default()).into_owned(),
        stderr: String::from_utf8_lossy(&fs::read(&stderr_path).unwrap_or_default()).into_owned(),
    }
}

#[test]
fn doctor_reports_environment_and_exits_zero_in_a_clean_setup() {
    let root = create_workspace();
    let result = run_doctor(&root, &["doctor"], "clean");

    assert_eq!(
        result.code, 0,
        "stdout: {}\nstderr: {}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.starts_with("Kiana doctor (read-only)\n"),
        "unexpected stdout: {}",
        result.stdout
    );
    for expected in [
        "[OK]   version:",
        "[OK]   terminal:",
        "[OK]   settings.global:",
        "[OK]   settings.project:",
        "[OK]   models:",
        "[OK]   session_dir:",
        "[OK]   sandbox:",
        "[OK]   crashes:",
        "[OK]   logging:",
        "Summary:",
    ] {
        assert!(
            result.stdout.contains(expected),
            "missing {expected:?} in: {}",
            result.stdout
        );
    }
    // 干净的 agent 目录没有凭据：这是 WARN（可用但需要用户配置），不影响退出码。
    assert!(
        result.stdout.contains("[WARN] auth:") && result.stdout.contains("no provider credentials"),
        "unexpected stdout: {}",
        result.stdout
    );
    assert!(result.stderr.is_empty(), "stderr: {}", result.stderr);
}

#[test]
fn doctor_is_read_only_and_creates_no_logs_or_sessions() {
    let root = create_workspace();
    let agent = root.join("agent");
    let result = run_doctor(&root, &["doctor"], "readonly");
    assert_eq!(result.code, 0, "stderr: {}", result.stderr);

    assert!(
        !agent.join("logs").exists(),
        "doctor must not create the log directory"
    );
    assert!(
        !agent.join("sessions").exists(),
        "doctor must not create the session directory"
    );
    for file in ["settings.json", "models.json", "auth.json", "crashes.json"] {
        assert!(!agent.join(file).exists(), "doctor must not create {file}");
    }
}

#[test]
fn doctor_fails_with_exit_one_on_an_invalid_global_settings_file() {
    let root = create_workspace();
    fs::write(root.join("agent").join("settings.json"), "{broken").expect("write settings");

    let result = run_doctor(&root, &["doctor"], "invalid-settings");
    assert_eq!(result.code, 1, "stdout: {}", result.stdout);
    assert!(
        result.stdout.contains("[FAIL] settings.global:"),
        "unexpected stdout: {}",
        result.stdout
    );
    assert!(
        result.stdout.contains("Summary:") && result.stdout.contains("1 FAIL"),
        "summary should count the failure: {}",
        result.stdout
    );
}

#[test]
fn doctor_help_explains_usage_and_writes_nothing() {
    let root = create_workspace();
    let result = run_doctor(&root, &["doctor", "--help"], "help");
    assert_eq!(result.code, 0);
    assert!(
        result
            .stdout
            .contains("kiana doctor - read-only environment diagnostics")
    );
    assert!(result.stdout.contains("Usage:"));
    assert!(result.stdout.contains("Exit code: 0"));
    assert!(!root.join("agent").join("logs").exists());
}

#[test]
fn doctor_never_prints_credential_values() {
    let root = create_workspace();
    fs::write(
        root.join("agent").join("auth.json"),
        r#"{"anthropic":{"type":"api_key","key":"sk-doctor-secret-value"}}"#,
    )
    .expect("write auth");

    let result = run_doctor(&root, &["doctor"], "auth");
    assert_eq!(result.code, 0, "stderr: {}", result.stderr);
    assert!(
        !result.stdout.contains("sk-doctor-secret-value"),
        "doctor leaked a credential: {}",
        result.stdout
    );
    assert!(
        result.stdout.contains("1 provider entry configured"),
        "unexpected stdout: {}",
        result.stdout
    );
}

#[test]
fn doctor_never_echoes_file_content_from_parse_errors() {
    let root = create_workspace();
    // 两处错误都把 `!` 放在密钥结尾附近：未脱敏时 V8 的 excerpt 会包含 "secret" 片段。
    fs::write(
        root.join("agent").join("settings.json"),
        r#"{"mcpServers": {"srv": {"env": {"TOKEN": "sk-doctor-settings-secret" !}}}}"#,
    )
    .expect("write settings");
    fs::write(
        root.join("agent").join("models.json"),
        r#"{"providers": {"openai": {"apiKey": "sk-doctor-models-secret" !}}}"#,
    )
    .expect("write models");

    let result = run_doctor(&root, &["doctor"], "invalid-config-secrets");
    assert_eq!(result.code, 1, "stdout: {}", result.stdout);
    assert!(
        result.stdout.contains("[FAIL] settings.global:"),
        "unexpected stdout: {}",
        result.stdout
    );
    assert!(
        result.stdout.contains("[FAIL] models:"),
        "unexpected stdout: {}",
        result.stdout
    );
    for leaked in [
        "secret",
        "Unexpected token",
        "is not valid JSON",
        "TOKEN",
        "apiKey",
    ] {
        assert!(
            !result.stdout.contains(leaked),
            "doctor echoed {leaked:?} from a config file: {}",
            result.stdout
        );
    }
}

#[test]
fn doctor_rejects_unknown_arguments() {
    let root = create_workspace();
    let result = run_doctor(&root, &["doctor", "--bogus"], "unknown-arg");
    assert_eq!(result.code, 1);
    assert!(result.stdout.is_empty(), "stdout: {}", result.stdout);
    assert!(
        result.stderr.contains("unknown doctor argument: --bogus"),
        "stderr: {}",
        result.stderr
    );
    assert!(result.stderr.contains("Usage: kiana doctor [--help]"));
}

#[tokio::test]
async fn doctor_reports_config_audit_warn() {
    let root = tempfile::tempdir().unwrap();
    let agent = root.path().join("agent");
    let cwd = root.path().join("project");
    fs::create_dir(&agent).unwrap();
    fs::create_dir(&cwd).unwrap();
    fs::write(agent.join("settings.json"), r#"{"sessionDir":"sessions"}"#).unwrap();
    let audit = agent.join("audit");
    fs::write(&audit, "audit directory blocked").unwrap();

    let checks = collect_checks(&agent, &cwd).await;
    let check = checks
        .iter()
        .find(|check| check.name == "config.audit")
        .unwrap();
    assert_eq!(check.status, CheckStatus::Warn);
    assert_eq!(exit_code(&checks), 0, "{checks:?}");
    let report = kiana_json::parse(&render_json_report(&checks)).unwrap();
    assert_eq!(report["config"]["audit"]["status"], "warn");
    assert_eq!(
        fs::read_to_string(audit).unwrap(),
        "audit directory blocked"
    );
}

#[tokio::test]
async fn doctor_reports_missing_config_audit_as_ok() {
    let root = tempfile::tempdir().unwrap();
    let agent = root.path().join("agent");
    let cwd = root.path().join("project");
    fs::create_dir(&agent).unwrap();
    fs::create_dir(&cwd).unwrap();

    let checks = collect_checks(&agent, &cwd).await;
    let check = checks
        .iter()
        .find(|check| check.name == "config.audit")
        .unwrap();
    assert_eq!(check.status, CheckStatus::Ok);
    let report = kiana_json::parse(&render_json_report(&checks)).unwrap();
    assert_eq!(report["config"]["audit"]["status"], "ok");
    assert_eq!(report["config"]["audit"]["detail"], "no audit records yet");
    assert!(!agent.join("audit").exists());
}

#[test]
fn doctor_json_reports_checks_and_respects_mode_priority() {
    let root = create_workspace();
    let audit = root.join("agent/audit");
    fs::write(&audit, "audit directory blocked").unwrap();

    let json = run_doctor(&root, &["doctor", "--json"], "json");
    assert_eq!(json.code, 0, "{}", json.stderr);
    assert!(json.stderr.is_empty());
    assert_eq!(json.stdout.lines().count(), 1);
    let report = kiana_json::parse(&json.stdout).unwrap();
    assert_eq!(report["ok"], true);
    let checks = report["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 13);
    assert_eq!(checks[11]["name"], "config.audit");
    assert_eq!(checks[11]["status"], "warn");
    assert_eq!(report["config"]["audit"]["status"], "warn");
    assert_eq!(report["config"]["audit"]["detail"], checks[11]["detail"]);
    assert_eq!(checks[12]["name"], "config.watch");

    let env = run_doctor(&root, &["doctor", "--json", "--env"], "env-before-json");
    assert_eq!(env.code, 0, "{}", env.stderr);
    assert!(env.stdout.starts_with("NAME CLASS ORIGIN VALUE\n"));

    let help = run_doctor(
        &root,
        &["doctor", "--env", "--json", "--help"],
        "help-before-env",
    );
    assert_eq!(help.code, 0, "{}", help.stderr);
    assert!(help.stdout.contains("kiana doctor --json"));
    assert!(help.stdout.contains("Usage:"));
}

#[test]
fn doctor_reports_config_watch_from_heartbeat() {
    let root = create_workspace();
    let agent = root.join("agent");

    let check_watch = |name, status| {
        let result = run_doctor(&root, &["doctor", "--json"], name);
        assert_eq!(result.code, 0, "{name}: {}", result.stderr);
        let report = kiana_json::parse(&result.stdout).unwrap();
        let check = &report["checks"][12];
        assert_eq!(check["name"], "config.watch");
        assert_eq!(check["status"], status, "{name}");
        assert_eq!(report["config"]["watch"]["status"], status, "{name}");
        assert_eq!(report["config"]["watch"]["detail"], check["detail"]);
        report
    };

    let missing = check_watch("watch-missing", "warn");
    assert_eq!(
        missing["config"]["watch"]["detail"],
        "config watcher is not running (no heartbeat)"
    );
    assert!(!heartbeat_path(&agent).exists());

    let now = timestamp_now();
    write_heartbeat(&agent, &now, &now).unwrap();
    check_watch("watch-running", "ok");

    let past = "2000-01-01T00:00:00.000Z";
    write_heartbeat(&agent, past, past).unwrap();
    let stale = check_watch("watch-stale", "warn");
    assert_eq!(
        stale["checks"][12]["hint"],
        "start a session to refresh the config watcher"
    );
}
