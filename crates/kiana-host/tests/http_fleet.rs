#![cfg(unix)]

use std::process::Command;

#[test]
fn maw_09_maw_12_fleet_charter_and_live_workflow_over_loopback() {
    let output = Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/http_fleet.py"))
        .arg(env!("CARGO_BIN_EXE_kiana-host"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .expect("run the loopback fleet and workflow test");
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}
