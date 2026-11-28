#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use kiana_sandbox::seatbelt::{
    SEATBELT_EXECUTABLE, SeatbeltProfileOptions, build_command, build_profile, probe_seatbelt,
    probe_seatbelt_at,
};
use kiana_sandbox::{
    ExecutionStatus, SandboxBackend, SandboxError, SandboxLaunchConfig, SandboxManager,
    SandboxPlatform, SandboxPolicy, SandboxProbe, SpawnOptions,
};
use tempfile::{TempDir, tempdir};
use tokio::io::AsyncReadExt;

fn policy() -> SandboxPolicy {
    SandboxPolicy::workspace_write("/workspace")
        .with_read_only_subpaths(vec![PathBuf::from("/workspace/private/cache")])
}

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn manager(executable: PathBuf) -> SandboxManager {
    SandboxManager::from_config(
        policy(),
        "/workspace".into(),
        SandboxLaunchConfig {
            requested_backend: SandboxBackend::Seatbelt,
            probe: Some(SandboxProbe {
                platform: SandboxPlatform::Macos,
                seatbelt: Some(executable),
                ..Default::default()
            }),
            ..Default::default()
        },
    )
}

#[test]
fn probe_executable_bits() {
    assert_eq!(SEATBELT_EXECUTABLE, "/usr/bin/sandbox-exec");
    let directory = tempdir().unwrap();
    let executable = directory.path().join("sandbox-exec");
    assert_eq!(probe_seatbelt_at(&executable), None);
    assert_eq!(probe_seatbelt_at(directory.path()), None);

    fs::write(&executable, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(probe_seatbelt_at(&executable), None);
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(probe_seatbelt_at(&executable), Some(executable));
}

#[test]
fn argv_shape_is_exact() {
    let options = SeatbeltProfileOptions::default();
    let profile = build_profile(&policy(), &options).unwrap();
    let (program, argv) =
        build_command(&policy(), &options, "bash", &args(&["-lc", "echo hi"])).unwrap();
    assert_eq!(program, "/usr/bin/sandbox-exec");
    assert!(profile.text.contains('\n'));
    assert_eq!(
        argv,
        vec![
            "-p",
            &profile.text,
            "-DWRITABLE_ROOT_0=/private/tmp",
            "-DWRITABLE_ROOT_1=/private/var/tmp",
            "-DWRITABLE_ROOT_2=/workspace",
            "-DPROTECTED_ANCESTOR_0=/workspace/private",
            "--",
            "bash",
            "-lc",
            "echo hi",
        ]
    );
    assert!(matches!(
        build_command(&policy(), &options, "", &[]),
        Err(SandboxError::EmptyCommand)
    ));
}

#[test]
fn definition_args_are_single_tokens() {
    let (_, argv) = build_command(
        &policy(),
        &SeatbeltProfileOptions::default(),
        "echo",
        &args(&["hi"]),
    )
    .unwrap();
    let separator = argv.iter().position(|arg| arg == "--").unwrap();
    let definitions = &argv[2..separator];
    assert_eq!(definitions.len(), 4);
    for definition in definitions {
        let (key, value) = definition
            .strip_prefix("-D")
            .unwrap()
            .split_once('=')
            .unwrap();
        assert!(
            !key.is_empty()
                && key.bytes().all(|byte| {
                    byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_'
                })
        );
        assert!(!value.is_empty() && !value.contains('=') && !value.contains(char::is_whitespace));
    }
}

#[test]
fn profile_is_not_written_to_disk() {
    // Each subprocess gets a private temp directory and a controlled PATH.
    const WORKER_TEMP: &str = "KIANA_SEATBELT_PROFILE_TEST_TMPDIR";
    if let Some(expected_temp) = std::env::var_os(WORKER_TEMP) {
        let scratch = std::env::temp_dir();
        assert_eq!(scratch, PathBuf::from(expected_temp));
        assert_eq!(std::env::var_os("PATH").unwrap(), "/nonexistent");
        assert_eq!(
            probe_seatbelt(),
            probe_seatbelt_at(Path::new(SEATBELT_EXECUTABLE))
        );
        let before = fs::read_dir(&scratch).unwrap().count();
        let (_, argv) = build_command(
            &policy(),
            &SeatbeltProfileOptions::default(),
            "echo",
            &args(&["hi"]),
        )
        .unwrap();
        assert!(argv[1].contains('\n'));
        assert_eq!(fs::read_dir(&scratch).unwrap().count(), before);
        return;
    }

    let scratch = tempdir().unwrap();
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "profile_is_not_written_to_disk"])
        .env(WORKER_TEMP, scratch.path())
        .env("TMPDIR", scratch.path())
        .env("PATH", "/nonexistent")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr),
    );
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 0);
}

#[test]
fn args_are_not_shell_joined() {
    let manager = manager(SEATBELT_EXECUTABLE.into());
    let raw_args = args(&["-lc", "echo \"a b\"", "", "literal\nnewline", "$HOME"]);
    let wrapped = manager.wrap_command("bash", &raw_args).unwrap();
    let separator = wrapped.args.iter().position(|arg| arg == "--").unwrap();
    assert_eq!(wrapped.args[separator + 1], "bash");
    assert_eq!(wrapped.args[separator + 2..], raw_args);
}

