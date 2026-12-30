//! `kiana doctor` 的进程级行为：只读、退出码与隐私边界。
//!
//! TS 没有 `doctor` 子命令；这些用例固定 `docs/wiki/user/troubleshooting.md` 里描述的契约：
//! 全部 `OK`/`WARN` 退出 0、任一 `FAIL` 退出 1、运行时不创建日志/会话目录、任何凭据
//! 值都不出现在输出里。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use kiana_coding_agent::doctor::{
    CheckStatus, collect_config_checks, exit_code, render_json_report,
};
use kiana_config::logging::timestamp_now;
use kiana_config::settings::ConfigLayerView;
use kiana_config::settings::watch::{heartbeat_path, write_heartbeat};
use kiana_config::trust::manager::ProjectTrustStore;
use serde_json::json;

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
    fs::create_dir_all(root.join("home")).expect("home dir");
    fs::create_dir_all(root.join("project")).expect("project dir");
    root
}

fn run_doctor(root: &Path, args: &[&str], name: &str) -> ChildResult {
    run_doctor_with_sandbox_env(root, args, name, Some("none"))
}

fn run_doctor_with_sandbox_env(
    root: &Path,
    args: &[&str],
    name: &str,
    backend: Option<&str>,
) -> ChildResult {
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
        .env("HOME", root.join("home"))
        .env("USERPROFILE", root.join("home"))
        .env("KIANA_CODING_AGENT_DIR", root.join("agent"))
        .env("KIANA_PACKAGE_DIR", package_root())
        .env("KIANA_SKIP_VERSION_CHECK", "1")
        .env("KIANA_OFFLINE", "1")
        .env("FORCE_COLOR", "0")
        .env("TERM", "xterm-256color")
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr));
    if let Some(backend) = backend {
        command.env("KIANA_SANDBOX", backend);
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
    assert!(
        result.stdout.contains("[OK]   auth:") && result.stdout.contains("未保存渠道密钥"),
        "unexpected stdout: {}",
        result.stdout
    );
    assert!(result.stderr.is_empty(), "stderr: {}", result.stderr);
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn default_install_has_no_setup_warnings_on_a_supported_host() {
    let root = create_workspace();
    let result = run_doctor_with_sandbox_env(&root, &["doctor", "--strict"], "first", None);
    // A host without a compatible backend must retain the actionable warning.
    if sandbox_line(&result).contains("available=true") {
        assert_eq!(result.code, 0, "{}", result.stdout);
        assert!(!result.stdout.contains("[WARN]"), "{}", result.stdout);
        assert!(
            sandbox_line(&result).contains("使用默认"),
            "{}",
            result.stdout
        );
    } else {
        assert_ne!(result.code, 0);
    }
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

#[test]
fn doctor_reports_config_audit_warn() {
    let root = tempfile::tempdir().unwrap();
    let agent = root.path().join("agent");
    let cwd = root.path().join("project");
    fs::create_dir(&agent).unwrap();
    fs::create_dir(&cwd).unwrap();
    fs::write(agent.join("settings.json"), r#"{"sessionDir":"sessions"}"#).unwrap();
    let audit = agent.join("audit");
    fs::write(&audit, "audit directory blocked").unwrap();

    let checks = collect_config_checks(&agent);
    let check = checks
        .iter()
        .find(|check| check.name == "config.audit")
        .unwrap();
    assert_eq!(check.status, CheckStatus::Warn);
    assert_eq!(exit_code(&checks), 0, "{checks:?}");
    let report =
        kiana_json::parse(&render_json_report(&checks, &ConfigLayerView::empty())).unwrap();
    assert_eq!(report["config"]["audit"]["status"], "warn");
    assert_eq!(
        fs::read_to_string(audit).unwrap(),
        "audit directory blocked"
    );
}

#[test]
fn doctor_reports_missing_config_audit_as_ok() {
    let root = tempfile::tempdir().unwrap();
    let agent = root.path().join("agent");
    let cwd = root.path().join("project");
    fs::create_dir(&agent).unwrap();
    fs::create_dir(&cwd).unwrap();

    let checks = collect_config_checks(&agent);
    let check = checks
        .iter()
        .find(|check| check.name == "config.audit")
        .unwrap();
    assert_eq!(check.status, CheckStatus::Ok);
    let report =
        kiana_json::parse(&render_json_report(&checks, &ConfigLayerView::empty())).unwrap();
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
    assert_eq!(checks.len(), 14);
    assert_eq!(checks[11]["name"], "updates");
    assert_eq!(checks[12]["name"], "telemetry");
    assert_eq!(checks[13]["name"], "work_protocol_fixture");
    assert_eq!(report["config"]["audit"]["status"], "warn");
    assert!(
        report["config"]["audit"]["detail"]
            .as_str()
            .unwrap()
            .contains("audit")
    );
    assert!(report["config"]["watch"]["status"].is_string());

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
        let check = &report["config"]["watch"];
        assert_eq!(check["status"], status, "{name}");
        assert!(check["detail"].is_string());
        report
    };

    let first = check_watch("watch-first-start", "ok");
    assert!(
        first["config"]["watch"]["detail"]
            .as_str()
            .unwrap()
            .contains("首次启动")
    );
    fs::create_dir_all(agent.join("sessions/project")).unwrap();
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
        stale["config"]["watch"]["hint"],
        "start a session to refresh the config watcher"
    );
}

#[test]
fn doctor_json_includes_config_layer_view() {
    assert!(
        !Path::new("/etc/kiana").exists(),
        "snapshot 假设主机没有 policy 目录"
    );
    let root = create_workspace();
    let root_str = root.to_str().expect("UTF-8 workspace");
    let user_settings = root.join("agent/settings.json");
    let project_settings = root.join("project/.kiana/settings.json");
    let user_text = kiana_json::stringify(&json!({"theme": "dark"}));
    let project_text = kiana_json::stringify(&json!({"theme": "light", "doctorUnknownKey": true}));
    fs::write(&user_settings, &user_text).expect("write user settings");
    fs::write(
        root.join("agent/auth.json"),
        kiana_json::stringify(&json!({
            "anthropic": {"type": "api_key", "key": "sk-layer-secret-value"},
        })),
    )
    .expect("write auth");
    fs::create_dir(root.join("project/.kiana")).expect("project settings directory");
    fs::write(&project_settings, &project_text).expect("write project settings");

    let json = run_doctor(&root, &["doctor", "--json"], "json-layers");
    assert_eq!(
        json.code, 0,
        "stdout: {}\nstderr: {}",
        json.stdout, json.stderr
    );
    assert!(json.stderr.is_empty());
    assert_eq!(json.stdout.lines().count(), 1);
    assert!(!json.stdout.contains("sk-layer-secret-value"));

    let report = kiana_json::parse(&json.stdout).unwrap();
    let object_keys = |value: &serde_json::Value| {
        value
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(object_keys(&report), ["ok", "checks", "config"]);
    assert_eq!(report["ok"], true);
    let config = &report["config"];
    assert_eq!(
        object_keys(config),
        ["fingerprint", "layers", "watch", "audit", "inactive"]
    );
    let layers = config["layers"].as_array().unwrap();
    assert_eq!(layers.len(), 11);
    assert_eq!(
        layers
            .iter()
            .map(|layer| layer["source"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "builtin",
            "env-default",
            "system",
            "managed",
            "enterprise",
            "user",
            "project",
            "local",
            "profile",
            "cli-flag",
            "session",
        ]
    );
    for layer in layers {
        assert_eq!(
            object_keys(layer),
            [
                "source",
                "path",
                "exists",
                "keys",
                "fingerprint",
                "strict",
                "applied",
                "diagnostics",
            ]
        );
        assert_eq!(layer["applied"], true);
        let source = layer["source"].as_str().unwrap();
        assert_eq!(
            layer["strict"],
            matches!(source, "system" | "managed" | "enterprise")
        );
        if !matches!(source, "user" | "project") {
            assert!(layer["path"].is_null(), "{source}");
            assert_eq!(layer["exists"], false, "{source}");
            assert_eq!(layer["keys"], 0, "{source}");
            assert!(layer["fingerprint"].is_null(), "{source}");
            assert_eq!(layer["diagnostics"], json!([]), "{source}");
        }
    }

    let user = &layers[5];
    assert_eq!(user["path"], user_settings.to_str().unwrap());
    assert_eq!(user["exists"], true);
    assert_eq!(user["keys"], 1);
    assert_eq!(user["diagnostics"], json!([]));

    let project = &layers[6];
    assert_eq!(project["path"], project_settings.to_str().unwrap());
    assert_eq!(project["exists"], true);
    assert_eq!(project["keys"], 2);
    let diagnostics = project["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 1);
    let diagnostic = &diagnostics[0];
    assert_eq!(
        object_keys(diagnostic),
        [
            "file", "line", "column", "keyPath", "code", "severity", "message"
        ]
    );
    assert_eq!(diagnostic["file"], project_settings.to_str().unwrap());
    assert_eq!(diagnostic["line"], 1);
    assert!(diagnostic["column"].as_u64().unwrap() >= 1);
    assert_eq!(diagnostic["keyPath"], "doctorUnknownKey");
    assert_eq!(diagnostic["code"], "unknown-field");
    assert_eq!(diagnostic["severity"], "warning");
    assert!(
        diagnostic["message"]
            .as_str()
            .unwrap()
            .contains("doctorUnknownKey")
    );

    for fingerprint in [
        &config["fingerprint"],
        &user["fingerprint"],
        &project["fingerprint"],
    ] {
        let hex = fingerprint
            .as_str()
            .unwrap()
            .strip_prefix("sha256:")
            .unwrap();
        assert_eq!(hex.len(), 64);
        assert!(
            hex.bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        );
    }
    assert_ne!(config["fingerprint"], user["fingerprint"]);
    assert_ne!(config["fingerprint"], project["fingerprint"]);
    assert_eq!(config["watch"]["status"], "ok");
    assert_eq!(config["audit"]["status"], "ok");

    let config_text = kiana_json::stringify_pretty(config, 2).replace(root_str, "<workspace>");
    insta::with_settings!({ prepend_module_to_snapshot => false }, {
        insta::assert_snapshot!("doctor__json_layers", config_text);
    });

    let human = run_doctor(&root, &["doctor"], "layers-human");
    assert_eq!(
        human.code, 0,
        "stdout: {}\nstderr: {}",
        human.stdout, human.stderr
    );
    assert!(human.stderr.is_empty());
    assert!(!human.stdout.contains("sk-layer-secret-value"));
    let (_, layers_and_summary) = human
        .stdout
        .split_once("Config layers (low to high precedence):")
        .expect("config layer heading");
    let (block_body, _) = layers_and_summary
        .split_once("\nSummary:")
        .expect("config layers precede the summary");
    let block = format!("Config layers (low to high precedence):{block_body}")
        .replace(root_str, "<workspace>");
    insta::with_settings!({ prepend_module_to_snapshot => false }, {
        insta::assert_snapshot!("doctor__layers_human", block);
    });

    assert_eq!(fs::read_to_string(&user_settings).unwrap(), user_text);
    assert_eq!(fs::read_to_string(&project_settings).unwrap(), project_text);
}

fn sandbox_line(result: &ChildResult) -> &str {
    result
        .stdout
        .lines()
        .find(|line| line.contains("] sandbox:") || line.contains("]   sandbox:"))
        .unwrap()
}

#[test]
fn sandbox_doctor_reports_local_origin_only_after_project_trust() {
    let root = create_workspace();
    let cwd = root.join("project");
    let project = cwd.join(".kiana");
    fs::create_dir(&project).unwrap();
    fs::write(
        project.join("settings.json"),
        r#"{"sandbox":{"mode":"invalid"}}"#,
    )
    .unwrap();
    fs::write(
        project.join("settings.local.json"),
        r#"{"sandbox":{"mode":"danger-full-access","backend":"none"}}"#,
    )
    .unwrap();
    let trust = ProjectTrustStore::new(root.join("agent").to_str().unwrap());
    trust.set(cwd.to_str().unwrap(), Some(false)).unwrap();

    let untrusted = run_doctor(&root, &["doctor"], "sandbox-untrusted");
    assert_eq!(untrusted.code, 0, "{}", untrusted.stdout);
    let line = sandbox_line(&untrusted);
    assert!(line.starts_with("[OK]   sandbox:"), "{line}");
    assert!(line.contains("origin=env-default"), "{line}");

    trust.set(cwd.to_str().unwrap(), Some(true)).unwrap();
    let invalid = run_doctor_with_sandbox_env(&root, &["doctor"], "sandbox-invalid", None);
    assert_eq!(invalid.code, 1, "{}", invalid.stdout);
    assert!(sandbox_line(&invalid).starts_with("[FAIL] sandbox:"));

    fs::write(
        project.join("settings.json"),
        r#"{"sandbox":{"mode":"auto"}}"#,
    )
    .unwrap();
    let local = run_doctor_with_sandbox_env(&root, &["doctor"], "sandbox-local", None);
    assert_eq!(local.code, 0, "{}", local.stdout);
    let line = sandbox_line(&local);
    assert!(line.starts_with("[OK]   sandbox:"), "{line}");
    for expected in [
        "mode=danger-full-access",
        "backend=none",
        "platform=",
        "origin=local",
        "explicitly disabled",
    ] {
        assert!(line.contains(expected), "{line}");
    }
}

#[test]
fn sandbox_doctor_unset_configuration_uses_defaults() {
    let root = create_workspace();
    fs::write(
        root.join("agent/settings.json"),
        r#"{"permissions":{"mode":"bypass"}}"#,
    )
    .unwrap();
    let result = run_doctor_with_sandbox_env(&root, &["doctor"], "sandbox-unset", None);

    assert_eq!(result.code, 0, "{}", result.stdout);
    let line = sandbox_line(&result);
    assert!(line.starts_with("[OK]   sandbox:"), "{line}");
    assert!(line.contains("origin=builtin"), "{line}");
    assert!(line.contains("使用默认"), "{line}");
}

#[test]
fn sandbox_doctor_reports_backend_for_the_current_platform() {
    let root = create_workspace();
    fs::write(
        root.join("agent/settings.json"),
        r#"{"sandbox":{"mode":"workspace-write","backend":"seatbelt"}}"#,
    )
    .unwrap();
    let result = run_doctor_with_sandbox_env(&root, &["doctor"], "sandbox-platform", None);
    let line = sandbox_line(&result);
    assert!(line.contains("origin=user"), "{line}");
    match std::env::consts::OS {
        "linux" => {
            assert_eq!(result.code, 1);
            assert!(line.starts_with("[FAIL] sandbox:"));
            assert!(line.contains("platform=linux"));
            assert!(line.contains("only available on macOS"));
        }
        "macos" if Path::new("/usr/bin/sandbox-exec").is_file() => {
            assert_eq!(result.code, 0);
            assert!(line.starts_with("[OK]   sandbox:"));
            assert!(line.contains("platform=macos"));
            assert!(line.contains("backend=macos-seatbelt"));
        }
        "windows" => {
            assert_eq!(result.code, 1);
            assert!(line.starts_with("[FAIL] sandbox:"));
            assert!(line.contains("platform=windows"));
            assert!(line.contains("WSL2"));
        }
        _ => assert_eq!(result.code, 1),
    }
}

#[test]
fn doctor_suggests_project_prettier_only_with_trust_config_and_local_executable() {
    let root = create_workspace();
    let cwd = root.join("project");
    let trust = ProjectTrustStore::new(root.join("agent").to_str().unwrap());
    trust.set(cwd.to_str().unwrap(), Some(true)).unwrap();
    let config = cwd.join(".prettierrc");
    fs::File::create(&config).unwrap();
    let report = || {
        let result = run_doctor(&root, &["doctor", "--offline"], "formatter");
        assert_eq!(result.code, 0, "{}", result.stdout);
        result.stdout
    };
    assert!(!report().contains("formatter.prettier"));
    fs::remove_file(&config).unwrap();
    let bin = cwd.join("node_modules/.bin");
    fs::create_dir_all(&bin).unwrap();
    let tool = bin.join(if cfg!(windows) {
        "prettier.cmd"
    } else {
        "prettier"
    });
    {
        use std::io::Write;
        let marker = if cfg!(windows) {
            "@echo invoked > prettier-invoked"
        } else {
            "#!/bin/sh\necho invoked > prettier-invoked\n"
        };
        fs::File::create(&tool)
            .unwrap()
            .write_all(marker.as_bytes())
            .unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert!(!report().contains("formatter.prettier"));
    fs::File::create(&config).unwrap();
    let trusted = report();
    assert!(trusted.contains("formatter.prettier"));
    assert!(trusted.contains(".prettierrc"));
    assert!(trusted.contains("--check"));
    assert!(trusted.contains("未启用自动格式化"));
    trust.set(cwd.to_str().unwrap(), Some(false)).unwrap();
    assert!(!report().contains("formatter.prettier"));
    trust.set(cwd.to_str().unwrap(), Some(true)).unwrap();
    fs::remove_file(&config).unwrap();
    {
        use std::io::Write;
        fs::File::create(cwd.join("package.json"))
            .unwrap()
            .write_all(br#"{"prettier":{"plugins":["private-plugin"]}}"#)
            .unwrap();
    }
    let package = report();
    assert!(package.contains("formatter.prettier"));
    assert!(package.contains("package.json"));
    assert!(!package.contains("private-plugin"));
    trust.set(cwd.to_str().unwrap(), Some(false)).unwrap();
    assert!(!report().contains("formatter.prettier"));
    assert!(!cwd.join("prettier-invoked").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn doctor_reports_config_inactive_warn_and_strict_fails() {
    let root = create_workspace();
    let settings = root.join("agent/settings.json");
    let text = kiana_json::stringify(
        &json!({"theme": "dark", "statusLine": {"type": "items", "command":"private-marker"}}),
    );
    fs::write(&settings, &text).unwrap();
    let modified = fs::metadata(&settings).unwrap().modified().unwrap();

    let human = run_doctor(&root, &["doctor"], "inactive-human");
    assert_eq!(
        human.code, 0,
        "stdout: {}\nstderr: {}",
        human.stdout, human.stderr
    );
    assert!(
        human.stdout.contains("[WARN] config.inactive: "),
        "{}",
        human.stdout
    );
    assert!(
        human.stdout.contains("statusLine.type (global)"),
        "{}",
        human.stdout
    );
    assert!(
        human.stdout.contains("确认后再手动修改"),
        "{}",
        human.stdout
    );

    assert!(!human.stdout.contains("private-marker"));
    let strict = run_doctor(&root, &["doctor", "--strict"], "inactive-strict");
    assert_eq!(
        strict.code, 1,
        "stdout: {}\nstderr: {}",
        strict.stdout, strict.stderr
    );
    assert!(
        strict.stdout.contains("[WARN] config.inactive: "),
        "{}",
        strict.stdout
    );

    let json = run_doctor(&root, &["doctor", "--json"], "inactive-json");
    assert_eq!(json.code, 0, "{}", json.stderr);
    assert!(!json.stdout.contains("private-marker"));
    let report = kiana_json::parse(&json.stdout).unwrap();
    assert_eq!(report["config"]["inactive"]["status"], "warn");
    assert!(
        report["config"]["inactive"]["detail"]
            .as_str()
            .unwrap()
            .contains("statusLine.type")
    );
    assert!(
        report["config"]["inactive"]["hint"]
            .as_str()
            .unwrap()
            .contains("确认后再手动修改")
    );

    assert_eq!(fs::read_to_string(&settings).unwrap(), text);
    assert_eq!(
        fs::metadata(&settings).unwrap().modified().unwrap(),
        modified
    );
}

#[test]
fn doctor_reports_config_inactive_ok_for_clean_config() {
    let root = create_workspace();

    let json = run_doctor(&root, &["doctor", "--json"], "inactive-clean-json");
    assert_eq!(json.code, 0, "{}", json.stderr);
    let report = kiana_json::parse(&json.stdout).unwrap();
    assert_eq!(report["config"]["inactive"]["status"], "ok");
    assert_eq!(
        report["config"]["inactive"]["detail"],
        "所检查的配置层中未发现已知无作用的设置"
    );
    assert!(report["config"]["inactive"].get("hint").is_none());

    let human = run_doctor(&root, &["doctor"], "inactive-clean-human");
    assert_eq!(human.code, 0, "{}", human.stderr);
    assert!(
        human
            .stdout
            .contains("[OK]   config.inactive: 所检查的配置层中未发现已知无作用的设置"),
        "{}",
        human.stdout
    );
}
