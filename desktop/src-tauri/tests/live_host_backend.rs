use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use kiana_desktop_core::SidecarConfig;
use kiana_desktop_shell::{
    commands::{Backend, CommandName},
    live_backend::{HostLaunchOptions, LiveHostBackend, resolve_host_binary},
    security::WindowRole,
};
use kiana_session_core::work_protocol::{SCHEMA_VERSION, errors::ErrorCode};
use serde_json::{Value, json};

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
            match fs::create_dir_all(&path) {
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
fn resolve_host_binary_rejects_missing_explicit_path() {
    let missing = Path::new("/nonexistent/kiana-host-does-not-exist");
    let err = resolve_host_binary(Some(missing)).unwrap_err();
    assert!(err.contains("host binary not found"));
}

#[test]
fn live_host_backend_runs_full_ipc_lifecycle_against_real_kiana_host() {
    let Some(host_bin) = locate_kiana_host() else {
        eprintln!(
            "skipping live_host_backend test: built kiana-host binary not found (set KIANA_HOST_BIN or build kiana-host first)"
        );
        return;
    };
    let dir = TempDir::new("kiana-desktop-live-host");
    let session = dir.0.join("session.jsonl");
    let workspace = dir.0.join("workspace");
    fs::create_dir_all(&workspace).unwrap();

    let mut config = SidecarConfig::new(&host_bin, &session);
    config.startup_timeout = Duration::from_secs(15);
    config.shutdown_grace = Duration::from_secs(3);

    let backend = LiveHostBackend::start_with_config(config, workspace.clone()).unwrap();
    let events: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_events = Arc::clone(&events);
    backend.set_event_sink(Arc::new(move |frame| {
        sink_events.lock().unwrap().push(frame);
    }));

    let status = backend.wait_until_ready(Duration::from_secs(15)).unwrap();
    assert_eq!(status.state, kiana_desktop_core::SidecarState::Ready);

    // Wait briefly for the initial foreground.snapshot event emitted over host://event.
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if events
            .lock()
            .unwrap()
            .iter()
            .any(|frame| frame["type"] == "foreground.snapshot")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    {
        let captured = events.lock().unwrap();
        let snap = captured
            .iter()
            .find(|frame| frame["type"] == "foreground.snapshot")
            .expect("expected initial foreground.snapshot event");
        assert_eq!(snap["kind"], "event");
        assert_eq!(snap["schema_version"], SCHEMA_VERSION);
        assert_eq!(snap["watermark"], snap["payload"]["watermark_seq"]);
    }

    // host_status reports live session metadata and schema version.
    let status_cmd = CommandName::HostStatus
        .decode(WindowRole::Main, json!({}))
        .unwrap();
    let status_json = status_cmd
        .dispatch(WindowRole::Main, "c-1", &backend)
        .unwrap();
    assert_eq!(status_json["state"], "ready");
    assert_eq!(status_json["schema_version"], SCHEMA_VERSION);
    assert!(status_json["session_id"].as_str().is_some());

    // settings_describe round-trips config.get through live kiana-host.
    let cfg_cmd = CommandName::SettingsDescribe
        .decode(WindowRole::Main, json!({}))
        .unwrap();
    let cfg_json = cfg_cmd.dispatch(WindowRole::Main, "c-2", &backend).unwrap();
    assert!(cfg_json.is_object(), "config.get returned {cfg_json}");

    // Unknown work focus.use preserves real ProtocolError from live kiana-host.
    let focus_cmd = CommandName::FocusUse
        .decode(
            WindowRole::Main,
            json!({"work_uid": "work-does-not-exist", "expected_focus_epoch": 0, "idempotency_key": "k-1"}),
        )
        .unwrap();
    let focus_err = focus_cmd
        .dispatch(WindowRole::Main, "c-3", &backend)
        .unwrap_err();
    assert!(
        matches!(
            focus_err.code,
            ErrorCode::NotFound | ErrorCode::Conflict | ErrorCode::InvalidParams
        ),
        "unexpected error code: {:?}",
        focus_err.code
    );

    // logs_tail returns structured line list.
    let logs_cmd = CommandName::LogsTail
        .decode(WindowRole::Main, json!({"limit": 20}))
        .unwrap();
    let logs_json = logs_cmd
        .dispatch(WindowRole::Main, "c-4", &backend)
        .unwrap();
    assert!(logs_json["lines"].is_array());

    // host_restart cleanly recycles the sidecar and returns ready status.
    let restart_cmd = CommandName::HostRestart
        .decode(WindowRole::Main, json!({}))
        .unwrap();
    let restart_json = restart_cmd
        .dispatch(WindowRole::Main, "c-5", &backend)
        .unwrap();
    assert_eq!(restart_json["state"], "ready");

    // HostLaunchOptions::start wires explicit paths end-to-end.
    backend.shutdown();
    let opts = HostLaunchOptions {
        host_bin: Some(host_bin),
        session: Some(dir.0.join("session-2.jsonl")),
        workspace: Some(workspace),
        locale: Some("en-US".into()),
    };
    let backend2 = LiveHostBackend::start(opts).unwrap();
    backend2.wait_until_ready(Duration::from_secs(15)).unwrap();
    backend2.shutdown();
}
