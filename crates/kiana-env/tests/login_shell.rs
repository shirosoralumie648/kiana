#![cfg(unix)]

use crate::common;

use common::{Daemon, RESULT, TempDir};
use serde_json::json;
use std::path::Path;

#[test]
fn hello_reports_the_detected_execution_shell() {
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();
    let hello = daemon.call(1, "hello", json!({}));

    let reported = hello["shell"]["path"]
        .as_str()
        .expect("detected shell path");
    assert!(Path::new(reported).is_file());
    assert_eq!(
        hello["shell"]["name"].as_str(),
        Path::new(reported).file_name().unwrap().to_str()
    );
    assert!(hello.get("loginShell").is_some());
}

#[test]
fn exec_can_load_login_startup_without_reinterpreting_an_argv() {
    let shell = "/bin/bash";
    if !Path::new(shell).is_file() {
        return;
    }
    let dir = TempDir::with_prefix("kiana-env-rs-login-shell-");
    let mut daemon = Daemon::start(&[]);
    daemon.handshake();

    daemon.request(
        1,
        "exec",
        json!({
            "command": "shopt -q login_shell", "cwd": dir.path_str(),
            "shellPath": shell, "loginShell": true,
        }),
    );
    assert_eq!(daemon.reply(1).json["exitCode"], 0);

    let argument = "space $HOME 'quote' $(printf expanded)";
    daemon.request(
        2,
        "exec",
        json!({
            "argv": ["/bin/sh", "-c", "printf '%s' \"$1\"", "sh", argument],
            "cwd": dir.path_str(), "shellPath": shell, "loginShell": true,
        }),
    );
    let (events, result) = daemon.reply_with_events(2);
    assert_eq!(result.kind, RESULT, "{:?}", result.json);
    assert_eq!(result.json["exitCode"], 0);
    let stdout: Vec<u8> = events
        .into_iter()
        .filter(|event| event.json["stream"] == "stdout")
        .flat_map(|event| event.payload)
        .collect();
    assert_eq!(stdout, argument.as_bytes());
}
