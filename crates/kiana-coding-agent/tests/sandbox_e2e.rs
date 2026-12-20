//! Sandbox CLI behavior through the real binary with an isolated, in-process model provider.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;

#[path = "support/settings_probe.rs"]
mod settings_probe;

const PROBE_EXTENSION: &str = r#"
import { appendFileSync, writeFileSync } from "node:fs";

export default function (kiana) {
  kiana.registerProvider("sandbox-e2e", {
    api: "sandbox-e2e-chat",
    baseUrl: "http://127.0.0.1:1",
    apiKey: "sandbox-e2e-key",
    models: [{
      id: "probe",
      name: "Sandbox E2E Probe",
      input: ["text"],
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
      reasoning: false,
      contextWindow: 32000,
      maxTokens: 1024,
    }],
    streamSimple() {
      appendFileSync(modelRequestsPath, "request\n");
      throw new Error("Unexpected model request in sandbox CLI test");
    },
  });
  if (observeSettings) {
    kiana.on("session_start", (_event, ctx) => {
      writeFileSync(observedSessionPath, JSON.stringify({
        model: ctx.model && `${ctx.model.provider}/${ctx.model.id}`,
        sandbox: kiana.getSettings().sandbox,
      }));
    });
  }
}
"#;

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

    fn settings_path(&self) -> PathBuf {
        self.root.path().join("agent/settings.json")
    }

    async fn run(&self, args: &[&str]) -> Output {
        self.run_cli(args, false).await
    }

    async fn run_cli(&self, args: &[&str], settings_access: bool) -> Output {
        let root = self.root.path();
        let project = root.join("project");
        let extension = root.join("probe.js");
        let model_requests = project.join("model-requests.log");
        let observed_session = project.join("observed-session.json");
        fs::write(
            &extension,
            format!(
                "const observeSettings = {settings_access};\nconst modelRequestsPath = {};\nconst observedSessionPath = {};\n{PROBE_EXTENSION}",
                kiana_json::js_quote(model_requests.to_str().unwrap()),
                kiana_json::js_quote(observed_session.to_str().unwrap()),
            ),
        )
        .unwrap();
        let mut command = if settings_access {
            settings_probe::command()
        } else {
            Command::new(env!("CARGO_BIN_EXE_kiana"))
        };
        let mut cli_args = vec![
            "--no-session",
            "--no-mcp",
            "--extension",
            extension.to_str().unwrap(),
            "--model",
            "sandbox-e2e/probe",
        ];
        cli_args.extend_from_slice(args);
        command
            .current_dir(&project)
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
            .stdin(Stdio::null());
        if settings_access {
            settings_probe::set_args(&mut command, &cli_args);
        } else {
            command.args(cli_args);
        }
        let mut command = tokio::process::Command::from(command);
        command.kill_on_drop(true);

        let mut output = tokio::time::timeout(Duration::from_secs(20), command.output())
            .await
            .unwrap_or_else(|_| panic!("kiana {args:?} did not exit within 20s"))
            .expect("run kiana");
        if settings_access {
            settings_probe::strip_harness_output(&mut output);
        }
        assert!(
            !project.join("model-requests.log").exists(),
            "kiana {args:?} invoked the mock provider: {output:?}"
        );
        output
    }

    async fn assert_argument_error(&self, args: &[&str], message: &str) {
        let output = self.run(args).await;
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(stderr.trim_end(), format!("Error: {message}"), "{args:?}");
    }

    async fn observed_sandbox(&self, args: &[&str]) -> Value {
        let mut args = args.to_vec();
        args.extend(["--print", "/permissions"]);
        let output = self.run_cli(&args, true).await;
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.starts_with("Permissions\n"), "{stdout:?}");
        let observation = fs::read(self.root.path().join("project/observed-session.json"))
            .unwrap_or_else(|error| panic!("missing session observation: {error}\n{output:?}"));
        let observation: Value = serde_json::from_slice(&observation).unwrap();
        assert_eq!(observation["model"], "sandbox-e2e/probe");
        observation["sandbox"].clone()
    }
}

#[tokio::test]
async fn sandbox_flag_conflicts_exit_one() {
    let workspace = Workspace::new();
    let no_sandbox_conflict = "--no-sandbox cannot be combined with --sandbox or --sandbox-backend";
    workspace
        .assert_argument_error(
            &["--no-sandbox", "--sandbox", "read-only", "--print", "hi"],
            no_sandbox_conflict,
        )
        .await;
    workspace
        .assert_argument_error(
            &["--sandbox-backend=landlock", "--no-sandbox"],
            no_sandbox_conflict,
        )
        .await;
    workspace
        .assert_argument_error(
            &[
                "--sandbox",
                "danger-full-access",
                "--sandbox-backend",
                "bubblewrap",
            ],
            "--sandbox-backend cannot be combined with --sandbox danger-full-access",
        )
        .await;
}

#[tokio::test]
async fn sandbox_invalid_values_exit_one() {
    let workspace = Workspace::new();
    workspace
        .assert_argument_error(
            &["--sandbox", "bogus", "--print", "hi"],
            "--sandbox: invalid value 'bogus' (expected auto, read-only, workspace-write, or danger-full-access)",
        )
        .await;
    workspace
        .assert_argument_error(
            &["--sandbox=Read-Only"],
            "--sandbox: invalid value 'Read-Only' (expected auto, read-only, workspace-write, or danger-full-access)",
        )
        .await;
    workspace
        .assert_argument_error(
            &["--sandbox-backend", "bwrap"],
            "--sandbox-backend: invalid value 'bwrap' (expected auto, bubblewrap, landlock, seatbelt, or none)",
        )
        .await;
}

