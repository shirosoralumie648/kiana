//! Process-level Mesh CLI tests, including the native WebSocket client.

use std::fs;
use std::io;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use kiana_server::mesh_client::{
    MeshCapability, MeshOperation, MeshTaskDispatch, MeshTaskStatus, MeshWireFrame,
};
use serde_json::{Value, json};

#[path = "connect_cli/mock_relay.rs"]
mod mock_relay;

const TEST_TOKEN: &str = "mesh-integration-test-secret";

fn command(workspace: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kiana"));
    command
        .arg("connect")
        .args(args)
        .current_dir(workspace)
        .env("HOME", workspace)
        .env("USERPROFILE", workspace)
        .env("KIANA_CODING_AGENT_DIR", workspace.join("agent"))
        .env_remove("KIANA_MESH_RELAY")
        .env_remove("KIANA_MESH_DEVICE_ID")
        .env_remove("KIANA_MESH_DEVICE_TOKEN")
        .env_remove("KIANA_MESH_TOKEN")
        .env_remove("KIANA_MESH_TEST_TOKEN")
        .env_remove("KIANA_OFFLINE")
        .stdin(Stdio::null());
    command
}

fn run(workspace: &Path, args: &[&str]) -> Output {
    command(workspace, args)
        .output()
        .expect("run kiana connect")
}

fn plan(result: Output) -> Value {
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    serde_json::from_slice(&result.stdout).expect("read JSON dry-run plan")
}

fn stderr(result: Output) -> String {
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    String::from_utf8(result.stderr).expect("UTF-8 stderr")
}

#[test]
fn help_shows_all_connect_options_without_relay_or_credentials() {
    let temp = tempfile::tempdir().expect("workspace");
    let result = run(temp.path(), &["--help"]);
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    let stdout = String::from_utf8(result.stdout).expect("UTF-8 help");
    for entry in [
        "Usage: kiana connect",
        "--relay",
        "--device-id",
        "--allow-root",
        "--ceiling-readonly",
        "--allow-write",
        "--allow-execute",
        "--allow-network",
        "--require-e2ee",
        "--ephemeral",
        "--dry-run",
        "--json",
        "--help",
    ] {
        assert!(stdout.contains(entry), "missing {entry}");
    }
}

#[test]
fn live_mode_requires_environment_credentials_without_echoing_secret_arguments() {
    let workspace = tempfile::tempdir().expect("workspace");
    let relay = "ws://127.0.0.1:1/mesh";
    let args = ["--relay", relay, "--device-id", "dev-1"];
    let missing = run(workspace.path(), &args);
    assert!(stderr(missing).contains("token environment variable"));
    let invalid = command(workspace.path(), &args)
        .env("KIANA_MESH_TOKEN", "invalid credential secret")
        .output()
        .unwrap();
    let error = stderr(invalid);
    assert!(error.contains("invalid device credential"));
    assert!(!error.contains("secret"));
    let argument = run(workspace.path(), &["--token", TEST_TOKEN]);
    let error = stderr(argument);
    assert!(error.contains("unknown argument"));
    assert!(!error.contains(TEST_TOKEN));
    let query = format!("{relay}?token={TEST_TOKEN}");
    let error = stderr(run(
        workspace.path(),
        &["--relay", &query, "--device-id", "dev-1"],
    ));
    assert!(error.contains("--token-env"));
    assert!(!error.contains(TEST_TOKEN));
}

#[test]
fn live_options_validate_without_reading_the_token_in_dry_run() {
    let workspace = tempfile::tempdir().unwrap();
    for args in [
        &["--token-env"][..],
        &["--token-env", "KEY=value"],
        &["--max-reconnects", "-1"],
        &["--max-reconnects", "4294967296"],
    ] {
        let error = stderr(run(workspace.path(), args));
        assert!(error.contains(args[0]), "{error}");
    }
    let with_flags = run(
        workspace.path(),
        &[
            "--dry-run",
            "--json",
            "--token-env",
            "KIANA_MESH_TEST_TOKEN",
            "--max-reconnects",
            "0",
            "--auto-approve-readonly",
        ],
    );
    let original = run(workspace.path(), &["--dry-run", "--json"]);
    assert_eq!(with_flags.stdout, original.stdout);
    assert_eq!(plan(with_flags), plan(original));
}

#[test]
fn offline_environment_blocks_live_connect_but_preserves_dry_run() {
    let workspace = tempfile::tempdir().unwrap();
    let offline = command(workspace.path(), &[])
        .env("KIANA_OFFLINE", "TRUE")
        .output()
        .unwrap();
    assert!(stderr(offline).contains("offline mode"));
    let dry_run = command(workspace.path(), &["--dry-run", "--json"])
        .env("KIANA_OFFLINE", "TRUE")
        .output()
        .unwrap();
    assert_eq!(plan(dry_run)["endpoint"], Value::Null);
}

