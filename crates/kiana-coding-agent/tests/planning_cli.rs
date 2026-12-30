//! WP09 S2 的参数解析、配置优先级与真实启动回归。

#[path = "support/settings_probe.rs"]
mod settings_probe;

use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use kiana_coding_agent::cli::args::{Args, DiagnosticKind, parse_args};
use kiana_config::settings::PlanMode;
use kiana_policy::PermissionMode;
use serde_json::{Value, json};
use tempfile::TempDir;

const ALIAS_WARNING: &str = "warning: --permission-mode plan is deprecated; use --plan";
const SETTINGS_WARNING: &str =
    r#"warning: permissions.mode "plan" is deprecated; use planning.planMode"#;
const HEADLESS_WARNING: &str = "warning: --plan uses advisory mode in headless sessions";

fn parse(args: &[&str]) -> Args {
    parse_args(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
}

struct Workspace {
    root: TempDir,
}

impl Workspace {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("agent")).unwrap();
        fs::create_dir(root.path().join("project")).unwrap();
        Self { root }
    }

    fn write_settings(&self, settings: Value) {
        fs::write(
            self.root.path().join("agent/settings.json"),
            settings.to_string(),
        )
        .unwrap();
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)], observe_settings: bool) -> Output {
        let root = self.root.path();
        let stdout = root.join("stdout");
        let stderr = root.join("stderr");
        let mut command = if observe_settings {
            settings_probe::command()
        } else {
            Command::new(env!("CARGO_BIN_EXE_kiana"))
        };
        command
            .current_dir(root.join("project"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", root)
            .env("KIANA_CODING_AGENT_DIR", root.join("agent"))
            .env(
                "KIANA_PACKAGE_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
            )
            .env("KIANA_OFFLINE", "1")
            .env("KIANA_SKIP_VERSION_CHECK", "1")
            .env("FORCE_COLOR", "0")
            .env("TERM", "dumb")
            .envs(env.iter().copied());
        if observe_settings {
            settings_probe::set_args(&mut command, args);
        } else {
            command.args(args);
        }
        let mut child = command
            .stdin(Stdio::null())
            .stdout(fs::File::create(&stdout).unwrap())
            .stderr(fs::File::create(&stderr).unwrap())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "kiana {args:?} timed out: {}",
                    fs::read_to_string(&stderr).unwrap()
                );
            }
            thread::sleep(Duration::from_millis(10));
        };
        let mut output = Output {
            status,
            stdout: fs::read(stdout).unwrap(),
            stderr: fs::read(stderr).unwrap(),
        };
        if observe_settings {
            settings_probe::strip_harness_output(&mut output);
        }
        output
    }

    fn start(&self, args: &[&str], env: &[(&str, &str)]) -> (Value, String, String) {
        self.start_with_context_window(args, env, Some(128_000))
    }

    fn start_with_context_window(
        &self,
        args: &[&str],
        env: &[(&str, &str)],
        context_window: Option<u32>,
    ) -> (Value, String, String) {
        let root = self.root.path();
        let mut model = json!({"id": "test-model", "name": "Test Model"});
        if let Some(window) = context_window {
            model["contextWindow"] = json!(window);
        }
        fs::write(
            root.join("agent/models.json"),
            json!({"providers": {"test": {
                "api": "openai-completions",
                "baseUrl": "http://127.0.0.1:1",
                "apiKey": "test",
                "models": [model]
            }}})
            .to_string(),
        )
        .unwrap();
        // 在真实会话启动时读取生效的设置；/permissions 同时公开实际权限模式。
        let probe = root.join("project/observed-settings.json");
        let extension = root.join("probe.js");
        fs::write(
            &extension,
            r#"import { writeFileSync } from "node:fs";
export default function (kiana) {
  kiana.on("session_start", () => {
    writeFileSync(__OBSERVED_SETTINGS_PATH__, JSON.stringify(kiana.getSettings()));
  });
}
"#
            .replace(
                "__OBSERVED_SETTINGS_PATH__",
                &kiana_json::js_quote(probe.to_str().unwrap()),
            ),
        )
        .unwrap();
        let mut startup_args = vec![
            "--no-session",
            "--no-mcp",
            "--extension",
            extension.to_str().unwrap(),
            "--model",
            "test/test-model",
        ];
        startup_args.extend_from_slice(args);
        startup_args.extend_from_slice(&["--print", "/permissions"]);
        let output = self.run(&startup_args, env, true);
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(0), "{stderr}");
        let settings = fs::read(&probe).unwrap_or_else(|error| {
            panic!("extension could not report startup settings: {error}\n{stderr}");
        });
        (
            serde_json::from_slice(&settings).unwrap(),
            String::from_utf8(output.stdout).unwrap(),
            stderr,
        )
    }
}

