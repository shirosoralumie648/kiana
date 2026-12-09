#![cfg(unix)]

use std::process::Command;

#[test]
fn maw_02_loopback_discovery_crud_preflight_and_effort_event() {
    let output = Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/http_models.py"))
        .arg(env!("CARGO_BIN_EXE_kiana-host"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .expect("run the loopback catalog and preflight test");
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}