#[tokio::test]
async fn sandbox_missing_values_exit_one() {
    let workspace = Workspace::new();
    workspace
        .assert_argument_error(
            &["--sandbox", "--print", "hi"],
            "--sandbox requires a value: auto, read-only, workspace-write, or danger-full-access",
        )
        .await;
    workspace
        .assert_argument_error(
            &["--sandbox-backend"],
            "--sandbox-backend requires a value: auto, bubblewrap, landlock, seatbelt, or none",
        )
        .await;
}

#[tokio::test]
async fn sandbox_help_documents_flags_and_legacy_env() {
    let workspace = Workspace::new();
    let summary = workspace.run(&["--help"]).await;
    assert!(summary.status.success());
    let short = String::from_utf8(summary.stdout).unwrap();
    for flag in [
        "--help=full",
        "--sandbox <mode>",
        "--sandbox-backend <backend>",
        "--no-sandbox",
    ] {
        assert!(
            short.contains(flag),
            "missing {flag} in the quick reference"
        );
    }
    let output = workspace.run(&["--help=full"]).await;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains('\x1b'), "{stdout:?}");
    let (_, help) = stdout.split_once("Options:\n").expect("options section");
    let (options, environment) = help
        .split_once("Environment Variables:\n")
        .expect("environment variables section");
    for (flag, description) in [
        (
            "--sandbox <mode>",
            "auto, read-only, workspace-write, or danger-full-access",
        ),
        (
            "--sandbox-backend <backend>",
            "auto, bubblewrap, landlock, seatbelt, or none",
        ),
        ("--no-sandbox", "danger-full-access, none"),
    ] {
        assert!(
            options
                .lines()
                .any(|line| { line.trim_start().starts_with(flag) && line.contains(description) }),
            "missing {flag} and its description"
        );
    }
    for name in ["KIANA_SANDBOX", "KIANA_SANDBOX_POLICY", "KIANA_BWRAP"] {
        assert!(
            environment.lines().any(|line| {
                line.split_whitespace().next() == Some(name)
                    && line.ends_with("(deprecated: use sandbox.* in settings)")
            }),
            "missing deprecation for {name}"
        );
    }
}

#[tokio::test]
async fn sandbox_flags_apply_to_headless_session() {
    let workspace = Workspace::new();
    let sandbox = workspace
        .observed_sandbox(&[
            "--sandbox",
            "read-only",
            "--sandbox-backend=auto",
            "--config-json",
            r#"{"sandbox":{"mode":"workspace-write","backend":"seatbelt","network":{"enabled":true}}}"#,
        ])
        .await;
    assert_eq!(sandbox["mode"], "read-only");
    assert_eq!(sandbox["backend"], "auto");
    assert_eq!(sandbox["network"], json!({"enabled":true}));
    assert!(!workspace.settings_path().exists());
}

#[tokio::test]
async fn no_sandbox_applies_without_persisting() {
    let workspace = Workspace::new();
    let settings = br#"{"settingsVersion":1,"sandbox":{"mode":"auto","backend":"auto"}}"#;
    fs::write(workspace.settings_path(), settings).unwrap();

    let sandbox = workspace.observed_sandbox(&["--no-sandbox"]).await;

    assert_eq!(sandbox["mode"], "danger-full-access");
    assert_eq!(sandbox["backend"], "none");
    assert_eq!(fs::read(workspace.settings_path()).unwrap(), settings);
}

#[tokio::test]
async fn sandbox_print_status_reports_mode_backend_and_platform() {
    let workspace = Workspace::new();
    let output = workspace
        .run(&["--sandbox", "read-only", "--print", "/sandbox status"])
        .await;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("mode: read-only"), "{stdout}");
    assert!(stdout.contains("platform:"), "{stdout}");
    assert!(stdout.contains("backend:"), "{stdout}");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn sandbox_print_status_reports_unavailable_seatbelt_on_linux() {
    let workspace = Workspace::new();
    let output = workspace
        .run(&[
            "--sandbox-backend",
            "seatbelt",
            "--print",
            "/sandbox status",
        ])
        .await;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("available: false"), "{stdout}");
    assert!(stdout.contains("only available on macOS"), "{stdout}");
}

#[tokio::test]
async fn no_sandbox_print_status_reports_danger_full_access_and_none() {
    let workspace = Workspace::new();
    let output = workspace
        .run(&["--no-sandbox", "--print", "/sandbox status"])
        .await;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("mode: danger-full-access"), "{stdout}");
    assert!(stdout.contains("backend: none"), "{stdout}");
}

#[tokio::test]
async fn sandbox_print_mode_relaxation_is_rejected_under_read_only_permission_mode() {
    let workspace = Workspace::new();
    let output = workspace
        .run(&[
            "--permission-mode",
            "read-only",
            "--print",
            "/sandbox mode workspace-write",
        ])
        .await;
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("rejected"), "{stdout}");
    assert!(
        stdout.contains("permission mode read-only caps the sandbox"),
        "{stdout}"
    );
    assert!(stdout.contains("mode: read-only"), "{stdout}");
}
