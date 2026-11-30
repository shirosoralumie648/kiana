use std::{path::PathBuf, time::Duration};

use kiana_desktop_core::{SidecarConfig, SidecarState, SidecarSupervisor};
use tokio_util::sync::CancellationToken;

const TEST_TIMEOUT: Duration = Duration::from_secs(10);

async fn wait_for(
    supervisor: &mut SidecarSupervisor,
    cancel: &CancellationToken,
    state: SidecarState,
) {
    tokio::time::timeout(TEST_TIMEOUT, async {
        if supervisor.status().state == state {
            return;
        }
        while supervisor.changed(cancel).await.unwrap().state != state {}
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "Timed out waiting for {state:?}; status {:?}",
            supervisor.status()
        )
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_host_handshake_snapshot_busy_and_shutdown_when_available() {
    let binary = std::env::var_os("KIANA_HOST_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/data/cargo-target/debug/kiana-host"));
    if !binary.is_file() {
        eprintln!("Host binary unavailable: {}", binary.display());
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let session = directory.path().join("live.jsonl");
    let cancel = CancellationToken::new();
    let config = SidecarConfig::new(&binary, &session);
    let schema = config.read_schema(&cancel).await.unwrap();
    assert_eq!(schema["schema_version"], 3);
    let mut host = SidecarSupervisor::start(config, &cancel);
    wait_for(&mut host, &cancel, SidecarState::Ready).await;
    let link = host.link().unwrap();
    assert_eq!(link.hello().schema_version, 3);
    let event = tokio::time::timeout(TEST_TIMEOUT, link.next_event(&cancel))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.event_type, "foreground.snapshot");
    let snapshot = link.foreground_snapshot(&cancel).await.unwrap();
    assert_eq!(snapshot.session_id, link.hello().session_id);

    let mut second = SidecarSupervisor::start(SidecarConfig::new(&binary, session), &cancel);
    wait_for(&mut second, &cancel, SidecarState::Failed).await;
    assert_eq!(second.status().attempt, 0);
    assert_eq!(
        second.status().failure,
        Some(kiana_desktop_core::SidecarFailure::SessionBusy)
    );
    assert!(second.stderr_tail().contains("E_SESSION_BUSY"));

    tokio::time::timeout(TEST_TIMEOUT, host.stop(&cancel))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(host.status().state, SidecarState::Stopped);
}

#[cfg(unix)]
mod unix {
    use std::{fs, os::unix::fs::PermissionsExt, path::Path, time::Instant};

    use kiana_desktop_core::{
        HostLink, HostLinkError, MAX_LINE_BYTES, SidecarFailure, generate_host_token,
        idempotency_key,
    };
    use kiana_json::js_object::stringify;
    use kiana_session_core::work_protocol::hello::Limits;
    use serde_json::{Map, json};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        sync::oneshot,
    };

    use super::*;

    const HOST: &str = r#"#!/usr/bin/env python3
import json
import os
import pathlib
import subprocess
import sys
import time
import uuid

assert len(sys.argv) == 3 and sys.argv[1] == "--session"
session = pathlib.Path(sys.argv[2])
token = os.environ["KIANA_HOST_TOKEN"]
assert len(token) == 64 and all(c in "0123456789abcdef" for c in token)
assert all(token not in arg for arg in sys.argv)
mode = session.name

if mode == "busy":
    print("E_SESSION_BUSY: writer lease held", file=sys.stderr, flush=True)
    sys.exit(4)

def read():
    return json.loads(sys.stdin.readline())

def response(req, result):
    print(json.dumps(dict(v=1, id=req["id"], result=result)), flush=True)

hello = read()
assert hello["v"] == 1 and hello["schema_version"] == 3 and hello["kind"] == "command"
assert hello["method"] == "hello" and hello["params"]["token"] == token
assert hello["params"]["protocol_schema"] == {"min":3,"max":3}
if mode in ("E_TOKEN_INVALID", "E_PROTOCOL_VERSION", "E_ALREADY_INITIALIZED"):
    print(json.dumps(dict(v=1, id=hello["id"], error=dict(code=mode,
        message_key="test.error", message_args=[], retryable=False))), flush=True)
    sys.exit(0)

with open(session.with_name("limits.json")) as source:
    limits = json.load(source)
result = dict(protocol=1, protocol_schema=3, schema_version=3, work_ledger_schema=3,
    server=dict(name="kiana", version="VERSION_PLACEHOLDER", build=""),
    identity=dict(client_id=str(uuid.uuid4()), principal_id="local", purpose="desktop",
        expires_at_ms=None),
    features=[], capabilities=[], locale="en", limits=limits, effective_limits=limits,
    server_time_ms=0, last_seq=0, ack_watermark=0, session_id="session",
    watermark_seq=0, legacy_projection=False)
if mode == "token-mismatch":
    result["token"] = ("0" if token[0] != "0" else "1") + token[1:]
if mode == "identity-mismatch":
    result["identity"]["principal_id"] = "Local"
if mode == "unexpected-token-type":
    result["token"] = 0
if mode == "line-limit":
    sys.stdout.write("x" * (8 * 1024 * 1024 + 1))
    sys.stdout.flush()
    sys.exit(0)
response(hello, result)

if mode == "fail":
    print("\x1b[31msk-SECRET-DO-NOT-LEAK\x1b[0m " + token, file=sys.stderr, flush=True)
    print("-----BEGIN PRIVATE KEY-----\nPRIVATE-KEY-CONTENT\n-----END PRIVATE KEY-----", file=sys.stderr, flush=True)
    time.sleep(0.06)
    sys.exit(3)
if mode == "reverse":
    first, second = read(), read()
    response(second, second["params"])
    response(first, first["params"])
if mode == "hang":
    child = subprocess.Popen(["/bin/sh", "-c", 'read ignored; : > "$1"', "test",
        str(session.with_name("child-survived"))], stdin=subprocess.PIPE)
    session.with_name("child-pid").write_text(str(child.pid))
if mode == "stderr-tail":
    for index in range(64):
        print("x" * 512 + str(index), file=sys.stderr)
    print("tail marker", file=sys.stderr, flush=True)
request = read()
assert request["method"] == "shutdown"
session.with_name("shutdown-observed").write_text(request["params"]["reason"])
if mode == "hang":
    time.sleep(60)
response(request, dict(accepted=True))
"#;

    fn fixture(directory: &Path, mode: &str) -> SidecarConfig {
        let binary = directory.join("fake-host");
        fs::write(
            &binary,
            HOST.replace("VERSION_PLACEHOLDER", env!("CARGO_PKG_VERSION")),
        )
        .unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(
            directory.join("limits.json"),
            stringify(&json!(Limits::default())),
        )
        .unwrap();
        let mut config = SidecarConfig::new(binary, directory.join(mode));
        config.startup_timeout = Duration::from_secs(2);
        config.shutdown_grace = Duration::from_millis(350);
        config.restart_backoff = [Duration::from_millis(30); 3];
        config
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stdio_correlates_reordered_responses_and_shuts_down_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let mut host = SidecarSupervisor::start(fixture(dir.path(), "reverse"), &cancel);
        wait_for(&mut host, &cancel, SidecarState::Ready).await;
        let link = host.link().unwrap();
        assert_eq!(
            link.request("work.verify", Map::new(), &cancel).await,
            Err(HostLinkError::from(
                kiana_session_core::work_protocol::errors::ErrorCode::DeprecatedMethod
            ))
        );
        let map = |n| Map::from_iter([("n".into(), json!(n))]);
        let request = async {
            tokio::join!(
                link.request("focus.use", map(1), &cancel),
                link.request("inbox.read", map(2), &cancel),
            )
        };
        let (first, second) = tokio::time::timeout(TEST_TIMEOUT, request).await.unwrap();
        assert_eq!(first.unwrap()["n"], 1);
        assert_eq!(second.unwrap()["n"], 2);
        host.stop(&cancel).await.unwrap();
        host.stop(&cancel).await.unwrap();
        assert_eq!(host.status().state, SidecarState::Stopped);
        assert_eq!(
            fs::read_to_string(dir.path().join("shutdown-observed")).unwrap(),
            "desktop_exit"
        );
        assert_eq!(
            uuid::Uuid::parse_str(&idempotency_key())
                .unwrap()
                .get_version_num(),
            4
        );
    }

    #[tokio::test]
    async fn handshake_errors_fail_closed() {
        let cancel = CancellationToken::new();
        for (mode, error) in [
            ("token-mismatch", HostLinkError::TokenInvalid),
            ("identity-mismatch", HostLinkError::TokenInvalid),
            ("unexpected-token-type", HostLinkError::TokenInvalid),
            ("E_TOKEN_INVALID", HostLinkError::TokenInvalid),
            ("E_PROTOCOL_VERSION", HostLinkError::ProtocolVersion),
            ("E_ALREADY_INITIALIZED", HostLinkError::AlreadyInitialized),
            ("line-limit", HostLinkError::LineTooLong),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut host = SidecarSupervisor::start(fixture(dir.path(), mode), &cancel);
            wait_for(&mut host, &cancel, SidecarState::Failed).await;
            assert_eq!(
                host.status().failure,
                Some(SidecarFailure::Link(error)),
                "{mode}"
            );
            assert!(host.link().is_none());
            assert_eq!(
                host.status().attempt,
                if mode == "line-limit" { 3 } else { 0 }
            );
        }
        assert_eq!(MAX_LINE_BYTES, 8 * 1024 * 1024);
    }

    #[tokio::test]
    async fn cancellation_interrupts_handshake_and_closes_pipes() {
        let (client, server) = tokio::io::duplex(4096);
        let (reader, writer) = tokio::io::split(client);
        let cancel = CancellationToken::new();
        let token = generate_host_token().unwrap();
        let child_cancellation = cancel.clone();
        let connecting = tokio::spawn(async move {
            HostLink::connect(reader, writer, &token, "en", &child_cancellation).await
        });
        let mut server = BufReader::new(server);
        let mut hello = String::new();
        tokio::time::timeout(TEST_TIMEOUT, server.read_line(&mut hello))
            .await
            .unwrap()
            .unwrap();
        assert!(hello.contains("\"method\":\"hello\""));
        cancel.cancel();
        let result = tokio::time::timeout(TEST_TIMEOUT, connecting)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(result, Err(HostLinkError::Cancelled)));
        assert_eq!(
            tokio::time::timeout(TEST_TIMEOUT, server.read_line(&mut String::new()))
                .await
                .unwrap()
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn cancellation_of_written_request_preserves_connection() {
        let (io, mut server) = tokio::io::duplex(4096);
        let (reader, writer) = tokio::io::split(io);
        let (received, received_request) = oneshot::channel();
        let token = generate_host_token().unwrap();
        let echo = token.clone();
        let server_task = tokio::spawn(async move {
            let mut server = BufReader::new(&mut server);
            let mut line = String::new();
            server.read_line(&mut line).await.unwrap();
            let request: serde_json::Value = serde_json::from_str(&line).unwrap();
            let limits = Limits::default();
            let response = json!({
                "v":1, "id":request["id"], "result":{
                    "token":echo, "protocol":1, "protocol_schema":3, "schema_version":3,
                    "work_ledger_schema":3, "server":{"name":"kiana","version":env!("CARGO_PKG_VERSION"),"build":""},
                    "identity":{"client_id":idempotency_key(),"principal_id":"local","purpose":"desktop","expires_at_ms":null},
                    "features":[],"capabilities":[],"locale":"en","limits":limits,"effective_limits":limits,
                    "server_time_ms":0,"last_seq":0,"ack_watermark":0,"session_id":"session","watermark_seq":0,"legacy_projection":false
                }
            });
            server
                .get_mut()
                .write_all(format!("{}\n", stringify(&response)).as_bytes())
                .await
                .unwrap();
            line.clear();
            server.read_line(&mut line).await.unwrap();
            received.send(()).unwrap();
            line.clear();
            server.read_line(&mut line).await.unwrap();
            let request: serde_json::Value = serde_json::from_str(&line).unwrap();
            let response = json!({"v":1,"id":request["id"],"result":{"ok":true}});
            server
                .get_mut()
                .write_all(format!("{}\n", stringify(&response)).as_bytes())
                .await
                .unwrap();
        });

        tokio::time::timeout(TEST_TIMEOUT, async {
            let active = CancellationToken::new();
            let link = HostLink::connect(reader, writer, &token, "en", &active)
                .await
                .unwrap();
            let pending = active.child_token();
            let request_link = link.clone();
            let request_cancel = pending.clone();
            let request = tokio::spawn(async move {
                request_link
                    .request("focus.use", Map::new(), &request_cancel)
                    .await
            });
            received_request.await.unwrap();
            pending.cancel();
            assert_eq!(request.await.unwrap(), Err(HostLinkError::Cancelled));
            assert_eq!(
                link.request("inbox.read", Map::new(), &active)
                    .await
                    .unwrap(),
                json!({"ok":true})
            );
        })
        .await
        .unwrap();
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn retries_then_fails_and_stderr_is_redacted() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let defaults = SidecarConfig::new("kiana-host", "session");
        assert_eq!(
            defaults.restart_backoff.map(|delay| delay.as_millis()),
            [250, 500, 1000]
        );
        let mut host = SidecarSupervisor::start(fixture(dir.path(), "fail"), &cancel);
        assert_eq!(host.status().state, SidecarState::Starting);
        let mut statuses = vec![];
        tokio::time::timeout(TEST_TIMEOUT, async {
            loop {
                let status = host.changed(&cancel).await.unwrap();
                statuses.push((status.state, status.attempt));
                if status.state == SidecarState::Failed {
                    break;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(
            statuses,
            [
                (SidecarState::Ready, 0),
                (SidecarState::Degraded, 0),
                (SidecarState::Restarting, 1),
                (SidecarState::Ready, 1),
                (SidecarState::Degraded, 1),
                (SidecarState::Restarting, 2),
                (SidecarState::Ready, 2),
                (SidecarState::Degraded, 2),
                (SidecarState::Restarting, 3),
                (SidecarState::Ready, 3),
                (SidecarState::Degraded, 3),
                (SidecarState::Failed, 3),
            ]
        );
        let tail = host.stderr_tail();
        assert!(tail.contains("[redacted] [redacted]"));
        assert!(!tail.contains("sk-SECRET-DO-NOT-LEAK"));
        assert!(!tail.contains("PRIVATE-KEY-CONTENT"));
        assert!(
            !tail
                .split_whitespace()
                .any(|word| word.len() == 64 && word.bytes().all(|b| b.is_ascii_hexdigit()))
        );
    }

    #[tokio::test]
    async fn stderr_tail_is_bounded_and_keeps_recent_records() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let mut host = SidecarSupervisor::start(fixture(dir.path(), "stderr-tail"), &cancel);
        wait_for(&mut host, &cancel, SidecarState::Ready).await;
        host.stop(&cancel).await.unwrap();
        let tail = host.stderr_tail();
        assert!(tail.len() <= kiana_desktop_core::sidecar::STDERR_TAIL_BYTES);
        assert!(tail.ends_with("tail marker\n"));
        assert!(!tail.contains(&format!("{}0\n", "x".repeat(512))));
    }

    #[tokio::test]
    async fn stop_kills_the_process_group_after_grace() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let config = fixture(dir.path(), "hang");
        let grace = config.shutdown_grace;
        let mut host = SidecarSupervisor::start(config, &cancel);
        wait_for(&mut host, &cancel, SidecarState::Ready).await;
        let start = Instant::now();
        host.stop(&cancel).await.unwrap();
        assert!(start.elapsed() >= grace);
        assert_eq!(host.status().state, SidecarState::Stopped);
        assert!(dir.path().join("shutdown-observed").exists());
        let pid: i32 = fs::read_to_string(dir.path().join("child-pid"))
            .unwrap()
            .parse()
            .unwrap();
        #[cfg(target_os = "linux")]
        if let Ok(status) = fs::read_to_string(format!("/proc/{pid}/stat")) {
            assert_eq!(status.split_once(") ").unwrap().1.as_bytes()[0], b'Z');
        }
        #[cfg(not(target_os = "linux"))]
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    }
}