fn assert_usage_error(args: &[&str], message: &str) {
    let parsed = parse(args);
    assert!(parsed.planning_usage_error);
    assert!(parsed.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == DiagnosticKind::Error && diagnostic.message == message
    }));
    let output = Workspace::new().run(args, &[], false);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(message),
        "{output:?}"
    );
}

fn assert_warning_once(stderr: &str, warning: &str) {
    assert_eq!(stderr.matches(warning).count(), 1, "{stderr}");
    assert!(stderr.lines().any(|line| line == warning), "{stderr}");
}

#[test]
fn plan_flag_requests_startup_without_selecting_a_tier() {
    let parsed = parse(&["--plan"]);
    assert!(parsed.start_in_plan_mode);
    assert_eq!(parsed.planning_mode_override, None);
    assert!(parsed.diagnostics.is_empty());
    assert!(parsed.unknown_flags.is_empty());
}

#[test]
fn planning_flag_selects_a_tier_without_requesting_startup() {
    for (args, mode) in [
        (&["--planning=strict"][..], PlanMode::Strict),
        (&["--planning=off"][..], PlanMode::Off),
        (&["--planning", "advisory"][..], PlanMode::Advisory),
        (&["--planning", "approval"][..], PlanMode::Approval),
    ] {
        let parsed = parse(args);
        assert_eq!(parsed.planning_mode_override, Some(mode));
        assert!(!parsed.start_in_plan_mode);
        assert!(parsed.diagnostics.is_empty());
    }
}

#[test]
fn plans_dir_flag_captures_the_directory() {
    let parsed = parse(&["--plans-dir", "/tmp/p"]);
    assert_eq!(parsed.plans_dir_override.as_deref(), Some("/tmp/p"));
    assert!(parsed.diagnostics.is_empty());
}

#[test]
fn planning_switch_environment_sets_off_and_approval() {
    for (switch, expected) in [("0", "off"), ("1", "approval")] {
        let workspace = Workspace::new();
        workspace.write_settings(json!({"planning": {"planMode": "strict"}}));
        let (settings, _, stderr) = workspace.start(&[], &[("KIANA_PLANNING", switch)]);
        assert_eq!(settings["planning"]["planMode"], expected);
        assert!(stderr.is_empty(), "{stderr}");
    }
}

#[test]
fn planning_environment_sets_mode_and_directory_until_cli_overrides_them() {
    let workspace = Workspace::new();
    workspace.write_settings(
        json!({"planning": {"planMode": "strict", "plansDirectory": "settings-plans"}}),
    );
    let env = [
        ("KIANA_PLANNING_MODE", "advisory"),
        ("KIANA_PLANS_DIR", "env-plans"),
    ];
    let (settings, _, stderr) = workspace.start(&[], &env);
    assert_eq!(settings["planning"]["planMode"], "advisory");
    assert_eq!(settings["planning"]["plansDirectory"], "env-plans");
    assert!(stderr.is_empty(), "{stderr}");
    let (settings, _, stderr) =
        workspace.start(&["--planning=strict", "--plans-dir", "cli-plans"], &env);
    assert_eq!(settings["planning"]["planMode"], "strict");
    assert_eq!(settings["planning"]["plansDirectory"], "cli-plans");
    assert!(stderr.is_empty(), "{stderr}");
}

#[test]
fn plan_flag_takes_precedence_over_the_environment_kill_switch() {
    let (settings, stdout, stderr) =
        Workspace::new().start(&["--plan"], &[("KIANA_PLANNING", "0")]);
    assert_eq!(settings["planning"]["planMode"], "advisory");
    assert!(
        stdout.lines().any(|line| line == "  mode: read-only"),
        "{stdout}"
    );
    assert_warning_once(&stderr, HEADLESS_WARNING);
    assert!(!stderr.contains("Error:"), "{stderr}");
}

#[test]
fn plan_and_bypass_conflict_exit_two() {
    assert_usage_error(
        &["--plan", "--permission-mode", "bypass"],
        "cannot combine --plan with --permission-mode bypass",
    );
}

