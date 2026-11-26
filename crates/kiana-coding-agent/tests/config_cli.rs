//! 真实 CLI 的配置诊断与帮助文本验收。

use std::fs;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;

use tokio::process::Command;
use wiremock::MockServer;

fn create_workspace() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("workspace");
    fs::create_dir(root.path().join("agent")).expect("agent dir");
    fs::create_dir(root.path().join("project")).expect("project dir");
    root
}

fn write_models(root: &Path, base_url: &str) {
    let mut models = kiana_json::parse(
        r#"{
            "providers": {
                "e2e": {
                    "api": "openai-completions",
                    "apiKey": "e2e-not-a-secret",
                    "models": [
                        {
                            "id": "e2e-model",
                            "name": "E2E Model",
                            "contextWindow": 32000,
                            "maxTokens": 1024,
                            "input": ["text"]
                        },
                        {
                            "id": "e2e-model-b",
                            "name": "E2E Model B",
                            "contextWindow": 32000,
                            "maxTokens": 1024,
                            "input": ["text"]
                        }
                    ]
                }
            }
        }"#,
    )
    .expect("models JSON");
    models["providers"]["e2e"]["baseUrl"] = base_url.into();
    fs::write(
        root.join("agent/models.json"),
        kiana_json::stringify_pretty(&models, 2),
    )
    .expect("write models.json");
}

async fn run_cli(root: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
    command
        .args(args)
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
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(30), command.output())
        .await
        .unwrap_or_else(|_| panic!("kiana {args:?} did not exit within 30s"))
        .expect("run kiana")
}

async fn assert_config_error(root: &Path, args: &[&str], expected: &str) {
    let output = run_cli(root, args).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{args:?}: {stderr}");
    assert!(output.stdout.is_empty(), "{args:?}: {:?}", output.stdout);
    assert!(stderr.contains(expected), "{args:?}: {stderr}");

    match fs::read_dir(root.join("agent/sessions")) {
        Ok(mut sessions) => assert!(sessions.next().is_none(), "{args:?}: session created"),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => panic!("{args:?}: could not inspect sessions: {error}"),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_config_exits_one() {
    let workspace = create_workspace();
    let root = workspace.path();
    let provider = match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => Some(MockServer::builder().listener(listener).start().await),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            eprintln!("mock provider request count unavailable: {error}");
            None
        }
        Err(error) => panic!("bind mock provider: {error}"),
    };
    let base_url = provider
        .as_ref()
        .map(|server| format!("{}/v1", server.uri()))
        .unwrap_or_else(|| "http://127.0.0.1:1/v1".to_string());
    write_models(root, &base_url);

    let cases: &[(&[&str], &str)] = &[
        (&["--config", "=x"], "Error: invalid --config"),
        (&["--config", "theme"], "Error: invalid --config"),
        (&["--config", "a[]=1"], "Error: invalid --config"),
        (&["--config", "a[x]=1"], "Error: invalid --config"),
        (&["--config", "a[-1]=1"], "Error: invalid --config"),
        (&["--config", "a[2]=1"], "Error: invalid --config"),
        (
            &["--config", "a=1", "--config", "a.b=1"],
            "Error: invalid --config",
        ),
        (
            &["--config-json", "[]"],
            "Error: --config-json must be a JSON object",
        ),
        (&["--config-json", "{bad"], "Error: invalid --config-json"),
        (
            &["--settings", "/nonexistent.json"],
            "Error: Settings file not found:",
        ),
        (
            &["--settings", "{bad"],
            "Error: Invalid JSON provided to --settings",
        ),
        (
            &["--settings", "[]"],
            "Error: --settings must be a JSON object",
        ),
        (
            &["--settings", "-"],
            "Error: Invalid JSON provided to --settings",
        ),
        (
            &["--no-config=true"],
            "Error: --no-config does not take a value",
        ),
        (
            &["--no-config=false"],
            "Error: --no-config does not take a value",
        ),
    ];
    for (flags, expected) in cases {
        let mut args = vec![
            "--provider",
            "e2e",
            "--model",
            "e2e-model",
            "--print",
            "probe",
        ];
        args.extend_from_slice(flags);
        assert_config_error(root, &args, expected).await;
    }
    assert_config_error(
        root,
        &["--print", "--settings", "-"],
        "Error: --settings - cannot share stdin with the prompt",
    )
    .await;
    if let Some(provider) = provider {
        assert!(
            provider
                .received_requests()
                .await
                .expect("recorded mock requests")
                .is_empty(),
            "invalid arguments reached the mock provider"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn help_matches_golden() {
    let root = create_workspace();
    let output = run_cli(root.path(), &["--help"]).await;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(output.stdout, include_bytes!("golden/help.txt"));
    assert!(output.stderr.is_empty(), "{stderr}");
}