#[test]
fn dry_run_redacts_the_relay_and_defaults_to_a_closed_readonly_ceiling() {
    let temp = tempfile::tempdir().expect("workspace");
    let result = command(
        temp.path(),
        &[
            "--dry-run",
            "--json",
            "--relay",
            "wss://relay.example/api/v1/mesh/connect?token=query-secret",
            "--device-id",
            "device-1",
        ],
    )
    .env("KIANA_MESH_DEVICE_TOKEN", "device-secret")
    .output()
    .expect("run kiana connect");
    assert!(!String::from_utf8_lossy(&result.stdout).contains("secret"));
    assert_eq!(
        plan(result),
        json!({
            "endpoint": "wss://relay.example/api/v1/mesh/connect",
            "device_id": "device-1",
            "ceiling": {
                "allow_read": true,
                "allow_write": false,
                "allow_execute": false,
                "allow_network": false,
                "require_step_up_for_writes": true,
            },
            "allowed_workspace_roots": [],
            "require_e2ee": false,
            "ephemeral": false,
        })
    );
}

#[test]
fn normalizes_and_deduplicates_explicit_workspace_roots() {
    let temp = tempfile::tempdir().expect("workspace");
    fs::create_dir(temp.path().join("a")).expect("first root");
    fs::create_dir(temp.path().join("b")).expect("second root");
    let value = plan(run(
        temp.path(),
        &[
            "--dry-run",
            "--json",
            "--allow-root",
            "./a",
            "--allow-root",
            "a",
            "--allow-root",
            "b",
            "--allow-write",
            "--allow-execute",
            "--allow-network",
        ],
    ));
    assert_eq!(
        value["allowed_workspace_roots"],
        json!([
            fs::canonicalize(temp.path().join("a")).unwrap(),
            fs::canonicalize(temp.path().join("b")).unwrap(),
        ])
    );
    assert_eq!(value["ceiling"]["allow_write"], true);
    assert_eq!(value["ceiling"]["allow_execute"], true);
    assert_eq!(value["ceiling"]["allow_network"], true);
    assert_eq!(value["ceiling"]["require_step_up_for_writes"], true);
}

#[test]
fn disallows_cleartext_remotely_or_with_an_implicit_loopback_relay() {
    let temp = tempfile::tempdir().expect("workspace");
    for relay in ["ws://relay.example/connect", "ws://[::1]/connect"] {
        let invalid = run(temp.path(), &["--dry-run", "--relay", relay]);
        assert!(stderr(invalid).contains("wss://"));
    }

    let implicit = command(temp.path(), &["--dry-run"])
        .env("KIANA_MESH_RELAY", "ws://127.0.0.1/connect")
        .output()
        .expect("run kiana connect");
    assert!(stderr(implicit).contains("explicit ws:// loopback"));

    for relay in ["ws://127.0.0.1:8080/connect", "ws://localhost:8080/connect"] {
        let allowed = run(temp.path(), &["--dry-run", "--json", "--relay", relay]);
        assert_eq!(plan(allowed)["endpoint"], relay);
    }
}

#[test]
fn rejects_embedded_url_credentials_without_echoing_them() {
    let temp = tempfile::tempdir().expect("workspace");
    let result = run(
        temp.path(),
        &[
            "--dry-run",
            "--relay",
            "wss://user:relay-secret@relay.example/connect",
        ],
    );
    let error = stderr(result);
    assert!(error.contains("invalid relay URL"));
    assert!(!error.contains("relay-secret"));
}

#[test]
fn e2ee_and_ephemeral_flags_survive_validation_without_creating_device_state() {
    let temp = tempfile::tempdir().expect("workspace");
    let value = plan(run(
        temp.path(),
        &[
            "--require-e2ee",
            "--ephemeral",
            "--ceiling-readonly",
            "--dry-run",
            "--json",
        ],
    ));
    assert_eq!(value["require_e2ee"], true);
    assert_eq!(value["ephemeral"], true);
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    assert!(
        stderr(run(temp.path(), &["--ephemeral", "--persist-device"])).contains("unknown argument")
    );
}