#[test]
fn plan_and_off_conflict_exit_two() {
    assert_usage_error(
        &["--plan", "--planning=off"],
        "cannot combine --plan with --planning=off",
    );
}

#[test]
fn invalid_planning_mode_exits_two() {
    assert_usage_error(
        &["--planning=turbo"],
        r#"Invalid planning mode "turbo". Valid values: off, advisory, approval, strict"#,
    );
}

#[test]
fn plans_dir_missing_value_exits_two() {
    assert_usage_error(&["--plans-dir"], "--plans-dir requires a directory");
    assert_usage_error(
        &["--plans-dir", "--plan"],
        "--plans-dir requires a directory",
    );
}

#[test]
fn old_settings_plan_mode_warns_once_and_uses_read_only() {
    let workspace = Workspace::new();
    workspace.write_settings(json!({"permissions": {"mode": "plan"}}));
    let (settings, stdout, stderr) = workspace.start(&[], &[]);
    assert_eq!(settings["permissions"]["mode"], "read-only");
    assert!(
        stdout.lines().any(|line| line == "  mode: read-only"),
        "{stdout}"
    );
    assert_warning_once(&stderr, SETTINGS_WARNING);
}

#[test]
fn default_settings_have_no_deprecation_warning() {
    let (_, _, stderr) = Workspace::new().start(&[], &[]);
    assert!(stderr.is_empty(), "{stderr}");
}

#[test]
fn missing_context_window_only_warns_about_models_json() {
    let (_, _, stderr) =
        Workspace::new().start_with_context_window(&[], &[("KIANA_LANG", "zh")], None);
    assert_eq!(
        stderr.lines().collect::<Vec<_>>(),
        ["这个模型的上下文窗口未知，可以在 models.json 中填写 contextWindow。"]
    );
}

#[test]
fn old_cli_plan_mode_matches_plan_and_warns_once() {
    let parsed = parse(&["--permission-mode", "plan"]);
    assert!(parsed.start_in_plan_mode);
    assert_eq!(parsed.permission_mode, None);
    assert_eq!(parsed.diagnostics.len(), 1);
    assert_eq!(parsed.diagnostics[0].kind, DiagnosticKind::Warning);
    let (settings, stdout, stderr) = Workspace::new().start(&["--permission-mode", "plan"], &[]);
    assert_eq!(settings["planning"]["planMode"], "advisory");
    assert!(
        stdout.lines().any(|line| line == "  mode: read-only"),
        "{stdout}"
    );
    assert_warning_once(&stderr, ALIAS_WARNING);
}

#[test]
fn old_cli_plan_mode_and_plan_flag_are_idempotent() {
    let args = [
        "--permission-mode=plan",
        "--plan",
        "--permission-mode",
        "plan",
    ];
    let parsed = parse(&args);
    assert!(parsed.start_in_plan_mode);
    assert_eq!(parsed.diagnostics.len(), 1);
    let (settings, stdout, stderr) = Workspace::new().start(&args, &[]);
    assert_eq!(settings["planning"]["planMode"], "advisory");
    assert!(
        stdout.lines().any(|line| line == "  mode: read-only"),
        "{stdout}"
    );
    assert_warning_once(&stderr, ALIAS_WARNING);
    assert_warning_once(&stderr, HEADLESS_WARNING);
}

#[test]
fn plain_read_only_does_not_request_plan_mode_or_warn() {
    let args = ["--permission-mode", "read-only"];
    let parsed = parse(&args);
    assert!(!parsed.start_in_plan_mode);
    assert_eq!(parsed.permission_mode, Some(PermissionMode::ReadOnly));
    assert!(parsed.diagnostics.is_empty());
    let (settings, stdout, stderr) = Workspace::new().start(&args, &[]);
    assert!(settings["planning"]["planMode"].is_null());
    assert!(
        stdout.lines().any(|line| line == "  mode: read-only"),
        "{stdout}"
    );
    assert!(stderr.is_empty(), "{stderr}");
}

#[test]
fn print_plan_downgrades_strict_to_advisory_and_warns_once() {
    let workspace = Workspace::new();
    workspace.write_settings(json!({"planning": {"planMode": "strict"}}));
    let (settings, stdout, stderr) = workspace.start(&["--plan", "--planning=strict"], &[]);
    assert_eq!(settings["planning"]["planMode"], "advisory");
    assert!(
        stdout.lines().any(|line| line == "  mode: read-only"),
        "{stdout}"
    );
    assert_warning_once(&stderr, HEADLESS_WARNING);
}
