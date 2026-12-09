#![cfg(unix)]

use std::process::Command;

#[test]
fn http_and_websocket_share_the_session_language_server() {
    let output = Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/http_lsp.py"))
        .arg(env!("CARGO_BIN_EXE_kiana-host"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .expect("run LSP transport test");
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}