#[test]
fn rejects_unsafe_or_missing_roots() {
    let temp = tempfile::tempdir().expect("workspace");
    let project = temp.path().join("project");
    fs::create_dir(&project).expect("project");
    fs::write(project.join("file"), "data").expect("file fixture");
    for root in [
        "..",
        "../project",
        "missing",
        "file",
        temp.path().to_str().unwrap(),
    ] {
        let result = run(&project, &["--dry-run", "--json", "--allow-root", root]);
        assert!(stderr(result).contains("--allow-root"), "root {root}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(temp.path(), project.join("escape")).expect("escaping symlink");
        let result = run(&project, &["--dry-run", "--json", "--allow-root", "escape"]);
        assert!(stderr(result).contains("outside the current workspace"));
    }
}

#[test]
fn readonly_and_elevating_flags_cannot_be_combined() {
    let temp = tempfile::tempdir().expect("workspace");
    for flag in ["--allow-write", "--allow-execute", "--allow-network"] {
        let result = run(temp.path(), &["--dry-run", flag, "--ceiling-readonly"]);
        assert!(stderr(result).contains("--ceiling-readonly conflicts"));
    }
}

#[test]
#[cfg(any(target_os = "linux", windows))]
fn authenticates_to_a_loopback_relay_and_limits_remote_reads() {
    let workspace = tempfile::tempdir().unwrap();
    let listener = match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => listener,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            assert_ne!(
                std::env::var("KIANA_REQUIRE_MESH_TCP_TEST").as_deref(),
                Ok("1"),
                "The required loopback TCP listener could not bind: {error}",
            );
            eprintln!(
                "Loopback TCP listener denied ({error}); exercising the transport error path"
            );
            assert_transport_error(workspace.path());
            return;
        }
        Err(error) => panic!("cannot bind loopback listener: {error}"),
    };
    let inside = workspace.path().join("allowed");
    fs::create_dir(&inside).unwrap();
    fs::write(inside.join("file.txt"), "a harmless workspace excerpt\n").unwrap();
    fs::write(inside.join("large.txt"), "x".repeat(4097)).unwrap();
    let outside = fs::canonicalize(workspace.path())
        .unwrap()
        .join("outside.txt");
    fs::write(&outside, "out-of-scope content").unwrap();
    fs::hard_link(&outside, inside.join("hardlink.txt")).unwrap();
    let endpoint = format!("ws://{}/mesh", listener.local_addr().unwrap());
    let mut cli = mock_relay::Cli::spawn(
        command(
            workspace.path(),
            &[
                "--relay",
                &endpoint,
                "--device-id",
                "dev-1",
                "--token-env",
                "KIANA_MESH_TEST_TOKEN",
                "--max-reconnects",
                "0",
                "--allow-root",
                "allowed",
                "--allow-write",
                "--auto-approve-readonly",
                "--ephemeral",
                "--json",
            ],
        )
        .env("KIANA_MESH_TEST_TOKEN", TEST_TOKEN),
    );
    let mut relay = mock_relay::Relay::accept(&listener, &mut cli, TEST_TOKEN);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let expires_at = u64::try_from(now.as_millis()).unwrap() + 50_000;
    relay.send(&MeshWireFrame::DeviceHello {
        device_id: "dev-1".into(),
        heartbeat_interval_ms: 20_000,
        expires_at,
    });
    relay.send(&dispatch("read", json!({"path": "file.txt"}), expires_at));
    assert_eq!(
        relay.result("read"),
        (
            MeshTaskStatus::Completed,
            Some(json!("a harmless workspace excerpt\n")),
            None
        )
    );
    for (id, path) in [
        ("outside", outside.to_str().unwrap()),
        ("hardlink", "hardlink.txt"),
        ("size-limit", "large.txt"),
    ] {
        relay.send(&dispatch(id, json!({"path": path}), expires_at));
        let (status, output, error) = relay.result(id);
        assert_eq!(status, MeshTaskStatus::Failed);
        assert!(output.is_none());
        assert!(error.is_some());
    }
    let MeshWireFrame::TaskDispatch(mut write) = dispatch(
        "write",
        json!({"path": "file.txt", "text": "new"}),
        expires_at,
    ) else {
        unreachable!();
    };
    write.operation = MeshOperation::Write;
    relay.send(&MeshWireFrame::TaskDispatch(write));
    let (status, output, error) = relay.result("write");
    assert_eq!(status, MeshTaskStatus::Failed);
    assert!(output.is_none());
    assert!(error.unwrap().contains("Step-Up"));
    assert_eq!(
        fs::read_to_string(inside.join("file.txt")).unwrap(),
        "a harmless workspace excerpt\n"
    );
    assert!(!workspace.path().join("agent").exists());

    #[cfg(unix)]
    {
        cli.interrupt();
        relay.finish_close();
        assert_eq!(
            plan(cli.output()),
            json!({
                "authenticated_connections": 1,
                "reconnect_attempts": 0,
                "tasks_completed": 1,
                "tasks_failed": 4,
                "tasks_cancelled": 0,
            }),
        );
    }
    #[cfg(not(unix))]
    {
        relay.send_close();
        assert!(stderr(cli.output()).contains("relay WebSocket connection failed"));
    }
}

fn dispatch(id: &str, payload: Value, expires_at: u64) -> MeshWireFrame {
    MeshWireFrame::TaskDispatch(MeshTaskDispatch {
        task_id: id.into(),
        device_id: "dev-1".into(),
        expires_at,
        ephemeral: false,
        capability: MeshCapability::Filesystem,
        required_capabilities: vec![MeshCapability::Filesystem],
        operation: MeshOperation::Read,
        summary: "test file access".into(),
        payload: payload.as_object().cloned(),
        envelope: None,
    })
}

fn assert_transport_error(workspace: &Path) {
    let result = command(
        workspace,
        &[
            "--relay",
            "ws://127.0.0.1:1/mesh",
            "--device-id",
            "dev-1",
            "--max-reconnects",
            "0",
        ],
    )
    .env("KIANA_MESH_TOKEN", TEST_TOKEN)
    .output()
    .unwrap();
    let error = stderr(result);
    assert!(
        error.contains("relay WebSocket connection failed"),
        "{error}"
    );
    assert!(!error.contains(TEST_TOKEN));
}
