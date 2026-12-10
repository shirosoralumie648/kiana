use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use kiana_desktop_shell::{
    commands::{Backend, CommandName},
    live_backend::{
        HostLaunchOptions, LiveHostBackend, resolve_host_binary, sync_status_from_local_settings,
    },
};
use kiana_json::js_object::stringify;
use serde_json::json;

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "{prefix}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => panic!("{err}"),
            }
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn locate_kiana_host() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("KIANA_HOST_BIN") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let bin_name = format!("kiana-host{ext}");
    let mut candidates = Vec::new();
    if let Some(target_dir) = std::env::var_os("CARGO_TARGET_DIR") {
        let base = PathBuf::from(target_dir);
        candidates.push(base.join("debug").join(&bin_name));
        candidates.push(base.join("release").join(&bin_name));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(deps_dir) = exe.parent()
        && let Some(profile_dir) = deps_dir.parent()
    {
        candidates.push(profile_dir.join(&bin_name));
    }
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent);
    if let Some(root) = workspace_root {
        candidates.push(root.join("target").join("debug").join(&bin_name));
        candidates.push(root.join("target").join("release").join(&bin_name));
    }
    candidates.into_iter().find(|path| path.is_file())
}

#[test]
fn live_http_sidecar_restarts_and_restricts_origins() {
    let host_bin = locate_kiana_host().expect("build kiana-host before running this test");
    let dir = TempDir::new("kiana-desktop-local-http");
    let backend = LiveHostBackend::start_with_daemon(HostLaunchOptions {
        host_bin: Some(host_bin),
        workspace: Some(dir.0.clone()),
    })
    .unwrap();
    let command = CommandName::GetDaemonEndpoint.decode(json!({})).unwrap();
    let ready = command.dispatch(&backend).unwrap();
    assert_eq!(ready.as_object().unwrap().len(), 3);
    let token = ready["token"].as_str().unwrap();
    assert!(token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let address = ready["base_url"]
        .as_str()
        .unwrap()
        .strip_prefix("http://")
        .unwrap();
    assert!(address.starts_with("127.0.0.1:"));
    assert_eq!(ready["ws_url"], format!("ws://{address}"));
    for origin in [
        "tauri://localhost",
        "http://tauri.localhost",
        "https://tauri.localhost",
    ] {
        assert_eq!(space_status(address, origin, token), 200, "{origin}");
    }
    assert_eq!(space_status(address, "https://example.com", token), 403);

    assert_eq!(backend.host_status().unwrap()["state"], "ready");
    assert_eq!(backend.host_restart().unwrap()["state"], "ready");
    let next = command.dispatch(&backend).unwrap();
    let new_token = next["token"].as_str().unwrap();
    assert!(new_token != token, "restarted child reused its token");
    let address = next["base_url"]
        .as_str()
        .unwrap()
        .strip_prefix("http://")
        .unwrap();
    assert_eq!(space_status(address, "tauri://localhost", new_token), 200);
    assert_eq!(space_status(address, "tauri://localhost", token), 401);
    backend.shutdown();
    assert_eq!(backend.host_status().unwrap()["state"], "stopped");
    assert!(backend.get_daemon_endpoint().is_err());
    assert!(backend.host_restart().is_err());
    assert!(
        std::net::TcpStream::connect_timeout(&address.parse().unwrap(), Duration::from_secs(1))
            .is_err()
    );
}

fn space_status(address: &str, origin: &str, token: &str) -> u16 {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpStream,
    };

    let mut socket =
        TcpStream::connect_timeout(&address.parse().unwrap(), Duration::from_secs(3)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    write!(socket, "GET /api/v1/spaces HTTP/1.1\r\nHost: {address}\r\nOrigin: {origin}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n").unwrap();
    let mut line = String::new();
    BufReader::new(socket).read_line(&mut line).unwrap();
    line.split_ascii_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn resolve_host_binary_rejects_missing_explicit_path() {
    let missing = Path::new("/nonexistent/kiana-host-does-not-exist");
    let err = resolve_host_binary(Some(missing)).unwrap_err();
    assert!(err.contains("host binary not found"));
}

#[test]
fn sync_status_reads_layer_metadata_without_exposing_settings_or_device_identity() {
    let dir = TempDir::new("kiana-desktop-sync-status");
    let account_path = dir.0.join("account-settings.json");
    let device_path = dir.0.join("device-settings.json");
    let account = r#"{"revision":"9007199254740992","base_revision":0,"updated_at_ms":42,"origin_device_id":"private-device-id","payload":{"theme":"private-theme"}}"#;
    let device = r#"{"sharingScope":"account_sync","proxyPassword":"private-password","shellPath":"/private/work/bin"}"#;
    fs::write(&account_path, account).unwrap();
    fs::write(&device_path, device).unwrap();

    let result = sync_status_from_local_settings(Some(&dir.0), true);
    assert_eq!(result["health"], "offline");
    assert_eq!(
        result["local"]["configSync"],
        json!({
            "sharingScope": "account_sync",
            "offline": true,
            "canPullAccount": false,
            "canPublishAccount": false,
            "account": { "revision": "9007199254740992", "updatedAtMs": 42, "topLevelFields": 1 },
            "device": { "topLevelFields": 3 },
            "lastMerge": null,
        })
    );
    assert_eq!(result["local"]["pairingApproval"], "idle");
    assert_eq!(result["local"]["temporarySessions"], json!([]));
    assert_eq!(
        result["offlineQueue"],
        json!({"state":"unavailable","pending":null})
    );
    assert!(result["remote"].is_null());
    assert!(result["recentError"].is_null());
    let wire = stringify(&result);
    for private in [
        "private-",
        "/private/",
        "origin_device_id",
        "proxyPassword",
        "shellPath",
        "theme",
    ] {
        assert!(
            !wire.contains(private),
            "private data in renderer status: {private}"
        );
    }
    assert_eq!(fs::read_to_string(&account_path).unwrap(), account);
    assert_eq!(fs::read_to_string(&device_path).unwrap(), device);

    let online = sync_status_from_local_settings(Some(&dir.0), false);
    assert_eq!(online["health"], "local_only");
    assert_eq!(online["local"]["configSync"]["offline"], false);
    assert_eq!(online["local"]["configSync"]["canPublishAccount"], false);
}

#[test]
fn sync_status_reports_missing_sources_and_redacts_parse_failures() {
    let dir = TempDir::new("kiana-desktop-sync-errors");
    let absent = sync_status_from_local_settings(None, false);
    assert_eq!(absent["health"], "unavailable");
    assert_eq!(absent["recentError"], "local_settings_unavailable");
    assert!(absent["local"].is_null());

    fs::write(
        dir.0.join("account-settings.json"),
        r#""token=private-token""#,
    )
    .unwrap();
    let read_error = sync_status_from_local_settings(Some(&dir.0), false);
    assert_eq!(read_error["health"], "degraded");
    assert_eq!(read_error["recentError"], "invalid_account_settings");
    assert!(read_error["local"]["configSync"]["account"].is_null());
    assert!(!stringify(&read_error).contains("private-token"));

    fs::write(
        dir.0.join("device-settings.json"),
        r#"{"sharingScope":"/absolute-path/private-workspace"}"#,
    )
    .unwrap();
    let policy_error = sync_status_from_local_settings(Some(&dir.0), false);
    assert_eq!(policy_error["health"], "degraded");
    assert_eq!(policy_error["recentError"], "invalid_device_policy");
    assert!(policy_error["local"].is_null());
    assert!(!stringify(&policy_error).contains("private-workspace"));
}
