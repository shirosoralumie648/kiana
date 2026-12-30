//! 通过 `kiana` 二进制走一遍 JetBrains IDE ACP 配置的安装与卸载。

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

struct Workspace {
    root: tempfile::TempDir,
    cwd: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("project");
        fs::create_dir(&cwd).unwrap();
        Self { root, cwd }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_kiana"))
            .args(args)
            .current_dir(&self.cwd)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.root.path())
            .env("USERPROFILE", self.root.path())
            .env("XDG_CONFIG_HOME", self.root.path().join("xdg-config"))
            .env("XDG_DATA_HOME", self.root.path().join("xdg-data"))
            .env("XDG_CACHE_HOME", self.root.path().join("xdg-cache"))
            .env("XDG_STATE_HOME", self.root.path().join("xdg-state"))
            .env("KIANA_CODING_AGENT_DIR", self.root.path().join("agent"))
            .env("KIANA_OFFLINE", "1")
            .env("KIANA_SKIP_VERSION_CHECK", "1")
            .env("FORCE_COLOR", "0")
            .env("TERM", "dumb")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn install_then_uninstall_jetbrains_entry_round_trip() {
    let workspace = Workspace::new();
    let config = workspace.root.path().join("acp.json");
    let config_arg = config.to_str().unwrap();

    let install = workspace.run(&[
        "ide",
        "install",
        "jetbrains",
        "--config",
        config_arg,
        "--command",
        "/opt/kiana",
        "--yes",
    ]);
    assert_eq!(install.status.code(), Some(0), "{install:?}");
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        "{\n  \"agent_servers\": {\n    \"Kiana\": {\n      \"command\": \"/opt/kiana\",\n      \"args\": [\n        \"--acp\"\n      ],\n      \"env\": {}\n    }\n  }\n}\n"
    );
    assert!(stdout(&install).contains("状态：新增"));

    let uninstall = workspace.run(&[
        "ide",
        "uninstall",
        "jetbrains",
        "--config",
        config_arg,
        "--yes",
    ]);
    assert_eq!(uninstall.status.code(), Some(0), "{uninstall:?}");
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        "{\n  \"agent_servers\": {}\n}\n"
    );
    assert!(stdout(&uninstall).contains("状态：移除"));
}

#[test]
fn install_defaults_to_home_jetbrains_acp_json() {
    let workspace = Workspace::new();
    let output = workspace.run(&[
        "ide",
        "install",
        "jetbrains",
        "--command",
        "/opt/kiana",
        "--yes",
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let config = workspace.root.path().join(".jetbrains/acp.json");
    assert!(config.exists(), "missing {}", config.display());
    let text = fs::read_to_string(&config).unwrap();
    assert!(text.contains("\"command\": \"/opt/kiana\""), "{text}");
}

#[test]
fn help_and_unknown_ide_are_handled() {
    let workspace = Workspace::new();
    let help = workspace.run(&["ide", "--help"]);
    assert_eq!(help.status.code(), Some(0), "{help:?}");
    assert!(stdout(&help).contains("Usage: kiana ide install jetbrains"));
    assert!(stdout(&help).contains("\n       kiana ide uninstall jetbrains"));
    assert!(!stdout(&help).contains("Usage: kiana ide uninstall jetbrains"));

    let unknown = workspace.run(&["ide", "install", "vscode", "--yes"]);
    assert_eq!(unknown.status.code(), Some(1), "{unknown:?}");
    assert!(stderr(&unknown).contains("Usage: kiana ide"), "{unknown:?}");
}

#[test]
fn non_interactive_install_requires_yes_and_dry_run_does_not_write() {
    let workspace = Workspace::new();
    let config = workspace.root.path().join("acp.json");
    let config_arg = config.to_str().unwrap();

    let refused = workspace.run(&[
        "ide",
        "install",
        "jetbrains",
        "--config",
        config_arg,
        "--command",
        "/opt/kiana",
    ]);
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert!(stderr(&refused).contains("--yes"), "{refused:?}");
    assert!(!config.exists());

    let dry_run = workspace.run(&[
        "ide",
        "install",
        "jetbrains",
        "--config",
        config_arg,
        "--command",
        "/opt/kiana",
        "--dry-run",
    ]);
    assert_eq!(dry_run.status.code(), Some(0), "{dry_run:?}");
    assert!(!config.exists());
}

#[test]
fn ephemeral_blocks_ide_commands() {
    let workspace = Workspace::new();
    let config = workspace.root.path().join("acp.json");
    let output = workspace.run(&[
        "--ephemeral",
        "ide",
        "install",
        "jetbrains",
        "--config",
        config.to_str().unwrap(),
        "--yes",
    ]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        stderr(&output).contains("unavailable with --ephemeral"),
        "{output:?}"
    );
    assert!(!config.exists());
}

#[test]
fn install_preserves_existing_jetbrains_settings() {
    let workspace = Workspace::new();
    let config = workspace.root.path().join("acp.json");
    fs::write(
        &config,
        "{\n  \"default_mcp_settings\": {\"use_native_mcp\": true},\n  \"agent_servers\": {\n    \"Other\": {\"command\": \"/bin/other\", \"args\": [], \"env\": {}}\n  }\n}\n",
    )
    .unwrap();
    let output = workspace.run(&[
        "ide",
        "install",
        "jetbrains",
        "--config",
        config.to_str().unwrap(),
        "--command",
        "/opt/kiana",
        "--yes",
    ]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let value = kiana_json::parse(&fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(value["default_mcp_settings"]["use_native_mcp"], true);
    assert_eq!(value["agent_servers"]["Other"]["command"], "/bin/other");
    assert_eq!(value["agent_servers"]["Kiana"]["command"], "/opt/kiana");
}
