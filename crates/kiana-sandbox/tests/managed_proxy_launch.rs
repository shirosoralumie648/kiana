#![cfg(target_os = "linux")]

use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::time::Duration;

use kiana_sandbox::proxy::{ManagedProxyConfig, ProxyDenialReason};
use kiana_sandbox::{SandboxManager, SandboxPolicy, SandboxType, SpawnOptions};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[tokio::test]
#[ignore = "requires host TCP and isolated bubblewrap network namespaces"]
async fn bubblewrap_managed_proxy_isolated_from_host_and_closed_when_manager_drops() {
    let host = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("host test listener");
    let temporary = tempfile::tempdir().unwrap();
    let policy = SandboxPolicy::workspace_write(temporary.path())
        .with_managed_proxy(ManagedProxyConfig::default());
    let manager = SandboxManager::with_type(SandboxType::LinuxBubblewrap, policy, temporary.path())
        .expect("isolated bubblewrap backend");
    assert!(
        Path::new("/usr/bin/python3").is_file(),
        "the host fixture requires Python 3"
    );
    let script = r#"
import os, socket, sys, urllib.parse
proxy = urllib.parse.urlsplit(os.environ["HTTP_PROXY"])
assert os.environ["HTTPS_PROXY"] == os.environ["HTTP_PROXY"]
assert os.environ["ALL_PROXY"] == os.environ["HTTP_PROXY"]
assert os.environ["NO_PROXY"] == ""
assert "GITHUB_TOKEN" not in os.environ
def denied(family, kind):
    try:
        socket.socket(family, kind).close()
    except PermissionError:
        return
    raise AssertionError((family, kind))
denied(socket.AF_INET, socket.SOCK_DGRAM)
denied(socket.AF_INET6, socket.SOCK_STREAM)
denied(socket.AF_UNIX, socket.SOCK_STREAM)
for address in [("127.0.0.1", int(sys.argv[1])), ("1.1.1.1", 443), ("169.254.169.254", 80)]:
    try:
        socket.create_connection(address, 1).close()
    except OSError:
        continue
    raise AssertionError(address)
with socket.create_connection((proxy.hostname, proxy.port), 2) as stream:
    stream.sendall(b"CONNECT denied.example:443 HTTP/1.1\r\nHost: denied.example:443\r\n\r\n")
    assert stream.recv(128).startswith(b"HTTP/1.1 403")
print("ready", flush=True)
input()
for attempt in range(50):
    try:
        socket.create_connection((proxy.hostname, proxy.port), 0.1).close()
    except ConnectionRefusedError:
        break
    __import__("time").sleep(0.02)
else:
    raise AssertionError("managed listener did not shut down")
"#;
    let args = [
        "-c".into(),
        script.into(),
        host.local_addr().unwrap().port().to_string(),
    ];
    let options = SpawnOptions {
        env: Some(vec![(
            "GITHUB_TOKEN".into(),
            "should-not-be-in-workload".into(),
        )]),
        ..Default::default()
    };
    let mut child = manager
        .spawn_relayed("/usr/bin/python3", &args, &options)
        .unwrap();
    let mut stdout = BufReader::new(child.child_mut().stdout.take().unwrap());
    let mut stderr = child.child_mut().stderr.take().unwrap();
    let mut ready = String::new();
    tokio::time::timeout(Duration::from_secs(10), stdout.read_line(&mut ready))
        .await
        .unwrap()
        .unwrap();
    if ready != "ready\n" {
        let mut errors = String::new();
        stderr.read_to_string(&mut errors).await.unwrap();
        panic!("managed workload did not become ready: {errors}");
    }
    assert!(child.proxy_denials().iter().any(|denial| {
        denial.domain.as_deref() == Some("denied.example")
            && denial.reason == ProxyDenialReason::NotAllowed
    }));
    drop(manager);
    child
        .child_mut()
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"\n")
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(5), child.child_mut().wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
}
