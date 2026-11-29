use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::Command;

struct Project {
    dir: tempfile::TempDir,
    cwd: PathBuf,
    ide: PathBuf,
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("project");
        let ide = dir.path().join("ide");
        let agent = dir.path().join("agent");
        for directory in [&cwd, &ide, &agent] {
            fs::create_dir(directory).unwrap();
        }
        fs::write(
            agent.join("models.json"),
            kiana_json::stringify(&json!({
                "providers": {"fixture": {
                    "api": "openai-completions",
                    "apiKey": "fixture-key",
                    "baseUrl": "http://127.0.0.1:1/v1",
                    "models": [{
                        "id": "fixture-model", "name": "Fixture", "contextWindow": 32000,
                        "maxTokens": 1024, "input": ["text"],
                        "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0}
                    }]
                }}
            })),
        )
        .unwrap();
        Self { dir, cwd, ide }
    }

    fn lockfile(&self, pid: u32, transport: &str) -> PathBuf {
        let path = self.ide.join("10001.lock");
        fs::write(
            &path,
            kiana_json::stringify(&json!({
                "workspacePath": self.cwd, "pid": pid, "transport": transport
            })),
        )
        .unwrap();
        path
    }

    async fn run(&self, prompt: &str, env: &[(&str, &str)]) -> Output {
        let root = self.dir.path();
        let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", root)
            .env("KIANA_CODING_AGENT_DIR", root.join("agent"))
            .env("KIANA_IDE_DIR", &self.ide)
            .env(
                "KIANA_PACKAGE_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
            )
            .env("NO_COLOR", "1")
            .env("TERM", "dumb")
            .envs(env.iter().copied())
            .current_dir(&self.cwd)
            .args([
                "--no-session",
                "--model",
                "fixture/fixture-model",
                "-p",
                "--output-format",
                "json",
                prompt,
            ])
            .stdin(Stdio::null())
            .kill_on_drop(true);
        tokio::time::timeout(Duration::from_secs(10), command.output())
            .await
            .expect("kiana timed out")
            .unwrap()
    }
}

fn result(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{error}; stdout = {}; stderr = {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn ide_status(output: &Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    let result = result(output);
    assert_eq!(result["subtype"], "success");
    serde_json::from_str(result["result"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn offline_and_disabled_auto_connect_skip_the_startup_probe() {
    let project = Project::new();
    let lockfile = project.lockfile(std::process::id(), "ws");
    for (key, value, auto_connect) in [("KIANA_OFFLINE", "1", true), ("KIANA_IDE", "0", false)] {
        let output = project.run("/ide status --json", &[(key, value)]).await;
        let status = ide_status(&output);
        assert_eq!(status["autoConnect"], auto_connect);
        assert_eq!(status["connected"], false);
        assert_eq!(status["discovered"][0]["status"], "unsupported_transport");
        assert!(!String::from_utf8_lossy(&output.stderr).contains("failed to connect to IDE"));
        assert!(lockfile.is_file());
    }
    fs::write(
        project.dir.path().join("agent/settings.json"),
        r#"{"ide":{"autoConnect":false}}"#,
    )
    .unwrap();
    let output = project
        .run("/ide status --json", &[("KIANA_IDE", "1")])
        .await;
    assert_eq!(ide_status(&output)["autoConnect"], false);
    assert!(!String::from_utf8_lossy(&output.stderr).contains("failed to connect to IDE"));
}

#[tokio::test]
async fn empty_lock_directory_and_non_git_cwd_degrade_cleanly() {
    let project = Project::new();
    let output = project.run("/ide status --json", &[]).await;
    let status = ide_status(&output);
    assert_eq!(status["connected"], false);
    assert_eq!(status["discovered"], json!([]));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("failed to connect to IDE"));

    let output = project.run("/worktree list", &[]).await;
    assert_eq!(output.status.code(), Some(1));
    let result = result(&output);
    assert_eq!(result["subtype"], "error_during_execution");
    assert_eq!(result["result"], "Not a git repository");
    assert_eq!(result["num_turns"], 0);
}

#[cfg(unix)]
#[tokio::test]
async fn startup_removes_stale_locks_but_warns_and_continues_on_connector_error() {
    let project = Project::new();
    let dead = project.lockfile(u32::MAX, "http");
    let output = project.run("/ide status --json", &[]).await;
    assert_eq!(ide_status(&output)["discovered"], json!([]));
    assert!(!dead.exists());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("failed to connect to IDE"));

    let live = project.lockfile(std::process::id(), "ws");
    let output = project.run("/ide status --json", &[]).await;
    assert_eq!(ide_status(&output)["connected"], false);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stderr.matches("Warning: failed to connect to IDE:").count(),
        1
    );
    assert!(
        stderr.contains("WebSocket transport, which is not implemented"),
        "{stderr}"
    );
    assert!(live.exists());
}
