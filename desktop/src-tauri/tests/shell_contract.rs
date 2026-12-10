use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

use kiana_desktop_shell::{
    commands::CommandName,
    security::{CSP, TAURI_CONFIG, validate_csp, validate_window},
    smoke::{validate_capabilities, validate_operation_map},
};
use kiana_session_core::work_protocol::errors::ErrorCode;
use serde_json::{Value, json};

#[test]
fn config_matches_golden_and_grants_only_scoped_ipc() {
    validate_csp(TAURI_CONFIG).unwrap();
    let config: Value = serde_json::from_str(TAURI_CONFIG).unwrap();
    assert_eq!(config["app"]["security"]["capabilities"], json!(["main"]));
    assert_eq!(CSP.matches("'unsafe-inline'").count(), 1);
    assert!(CSP.contains("style-src 'self' 'unsafe-inline';"));
    assert!(CSP.contains("script-src 'self' 'wasm-unsafe-eval';"));
    assert!(CSP.contains("worker-src 'self' blob:;"));
    assert!(CSP.contains("http://127.0.0.1:* ws://127.0.0.1:* data:;"));
    assert!(!CSP.contains("'unsafe-eval'"));
    assert!(
        validate_csp(&TAURI_CONFIG.replace("http://ipc.localhost", "https://example.com")).is_err()
    );
    validate_capabilities().unwrap();
}

#[test]
fn native_ipc_is_limited_to_the_live_workbench() {
    assert_eq!(
        CommandName::ALL
            .iter()
            .map(|command| command.invoke())
            .collect::<Vec<_>>(),
        [
            "host_status",
            "host_restart",
            "logs_tail",
            "get_sync_status",
            "verify_update_package",
            "get_daemon_endpoint",
            "pick_folder",
            "save_diagnostics_bundle",
        ]
    );
    assert_eq!(validate_window("main"), Ok(()));
    for label in ["mini", "unknown"] {
        assert_eq!(validate_window(label), Err(ErrorCode::CapabilityDenied));
    }
    assert!(CommandName::HostStatus.decode(json!({})).is_ok());
    assert!(
        CommandName::HostStatus
            .decode(json!({"refresh": true}))
            .is_ok()
    );
    assert!(CommandName::LogsTail.decode(json!({"limit": 25})).is_ok());
    assert!(
        CommandName::SaveDiagnosticsBundle
            .decode(json!({"archive": [80, 75, 3, 4]}))
            .is_ok()
    );
    assert_eq!(
        CommandName::SaveDiagnosticsBundle
            .decode(json!({"archive": [80, 75, 3, 4], "path": "elsewhere.zip"}))
            .unwrap_err(),
        ErrorCode::InvalidParams
    );
    assert_eq!(
        CommandName::LogsTail
            .decode(json!({"limit": 25, "path": "foo"}))
            .unwrap_err(),
        ErrorCode::InvalidParams
    );
    assert_eq!(
        CommandName::GetDaemonEndpoint
            .decode(json!({"token": "override"}))
            .unwrap_err(),
        ErrorCode::InvalidParams
    );
    validate_operation_map().unwrap();
}

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "kiana-shell-contract-{}-{}",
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

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn smoke_binary_runs_headless_and_emits_deterministic_json() {
    let bin = env!("CARGO_BIN_EXE_kiana-desktop-shell");
    let output = Command::new(bin)
        .arg("--smoke")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert!(output.stderr.is_empty());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        report,
        json!({"ok": true, "schema_version": 3, "host_schema_checked": false})
    );

    let sandbox = Sandbox::new();
    let output = Command::new(bin)
        .args(["--smoke", "--host-bin"])
        .arg(sandbox.0.join("missing-host"))
        .output()
        .unwrap();
    assert!(!output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], false);
}

#[cfg(unix)]
#[test]
fn stages_the_binary_for_the_requested_target() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Sandbox::new();
    let scripts = dir.0.join("desktop/scripts");
    fs::create_dir_all(&scripts).unwrap();
    let script = scripts.join("stage-host-sidecar.sh");
    fs::write(&script, include_str!("../../scripts/stage-host-sidecar.sh")).unwrap();
    let cargo = dir.0.join("cargo");
    fs::write(
        &cargo,
        r#"#!/bin/sh
set -eu
case "$1" in
  build)
    test "$*" = "build --locked --target fixture-windows -p kiana-host --release"
    mkdir -p build/fixture-windows/release
    echo fixture > build/fixture-windows/release/kiana-host.exe
    ;;
  metadata) cat metadata.json ;;
  *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        dir.0.join("metadata.json"),
        kiana_json::js_object::stringify(&json!({"target_directory":dir.0.join("build")})),
    )
    .unwrap();
    let paths = std::iter::once(dir.0.clone())
        .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))
        .collect::<Vec<_>>();
    let result = Command::new("bash")
        .arg(script)
        .args(["release", "fixture-windows"])
        .env("PATH", std::env::join_paths(paths).unwrap())
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        fs::read(
            dir.0
                .join("desktop/src-tauri/binaries/kiana-host-fixture-windows.exe")
        )
        .unwrap(),
        b"fixture\n"
    );
}
