#![cfg(unix)]

use crate::support;

use std::fs::{self, File};
use std::os::fd::AsFd;
use std::process::{self, Command};

use kiana_host::logging::Diagnostics;
use serde_json::{Value, json};
use support::{DEADLINE, Host, TOKEN, command, frames};

#[test]
fn host_stdout_only_protocol() {
    let workspace = tempfile::tempdir().unwrap();
    let session = workspace.path().join("stdout.jsonl");
    let mut host = Host::spawn(&mut command(&session));
    host.assert_stdout_quiet();
    host.hello();
    host.send(&json!({"type": "get_state", "id": "state"}));
    let state = host.response("state", DEADLINE);
    assert_eq!(state["success"], true, "{state}");
    host.shutdown();
    let (status, stdout, stderr) = host.finish(DEADLINE);
    assert!(status.success(), "{stderr}");
    let observed = frames(&stdout);
    assert!(observed.iter().any(|frame| frame["id"] == "hello"));
    assert!(
        observed
            .iter()
            .any(|frame| frame == &json!({"v": 1, "id": "stop", "result": {"accepted": true}}))
    );
}

#[test]
fn rejects_listener_and_unknown_flags_without_stdout() {
    for args in [&["--listen", "0.0.0.0"][..], &["--mystery"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_kiana-host"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
}

#[test]
fn host_stderr_redacted_and_log_rotated() {
    let workspace = tempfile::tempdir().unwrap();
    let home = workspace.path();
    let session = home.join(format!(
        "{TOKEN} sk-small ghp_test Bearer bearer-secret ksh:test [31mproperty.jsonl"
    ));
    fs::write(&session, b"invalid session").unwrap();
    let log = home.join("host.log");
    File::create(&log)
        .unwrap()
        .set_len(8 * 1024 * 1024)
        .unwrap();
    fs::write(home.join("host.log.1"), "previous").unwrap();
    fs::write(home.join("host.log.2"), "oldest").unwrap();
    let custom_token = "custom-nonpattern-host-token";
    let session_with_custom_token = home.join(format!(
        "{} {custom_token}",
        session.file_name().unwrap().to_string_lossy()
    ));
    fs::rename(&session, &session_with_custom_token).unwrap();
    let host = Host::spawn(
        command(&session_with_custom_token)
            .args(["--token-env", "TEST_HOST_TOKEN"])
            .env("TEST_HOST_TOKEN", custom_token)
            .arg("--log")
            .arg(&log),
    );
    let (status, stdout, stderr) = host.finish(DEADLINE);
    assert_eq!(status.code(), Some(1), "{stderr}");
    assert!(stdout.is_empty());
    let saved = fs::read_to_string(&log).unwrap();
    for message in [stderr.as_str(), saved.as_str()] {
        assert!(message.contains("[redacted]"), "{message}");
        for secret in [
            home.to_str().unwrap(),
            TOKEN,
            custom_token,
            "sk-small",
            "ghp_test",
            "bearer-secret",
            "ksh:test",
            "\x1b",
        ] {
            assert!(!message.contains(secret), "leaked {secret}");
        }
        assert!(
            message
                .lines()
                .all(|line| !line.chars().any(char::is_control))
        );
    }
    assert_eq!(
        fs::metadata(home.join("host.log.1")).unwrap().len(),
        8 * 1024 * 1024
    );
    assert_eq!(
        fs::read_to_string(home.join("host.log.2")).unwrap(),
        "previous"
    );
    assert!(!home.join("host.log.3").exists());
}

#[test]
fn panic_hook_writes_redacted_stderr() {
    const CHILD: &str = "KIANA_HOST_PANIC_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let stderr: File = std::io::stderr()
            .as_fd()
            .try_clone_to_owned()
            .unwrap()
            .into();
        let diagnostics = Diagnostics::new(stderr, Some(TOKEN));
        diagnostics.install_panic_hook();
        let _ = std::panic::catch_unwind(|| {
            let home = std::env::var("HOME").unwrap();
            diagnostics.write(&format!("test diagnostic {home} {TOKEN}"));
            panic!(
                "injected panic {home} {TOKEN} sk-tiny ghp_hidden Bearer hidden ksh:hidden \x1b[31m\n"
            );
        });
        process::exit(101);
    }
    let home = tempfile::tempdir().unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            test_name!("panic_hook_writes_redacted_stderr"),
            "--quiet",
        ])
        .env(CHILD, "1")
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(101));
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .all(|line| line.is_empty() || line == "running 1 test")
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("injected panic [redacted]"), "{stderr}");
    assert!(stderr.contains("test diagnostic [redacted]"), "{stderr}");
    for secret in [
        home.path().to_str().unwrap(),
        TOKEN,
        "hidden",
        "sk-tiny",
        "\x1b",
    ] {
        assert!(!stderr.contains(secret), "leaked {secret}");
    }
}

#[test]
fn root_workspace_has_no_tauri() {
    let rustc = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .arg("-vV")
        .output()
        .unwrap();
    assert!(rustc.status.success());
    let rustc_version = String::from_utf8(rustc.stdout).unwrap();
    let host = rustc_version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .unwrap();
    let output = Command::new(env!("CARGO"))
        .current_dir("../..")
        .args([
            "metadata",
            "--offline",
            "--locked",
            "--format-version",
            "1",
            "--filter-platform",
            host,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let metadata: Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut members = metadata["workspace_members"].as_array().unwrap().iter();
    assert!(members.any(|id| id.as_str().is_some_and(|id| id.contains("/kiana-host#"))));
    for package in metadata["packages"].as_array().unwrap() {
        let name = package["name"].as_str().unwrap();
        assert!(name != "tauri" && !name.starts_with("tauri-"), "{name}");
        if package["source"].is_null() {
            for dependency in package["dependencies"].as_array().unwrap() {
                let name = dependency["name"].as_str().unwrap();
                assert!(name != "tauri" && !name.starts_with("tauri-"), "{name}");
            }
        }
    }
}
