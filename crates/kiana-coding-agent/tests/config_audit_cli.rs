//! 用隔离的 CLI 进程覆盖配置审计、告警与拒绝记录。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use kiana_json::parse;
use serde_json::Value;

struct Workspace {
    root: tempfile::TempDir,
    cwd: PathBuf,
    agent: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let cwd = base.join("project");
        let agent = base.join("agent");
        fs::create_dir(&cwd).unwrap();
        fs::create_dir(&agent).unwrap();
        Self { root, cwd, agent }
    }

    fn run(&self, args: &[&str], code: i32) -> Output {
        let root = self.root.path();
        let output = Command::new(env!("CARGO_BIN_EXE_kiana"))
            .arg("config")
            .args(args)
            .current_dir(&self.cwd)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", root)
            .env("XDG_CONFIG_HOME", root.join("xdg-config"))
            .env("XDG_DATA_HOME", root.join("xdg-data"))
            .env("XDG_CACHE_HOME", root.join("xdg-cache"))
            .env("XDG_STATE_HOME", root.join("xdg-state"))
            .env("KIANA_CODING_AGENT_DIR", &self.agent)
            .env(
                "KIANA_PACKAGE_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
            )
            .env("KIANA_OFFLINE", "1")
            .env("KIANA_SKIP_VERSION_CHECK", "1")
            .env("FORCE_COLOR", "0")
            .env("TERM", "dumb")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(code),
            "{args:?}: stdout={:?}, stderr={:?}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        output
    }

    fn audit(&self) -> String {
        fs::read_to_string(self.agent.join("audit/config.jsonl")).unwrap()
    }

    fn settings(&self) -> Value {
        parse(&fs::read_to_string(self.agent.join("settings.json")).unwrap()).unwrap()
    }
}

fn json_stdout(output: &Output) -> Value {
    let stdout = std::str::from_utf8(&output.stdout).unwrap();
    assert!(stdout.ends_with('\n'));
    assert_eq!(stdout.lines().count(), 1);
    parse(stdout).unwrap()
}

#[test]
fn successful_set_writes_redacted_audit_row_without_changing_stdout() {
    let workspace = Workspace::new();
    let proxy = "http://u:sk-live-abc123@h";
    let output = workspace.run(&["set", "httpProxy", proxy, "--json"], 0);
    assert!(output.stderr.is_empty());
    let result = json_stdout(&output);
    let mut keys: Vec<_> = result
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["fingerprint", "key", "modified", "scope", "value"]);
    assert_eq!(result["value"], proxy);

    let audit = workspace.audit();
    assert!(!audit.contains("sk-live-abc123"));
    let mut lines = audit.lines();
    let row = parse(lines.next().unwrap()).unwrap();
    assert!(lines.next().is_none());
    assert_eq!(row["action"], "write");
    assert_eq!(row["result"], "ok");
    assert_eq!(row["key"], "httpProxy");
    assert_eq!(row["fingerprint"], result["fingerprint"]);
}

#[test]
fn audit_failure_warns_on_stderr_and_keeps_exit_zero() {
    let workspace = Workspace::new();
    fs::write(workspace.agent.join("audit"), "audit directory blocked").unwrap();

    let plain = workspace.run(&["set", "theme", "dark"], 0);
    assert!(String::from_utf8_lossy(&plain.stderr).contains("audit unavailable"));
    assert_eq!(workspace.settings()["theme"], "dark");

    let json = workspace.run(&["set", "theme", "light", "--json"], 0);
    assert!(String::from_utf8_lossy(&json.stderr).contains("audit unavailable"));
    let result = json_stdout(&json);
    assert_eq!(result["value"], "light");
    assert_eq!(result["modified"], true);
    assert_eq!(workspace.settings()["theme"], "light");
}

#[test]
fn rejected_writes_are_audited() {
    let workspace = Workspace::new();
    let managed = workspace.run(&["set", "theme", "dark", "--scope", "managed"], 2);
    assert!(managed.stdout.is_empty());
    assert!(String::from_utf8_lossy(&managed.stderr).contains("read-only：managed"));
    let missing = workspace.run(&["set"], 2);
    assert!(missing.stdout.is_empty());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("位置参数的数量或内容无效。"));

    let audit = workspace.audit();
    let rows: Vec<_> = audit.lines().map(|line| parse(line).unwrap()).collect();
    assert_eq!(rows.len(), 2);
    for (row, (scope, reason)) in rows
        .iter()
        .zip([("managed", "read-only"), ("global", "usage")])
    {
        assert_eq!(row["action"], "rejected");
        assert_eq!(row["result"], "rejected");
        assert_eq!(row["scope"], scope);
        assert_eq!(row["key"], Value::Null);
        assert_eq!(row["file"], Value::Null);
        assert_eq!(row["detail"]["reason"], reason);
    }
}