fn fixture() -> (TempDir, SandboxManager) {
    let scratch = tempdir().unwrap();
    let executable = scratch.path().join("sandbox-exec");
    fs::write(
        &executable,
        r#"#!/bin/sh
set -eu
printf '%s\0' "$@" > argv.bin
while [ "$1" != "--" ]; do shift; done
shift
exec "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    (scratch, manager(executable))
}

fn options(scratch: &TempDir) -> SpawnOptions {
    SpawnOptions {
        cwd: Some(scratch.path().into()),
        detached: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn fake_seatbelt_receives_wrapped_argv_on_linux() {
    let (scratch, manager) = fixture();
    let mut child = manager
        .spawn_relayed("echo", &args(&["hi"]), &options(&scratch))
        .unwrap();
    let mut stdout = String::new();
    child
        .child_mut()
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut stdout)
        .await
        .unwrap();
    assert!(child.child_mut().wait().await.unwrap().success());
    assert_eq!(stdout, "hi\n");
    assert_eq!(
        child.outcome(),
        ExecutionStatus::ConfirmedExit {
            code: 0,
            signal: None
        }
    );

    // NUL delimiters let the assertion distinguish a multi-line argument from
    // several arguments and preserve the exact profile passed to the executable.
    let recorded = fs::read(scratch.path().join("argv.bin")).unwrap();
    let recorded = recorded.strip_suffix(b"\0").unwrap();
    let recorded: Vec<&str> = std::str::from_utf8(recorded).unwrap().split('\0').collect();
    let profile = build_profile(&policy(), &SeatbeltProfileOptions::default()).unwrap();
    assert_eq!(
        recorded,
        [
            "-p",
            &profile.text,
            "-DWRITABLE_ROOT_0=/private/tmp",
            "-DWRITABLE_ROOT_1=/private/var/tmp",
            "-DWRITABLE_ROOT_2=/workspace",
            "-DPROTECTED_ANCESTOR_0=/workspace/private",
            "--",
            "echo",
            "hi",
        ],
    );
}

#[tokio::test]
async fn exit_code_is_confirmed() {
    let (scratch, manager) = fixture();
    let command = args(&["-c", "exit 7"]);
    let mut relayed = manager
        .spawn_relayed("/bin/sh", &command, &options(&scratch))
        .unwrap();
    assert_eq!(relayed.child_mut().wait().await.unwrap().code(), Some(7));
    assert_eq!(
        relayed.outcome(),
        ExecutionStatus::ConfirmedExit {
            code: 7,
            signal: None
        }
    );

    let argv_log = scratch.path().join("argv.bin");
    fs::remove_file(&argv_log).unwrap();
    let mut direct = manager
        .spawn("/bin/sh", &command, &options(&scratch))
        .unwrap();
    assert_eq!(direct.wait().await.unwrap().code(), Some(7));
    assert!(argv_log.exists());
}

#[tokio::test]
async fn missing_executable_is_unavailable() {
    let (scratch, manager) = fixture();
    fs::remove_file(scratch.path().join("sandbox-exec")).unwrap();
    let command = args(&["-c", "touch ran"]);
    assert!(matches!(
        manager.spawn_relayed("/bin/sh", &command, &options(&scratch)),
        Err(SandboxError::Unavailable { reason, .. }) if reason.contains("sandbox-exec")
    ));
    assert!(matches!(
        manager.spawn("/bin/sh", &command, &options(&scratch)),
        Err(SandboxError::Unavailable { .. })
    ));
    assert!(!scratch.path().join("ran").exists());
}

#[tokio::test]
async fn killed_relay_is_unconfirmed() {
    assert_killed_relay_is_unconfirmed("5", false).await;
}

#[tokio::test]
async fn sigkilled_relay_is_unconfirmed() {
    assert_killed_relay_is_unconfirmed("30", true).await;
}

async fn assert_killed_relay_is_unconfirmed(sleep_seconds: &str, explicit_signal: bool) {
    let (scratch, manager) = fixture();
    let mut relay = manager
        .spawn_relayed(
            "/bin/sh",
            &args(&[
                "-c",
                "printf ready > ran; exec sleep \"$1\"",
                "sleep",
                sleep_seconds,
            ]),
            &options(&scratch),
        )
        .unwrap();
    let pid = relay.pid().unwrap().to_string();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let ready = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            if fs::read_to_string(relay.status_path())
                .is_ok_and(|status| status.starts_with("started "))
                && scratch.path().join("ran").is_file()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;

    let sent = if explicit_signal {
        Command::new("/bin/sh")
            .args(["-c", "kill -s KILL \"$1\"", "kill", &pid])
            .status()
            .is_ok_and(|status| status.success())
    } else {
        relay.child_mut().start_kill().is_ok()
    };
    // After targeting the relay, also clear its detached process group so the
    // sleeping command does not survive the test.
    let _ = Command::new("/bin/sh")
        .args(["-c", "kill -s KILL -\"$1\" 2>/dev/null", "kill", &pid])
        .status();
    let status = tokio::time::timeout_at(deadline, relay.child_mut().wait())
        .await
        .expect("relay must be reaped within 10 seconds")
        .expect("wait for killed relay");
    assert!(
        ready.is_ok(),
        "relay and its command must start before the kill"
    );
    assert!(sent, "failed to signal the relay");
    assert_eq!(status.signal(), Some(libc::SIGKILL));
    assert!(
        !Command::new("/bin/sh")
            .args(["-c", "kill -0 \"$1\" 2>/dev/null", "kill", &pid])
            .status()
            .unwrap()
            .success(),
        "the relay PID is still present",
    );
    assert!(matches!(
        relay.outcome(),
        ExecutionStatus::Unconfirmed { .. }
    ));
}
