//! W3C `TRACEPARENT` / `TRACESTATE` 传入子进程的测试。
//!
//! 使用 `SandboxPolicy::danger_full_access()`（不需要 bwrap/Landlock 后端）执行一个真实
//! shell，断言环境变量在 `SpawnOptions::env` 的 `env_clear` 之后仍然存在。

use std::ffi::OsString;
use std::path::PathBuf;

use kiana_sandbox::{SandboxManager, SandboxPolicy, SpawnOptions, StdioMode};

fn manager() -> SandboxManager {
    let cwd = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&cwd).expect("create target tmp");
    SandboxManager::new(SandboxPolicy::danger_full_access(), cwd)
}

fn options() -> SpawnOptions {
    let env = ["PATH", "SystemRoot"]
        .into_iter()
        .filter_map(|key| std::env::var_os(key).map(|value| (OsString::from(key), value)))
        .collect();
    SpawnOptions {
        stdin: StdioMode::Ignore,
        stdout: StdioMode::Pipe,
        stderr: StdioMode::Pipe,
        env: Some(env),
        ..SpawnOptions::default()
    }
}

fn shell(unix: &str, windows: &str) -> (&'static str, Vec<String>) {
    if cfg!(windows) {
        ("cmd.exe", ["/D", "/C", windows].map(str::to_owned).to_vec())
    } else {
        ("/bin/sh", ["-c", unix].map(str::to_owned).to_vec())
    }
}

#[tokio::test]
async fn traceparent_is_injected_after_env_clear() {
    let (program, args) = shell(
        r#"printf %s "$TRACEPARENT|$TRACESTATE""#,
        "echo %TRACEPARENT%^|%TRACESTATE%",
    );
    let child = manager()
        .spawn(
            program,
            &args,
            &options()
                .with_traceparent("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")
                .with_tracestate("vendor=value"),
        )
        .expect("spawn");
    let output = child.wait_with_output().await.expect("wait");
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim_end_matches(['\r', '\n']),
        "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01|vendor=value"
    );
}

#[tokio::test]
async fn no_trace_variables_when_not_requested() {
    let (program, args) = shell(
        r#"printf %s "${TRACEPARENT-unset}""#,
        "if defined TRACEPARENT (echo unexpected) else (echo unset)",
    );
    let child = manager().spawn(program, &args, &options()).expect("spawn");
    let output = child.wait_with_output().await.expect("wait");
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim_end_matches(['\r', '\n']),
        "unset"
    );
}

#[tokio::test]
async fn relayed_spawn_also_receives_traceparent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("trace.txt");
    let (program, args) = shell(
        r#"printf %s "$TRACEPARENT" > trace.txt"#,
        "echo %TRACEPARENT%>trace.txt",
    );
    let options = SpawnOptions {
        cwd: Some(dir.path().to_path_buf()),
        ..options()
    };
    let mut relayed = manager()
        .spawn_relayed(
            program,
            &args,
            &options.with_traceparent("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"),
        )
        .expect("spawn relayed");
    let _status = relayed.child_mut().wait().await.expect("wait relay");
    let written = std::fs::read_to_string(&path).expect("trace file");
    assert_eq!(
        written.trim_end_matches(['\r', '\n']),
        "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"
    );
}
