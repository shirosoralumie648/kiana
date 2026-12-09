#![cfg(unix)]

use std::{fs, os::unix::fs::PermissionsExt, time::Duration};

use kiana_desktop_core::{HttpSidecarSupervisor, SidecarConfig, SidecarFailure};
use kiana_session_core::work_protocol::SCHEMA_VERSION;
use serde_json::{Value, json};
use tokio::runtime::Handle;

const HOST: &str = r#"#!/usr/bin/env python3
import json
import os
import pathlib
import signal
import sys

root = pathlib.Path(__file__).parent
with (root / "ready.json").open() as source:
    frame = json.load(source)
frame.setdefault("pid", os.getpid())
if (root / "crash-once").exists():
    (root / "crash-once").unlink()
    print("startup crashed with " + os.environ["KIANA_HOST_TOKEN"], file=sys.stderr, flush=True)
    sys.exit(1)
print(json.dumps(frame), flush=True)
signal.pause()
"#;

const HOST_CAPABILITIES: &[&str] = &[
    "rpc_v3",
    "workspace_fs",
    "lsp_bridge",
    "git_ops",
    "pty_terminal",
    "models",
    "fleet",
    "workflows",
    "charters",
];

fn host_frame() -> Value {
    json!({
        "ok": true,
        "protocol": "kiana-local-http-v1",
        "base_url": "http://127.0.0.1:12345",
        "ws_url": "ws://127.0.0.1:12345",
        "protocol_schema": SCHEMA_VERSION,
        "capabilities": HOST_CAPABILITIES,
    })
}

async fn read_endpoint(frame: &Value) -> Result<Value, SidecarFailure> {
    let directory = tempfile::tempdir().unwrap();
    let config = test_host(directory.path(), frame);
    let host = HttpSidecarSupervisor::start(&Handle::current(), config);
    let endpoint = tokio::time::timeout(Duration::from_secs(10), host.endpoint())
        .await
        .unwrap();
    host.stop().await;
    endpoint.map(|endpoint| serde_json::to_value(endpoint).unwrap())
}

fn test_host(directory: &std::path::Path, frame: &Value) -> SidecarConfig {
    let binary = directory.join("fake-http-host");
    fs::write(&binary, HOST).unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        directory.join("ready.json"),
        kiana_json::js_object::stringify(frame),
    )
    .unwrap();

    let mut config = SidecarConfig::new(binary);
    config.restart_backoff = [Duration::ZERO; 4];
    config
}

#[tokio::test]
async fn restarts_after_an_exit_and_retains_redacted_diagnostics() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("crash-once"), b"").unwrap();
    let config = test_host(directory.path(), &host_frame());
    let host = HttpSidecarSupervisor::start(&Handle::current(), config);
    tokio::time::timeout(Duration::from_secs(10), host.endpoint())
        .await
        .unwrap()
        .unwrap();
    let status = host.status();
    assert_eq!(status.state, kiana_desktop_core::SidecarState::Ready);
    assert_eq!(status.attempt, 1);
    assert_eq!(host.stderr_tail().trim(), "startup crashed with [redacted]");
    host.stop().await;
}

#[tokio::test]
async fn accepts_advertised_and_future_http_capabilities() {
    let mut with_extension = host_frame();
    with_extension["capabilities"]
        .as_array_mut()
        .unwrap()
        .push(json!("future_feature_v2"));

    for frame in [host_frame(), with_extension] {
        let endpoint = read_endpoint(&frame).await.unwrap();
        assert_eq!(endpoint["base_url"], frame["base_url"]);
        assert_eq!(endpoint["ws_url"], frame["ws_url"]);
    }
}

#[tokio::test]
async fn rejects_invalid_http_readiness_frames() {
    use SidecarFailure::{InvalidReadiness, ProtocolVersion};

    for (field, value, expected) in [
        ("pid", json!(0), InvalidReadiness),
        (
            "base_url",
            json!("http://192.0.2.1:12345"),
            InvalidReadiness,
        ),
        ("ws_url", json!("ws://192.0.2.1:12345"), InvalidReadiness),
        ("ws_url", json!("ws://127.0.0.1:12346"), InvalidReadiness),
        ("protocol", json!("kiana-local-http-v2"), ProtocolVersion),
        (
            "protocol_schema",
            json!(SCHEMA_VERSION + 1),
            ProtocolVersion,
        ),
        (
            "capabilities",
            json!(["rpc_v3", "rpc_v3"]),
            InvalidReadiness,
        ),
        (
            "capabilities",
            json!(["future_feature_v2", "future_feature_v2"]),
            InvalidReadiness,
        ),
        ("capabilities", json!([""]), InvalidReadiness),
        ("capabilities", json!(["Future_feature"]), InvalidReadiness),
        ("capabilities", json!(["future-feature"]), InvalidReadiness),
        ("capabilities", json!(["future__feature"]), InvalidReadiness),
        ("capabilities", json!(["future_feature_"]), InvalidReadiness),
        ("capabilities", json!(["_future_feature"]), InvalidReadiness),
        ("capabilities", json!(["futuré_feature"]), InvalidReadiness),
        ("capabilities", json!([42]), InvalidReadiness),
    ] {
        let mut frame = host_frame();
        frame[field] = value;
        assert_eq!(
            read_endpoint(&frame).await,
            Err(expected),
            "{field} = {}",
            frame[field]
        );
    }
}
