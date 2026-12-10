#[cfg(unix)]
use std::time::Duration;

use super::arguments::check_field;
use super::connection::launch_command;
use super::daemon::{daemon_path, node_arch_name, node_platform_name};
#[cfg(unix)]
use super::error::{node_fs_error, node_fs_error_pair};
use super::host_key::{change_known_hosts, host_key_scan_arguments, parse_host_key_line};
#[cfg(unix)]
use super::host_key::{make_directory, mkdtemp_in};
use super::platform::{Probe, normalize_arch, parse_probe, termux_warnings};
use super::process::{RunSshOptions, run_ssh};
use super::shell::powershell;
use super::{
    RemoteArch, RemotePlatform, RemotePlatformName, RemoteShell, SshConnectOptions, SshFailure,
    SshTarget, accept_host_key, forget_host_key, ssh_arguments, ssh_arguments_with, ssh_connection,
};
#[cfg(unix)]
use super::{deploy_daemon, detect_platform};
use crate::remote::ssh_diagnostics::stderr_means_unknown_host_key;

fn target() -> SshTarget {
    SshTarget {
        host: "gpu-box".to_owned(),
        user: Some("me".to_owned()),
        port: Some(2222),
        identity_file: Some("/keys/id".to_owned()),
        known_hosts_file: "/home/me/.kiana/known_hosts".to_owned(),
        host_key_alias: "kiana-env-gpu".to_owned(),
        ssh: None,
        config_file: Some("/home/me/.ssh/config".to_owned()),
    }
}

/// 测试脚本刚写完时，并发测试 fork 出的子进程可能短暂继承写 fd，`exec` 报 ETXTBSY
/// （Node 与 Rust 都把它当同步 spawn 失败）。这与被测行为无关，测试里重试。
#[cfg(unix)]
fn is_text_file_busy(error: &SshFailure) -> bool {
    error.message().contains("temporarily busy")
}

#[tokio::test]
async fn a_missing_ssh_reports_a_redacted_diagnostic() {
    let mut target = target();
    target.ssh = Some("/definitely-not-a-real-ssh-command".to_owned());
    match run_ssh(&target, "exit 0", RunSshOptions::default()).await {
        Err(SshFailure::Ssh(error)) => {
            assert!(
                error
                    .message
                    .starts_with("The SSH client could not be found.")
            );
            assert!(error.message.contains("SSH target gpu-box"));
            assert!(error.message.contains("ssh -V"));
            assert!(!error.message.contains("definitely-not-a-real-ssh-command"));
            assert_eq!(error.exit_code, None);
            assert_eq!(error.stderr, "");
        }
        other => panic!("expected SshError, got {other:?}"),
    }
}

#[tokio::test]
async fn a_missing_ssh_program_fails_the_connection_with_a_diagnostic() {
    let mut target = target();
    target.ssh = Some("/definitely-not-a-real-ssh-command".to_owned());
    let connection = ssh_connection(SshConnectOptions::new(target));
    let error = connection
        .connection
        .info()
        .await
        .expect_err("ssh is missing");
    assert_eq!(error.code, "spawn_error");
    assert!(
        error
            .message()
            .starts_with("The SSH client could not be found.")
    );
    assert!(error.message().contains("probing the remote platform"));
    assert!(error.message().contains("ssh -V"));
    assert!(crate::remote::connection::is_connection_lost(&error));
}

/// 超时先发 SIGTERM，让 ssh 有机会清理；超时消息保持稳定。
#[cfg(unix)]
#[tokio::test]
async fn a_timed_out_ssh_is_terminated_with_sigterm() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("temporary directory");
    let marker = directory.path().join("signal");
    let program = directory.path().join("ssh");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\ntrap 'echo TERM > {}; exit 1' TERM\nwhile :; do sleep 0.02; done\n",
            marker.display()
        ),
    )
    .expect("write the fake ssh");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
        .expect("make the fake ssh executable");
    let mut target = target();
    target.ssh = Some(program.to_string_lossy().into_owned());
    // 刚写好的脚本可能被并发测试的 fork 短暂继承了写 fd（exec 报 ETXTBSY）；与本用例要测的
    // 超时/信号行为无关，重试即可。
    let mut tries = 0;
    let error = loop {
        let result = run_ssh(
            &target,
            "exit 0",
            RunSshOptions {
                timeout_ms: Some(200),
                ..RunSshOptions::default()
            },
        )
        .await;
        match result {
            Err(error) if is_text_file_busy(&error) && tries < 20 => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            other => break other.expect_err("the fake ssh never exits"),
        }
    };
    match error {
        SshFailure::Ssh(error) => {
            assert_eq!(error.exit_code, None);
            assert_eq!(error.stderr, "");
            assert!(
                error
                    .message
                    .starts_with("SSH did not finish within 0.2 s."),
                "unexpected message: {}",
                error.message
            );
        }
        other => panic!("expected SshError, got {other:?}"),
    }
    for _ in 0..100 {
        if marker.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        marker.exists(),
        "the child must be allowed to handle SIGTERM and exit"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_timed_out_ssh_that_stays_alive_after_sigterm_is_killed_and_reaped() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let signal_log = directory.path().join("ssh.term");
    let ssh = fake_ssh(
        directory.path(),
        r#"trap 'printf "%s\n" "$$" > "$0.term"' TERM
while :; do sleep 0.02; done"#,
        &directory.path().join("ssh.log"),
    );
    let target = fake_target(directory.path(), ssh);
    let error = run_ssh(
        &target,
        "never exits",
        RunSshOptions {
            timeout_ms: Some(500),
            ..RunSshOptions::default()
        },
    )
    .await
    .expect_err("the SSH probe should time out");
    assert!(error.message().contains("did not finish within 0.5 s"));

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(log) = std::fs::read_to_string(&signal_log)
                && let Ok(pid) = log.trim().parse::<i32>()
                && pid > 0
            {
                // SAFETY: Signal 0 checks for this PID without delivering a signal.
                if unsafe { libc::kill(pid, 0) } == -1 {
                    assert_eq!(
                        std::io::Error::last_os_error().raw_os_error(),
                        Some(libc::ESRCH)
                    );
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the SSH probe handled TERM and was later reaped");
}

#[test]
fn ssh_arguments_have_the_documented_order() {
    let arguments = ssh_arguments(&target()).expect("arguments");
    let expected: Vec<String> = [
        "-F",
        "/home/me/.ssh/config",
        "-T",
        "-a",
        "-x",
        "-o",
        "BatchMode=yes",
        "-o",
        "ClearAllForwardings=yes",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ForwardX11=no",
        "-o",
        "ControlMaster=no",
        "-o",
        "ControlPath=none",
        "-o",
        "RemoteCommand=none",
        "-o",
        "PermitLocalCommand=no",
        "-o",
        "SendEnv=-*",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "UserKnownHostsFile=\"/home/me/.kiana/known_hosts\"",
        "-o",
        "GlobalKnownHostsFile=none",
        "-o",
        "HashKnownHosts=no",
        "-o",
        "HostKeyAlias=kiana-env-gpu",
        "-l",
        "me",
        "-p",
        "2222",
        "-o",
        "IdentityFile=\"/keys/id\"",
        "-o",
        "IdentitiesOnly=yes",
        "--",
        "gpu-box",
    ]
    .iter()
    .map(|argument| (*argument).to_owned())
    .collect();
    assert_eq!(arguments, expected);
}

#[test]
fn ssh_arguments_default_to_accept_new_and_double_percent() {
    let mut target = target();
    target.user = None;
    target.port = None;
    target.identity_file = None;
    target.config_file = None;
    target.known_hosts_file = "/tmp/known%hosts".to_owned();
    let arguments = ssh_arguments_with(&target, false, &target.known_hosts_file).expect("args");
    assert!(arguments.contains(&"StrictHostKeyChecking=accept-new".to_owned()));
    assert!(arguments.contains(&"UserKnownHostsFile=\"/tmp/known%%hosts\"".to_owned()));
    assert!(!arguments.contains(&"-l".to_owned()));
    assert_eq!(arguments.last().map(String::as_str), Some("gpu-box"));
}

#[test]
fn invalid_fields_are_reported_without_echoing_the_values() {
    let mut invalid = target();
    invalid.host = "-oProxyCommand=secret-token".to_owned();
    let error = ssh_arguments(&invalid).unwrap_err();
    assert!(error.message().starts_with("Invalid SSH host."));
    assert!(!error.message().contains("secret-token"));
    let mut invalid = target();
    for pattern in ["*", "local?", "host,other", "!excluded"] {
        assert!(check_field("host key alias", pattern).is_err());
    }
    invalid.host_key_alias = "a b".to_owned();
    assert!(
        ssh_arguments(&invalid)
            .unwrap_err()
            .message()
            .starts_with("Invalid SSH host key alias.")
    );
    let mut invalid = target();
    invalid.user = Some(String::new());
    assert!(
        ssh_arguments(&invalid)
            .unwrap_err()
            .message()
            .starts_with("Invalid SSH user.")
    );
    let mut invalid = target();
    invalid.port = Some(0);
    assert_eq!(
        ssh_arguments(&invalid).unwrap_err().to_string(),
        "Invalid SSH port 0. Use a port from 1 to 65535."
    );
    let mut invalid = target();
    invalid.port = Some(65536);
    assert_eq!(
        ssh_arguments(&invalid).unwrap_err().to_string(),
        "Invalid SSH port 65536. Use a port from 1 to 65535."
    );
    let mut invalid = target();
    invalid.known_hosts_file = "/tmp/a\"b".to_owned();
    assert!(
        ssh_arguments(&invalid)
            .unwrap_err()
            .message()
            .starts_with("Invalid SSH known hosts file path.")
    );
    let mut invalid = target();
    invalid.identity_file = Some("/tmp/a\u{0007}".to_owned());
    assert!(
        ssh_arguments(&invalid)
            .unwrap_err()
            .message()
            .starts_with("Invalid SSH identity file path.")
    );
}

#[test]
fn host_key_scan_disables_sessions_and_authentication() {
    let target = target();
    let args = host_key_scan_arguments(&target, "known_hosts").unwrap();
    assert!(args.contains(&"-N".to_owned()));
    assert!(args.contains(&"PreferredAuthentications=none".to_owned()));
    assert!(args.contains(&"BatchMode=yes".to_owned()));
    assert_eq!(args.last(), Some(&target.host));
}

#[test]
fn host_key_lines_are_validated() {
    let key = "AAAAC3NzaC1lZDI1NTE5AAAAIExample+Key/WithChars=";
    let (key_type, parsed) = parse_host_key_line(
        "kiana-env-test",
        &format!("kiana-env-test ssh-ed25519 {key}"),
    )
    .expect("line");
    assert_eq!(key_type, "ssh-ed25519");
    assert_eq!(parsed, key);
    assert!(parse_host_key_line("other", &format!("kiana-env-test ssh-ed25519 {key}")).is_err());
    assert!(
        parse_host_key_line(
            "kiana-env-test",
            "@cert-authority kiana-env-test ssh-ed25519 AAAA"
        )
        .is_err()
    );
    assert!(parse_host_key_line("kiana-env-test", "kiana-env-test ssh-ed25519 <bad>").is_err());
    assert_eq!(
        parse_host_key_line("kiana-env-test", "nope")
            .unwrap_err()
            .to_string(),
        "The host key entry is invalid for the configured alias.\nWhile checking a known-hosts entry.\nCheck the entry's fingerprint with `ssh-keygen -lf` and the path to the known-hosts file."
    );
    assert!(
        parse_host_key_line(
            "kiana-env-test",
            "kiana-env-test sk-ssh-ed25519@openssh.com AAAA"
        )
        .is_ok()
    );
    assert!(
        parse_host_key_line("kiana-env-test", "kiana-env-test ecdsa-sha2-nistp256 AAAA").is_ok()
    );
    assert!(parse_host_key_line("kiana-env-test", "kiana-env-test ssh-ed25519 A===").is_err());
}

/// 回归（review finding）：known-hosts 的切分用 JS 的 `String.trim()`/`split(/\s+/)`
/// （ssh.ts:210-221,258-286），不是 Rust 的 `char::is_whitespace`：U+FEFF 在 JS 里是空白，
/// U+0085 不是。
#[test]
fn known_hosts_whitespace_follows_javascript() {
    let key = "AAAAC3NzaC1lZDI1NTE5AAAAIExample+Key/WithChars=";
    // U+FEFF 是 JS 的 `\s`（Rust 的 `char::is_whitespace` 不含它），所以它会分开别名与类型。
    let (key_type, parsed) = parse_host_key_line(
        "kiana-env-test",
        &format!("kiana-env-test\u{feff}ssh-ed25519 {key}"),
    )
    .expect("U+FEFF splits like JavaScript whitespace");
    assert_eq!(key_type, "ssh-ed25519");
    assert_eq!(parsed, key);
    // U+0085 是 Rust 的空白但不是 JS 的 `\s`：它留在第一个字段里，这一行不是别名下的 key。
    assert!(
        parse_host_key_line(
            "kiana-env-test",
            &format!("kiana-env-test\u{0085}ssh-ed25519 {key}")
        )
        .is_err()
    );
}

#[tokio::test]
async fn forget_host_key_uses_javascript_whitespace() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let file = directory.path().join("known_hosts");
    std::fs::write(
        &file,
        "kiana-env-gpu\u{feff}ssh-ed25519 AAAA\n\
         kiana-env-gpu\u{0085}ssh-ed25519 BBBB\n\
         other ssh-ed25519 CCCC\n",
    )
    .expect("write known_hosts");
    let mut target = target();
    target.known_hosts_file = file.to_string_lossy().into_owned();
    forget_host_key(&target).await.expect("forgetHostKey");
    let remaining = std::fs::read_to_string(&file).expect("known_hosts");
    assert!(
        !remaining.contains("AAAA"),
        "the U+FEFF line belongs to the alias and is removed"
    );
    assert!(
        remaining.contains("BBBB"),
        "U+0085 is not JavaScript whitespace, so the line stays"
    );
    assert!(remaining.contains("CCCC"), "other aliases stay");
}

#[tokio::test]
async fn accept_host_key_rejects_multiline_entries_and_writes_canonical_fields() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("known_hosts");
    let mut target = target();
    target.known_hosts_file = file.to_string_lossy().into_owned();
    let entry = "kiana-env-gpu ssh-ed25519 AAAA";
    for separator in ['\n', '\r', '\u{2028}', '\u{2029}', '\0', '\u{7f}'] {
        assert!(
            accept_host_key(&target, &[format!("{entry}{separator}@cert-authority *")])
                .await
                .is_err()
        );
        assert!(!file.exists());
    }
    accept_host_key(
        &target,
        &[" \u{feff}kiana-env-gpu\tssh-ed25519   AAAA comment \t".to_owned()],
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), format!("{entry}\n"));
}

#[tokio::test]
async fn accept_host_key_finds_a_changed_key_behind_a_javascript_space() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let file = directory.path().join("known_hosts");
    std::fs::write(&file, "kiana-env-gpu\u{feff}ssh-ed25519 OLD\n").expect("write known_hosts");
    let mut target = target();
    target.known_hosts_file = file.to_string_lossy().into_owned();
    match accept_host_key(&target, &["kiana-env-gpu ssh-ed25519 NEW".to_owned()]).await {
        Err(SshFailure::HostKeyChanged(_)) => {}
        Err(error) => panic!("expected HostKeyChanged, got {error}"),
        Ok(()) => panic!("the old U+FEFF host key is trusted, so the new key must be refused"),
    }
    assert_eq!(
        std::fs::read_to_string(&file).expect("known_hosts"),
        "kiana-env-gpu\u{feff}ssh-ed25519 OLD\n",
        "a refused key is not written"
    );
}

#[test]
fn architectures_normalize_like_the_typescript_helper() {
    assert_eq!(normalize_arch("x86_64").expect("arch"), RemoteArch::X64);
    assert_eq!(normalize_arch("AMD64").expect("arch"), RemoteArch::X64);
    assert_eq!(normalize_arch("x64").expect("arch"), RemoteArch::X64);
    assert_eq!(normalize_arch("aarch64").expect("arch"), RemoteArch::Arm64);
    assert_eq!(normalize_arch("ARM64").expect("arch"), RemoteArch::Arm64);
    assert_eq!(
        normalize_arch("mips").unwrap_err().to_string(),
        "Unsupported remote architecture: mips"
    );
}

#[test]
fn daemon_paths_are_named_by_the_hash_prefix() {
    let remote = RemotePlatform {
        platform: RemotePlatformName::Linux,
        arch: RemoteArch::X64,
        home: "/home/me".to_owned(),
        shell: None,
        warnings: Vec::new(),
    };
    assert_eq!(
        daemon_path(
            &remote,
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        ),
        "/home/me/.kiana/mobile/tools/kiana-env-0123456789abcdef0123456789abcdef"
    );
    let windows = RemotePlatform {
        platform: RemotePlatformName::Windows,
        arch: RemoteArch::Arm64,
        home: "C:\\Users\\me".to_owned(),
        shell: Some(RemoteShell::Cmd),
        warnings: Vec::new(),
    };
    assert_eq!(
        daemon_path(
            &windows,
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        ),
        "C:\\Users\\me\\.kiana\\mobile\\tools\\kiana-env-0123456789abcdef0123456789abcdef.exe"
    );
}

#[test]
fn powershell_scripts_are_encoded_as_utf16le_base64() {
    // Node: Buffer.from("'KIANA-ENV-PROBE'", "utf16le").toString("base64")
    assert_eq!(
        powershell("'KIANA-ENV-PROBE'"),
        "powershell -NoProfile -NonInteractive -EncodedCommand JwBLAEkAQQBOAEEALQBFAE4AVgAtAFAAUgBPAEIARQAnAA=="
    );
}

#[test]
fn probe_output_is_parsed_after_the_marker() {
    use crate::remote::ssh_diagnostics::SshOperation::ProbePlatform;

    let target = target();
    let probe = parse_probe(
        &target,
        "banner\r\nKIANA-ENV-PROBE\r\nLinux\r\naarch64\r\nAndroid\r\n/home/me\r\n/tmp\r\nlibtermux-exec.so\r\n",
        ProbePlatform,
    )
    .expect("probe");
    assert_eq!(probe.system, "Linux");
    assert_eq!(probe.machine, "aarch64");
    assert_eq!(probe.os, "Android");
    assert_eq!(probe.home, "/home/me");
    assert_eq!(probe.tmpdir, "/tmp");
    assert!(probe.preload.contains("termux-exec"));
    let error = parse_probe(&target, "token=probe-secret", ProbePlatform).unwrap_err();
    assert!(
        error
            .message()
            .contains("did not return a platform probe response")
    );
    assert!(error.message().contains("gpu-box"));
    assert!(!error.message().contains("probe-secret"));
    let sparse = parse_probe(
        &target,
        "KIANA-ENV-PROBE\nLinux\nx86_64\nLinux\n/h",
        ProbePlatform,
    )
    .expect("probe");
    assert_eq!(sparse.tmpdir, "-");
    assert_eq!(sparse.preload, "-");
}

#[test]
fn termux_warnings_are_in_order() {
    let probe = Probe {
        system: "Linux".to_owned(),
        machine: "aarch64".to_owned(),
        os: "Android".to_owned(),
        home: "/".to_owned(),
        tmpdir: "-".to_owned(),
        preload: "-".to_owned(),
    };
    assert_eq!(
        termux_warnings(&probe),
        vec![
            "TMPDIR is not set; Termux's sshd normally sets it to $PREFIX/tmp.".to_owned(),
            "termux-exec is not loaded (LD_PRELOAD); scripts with #!/usr/bin/env shebangs will fail."
                .to_owned(),
            "Android may suspend Termux; run termux-wake-lock on the device to keep the connection alive."
                .to_owned(),
        ]
    );
}

#[test]
fn unknown_host_key_stderr_is_recognized() {
    assert!(stderr_means_unknown_host_key(
        "Host key verification failed."
    ));
    assert!(stderr_means_unknown_host_key(
        "No ED25519 host key is known for [127.0.0.1]:2222 and you have requested strict checking."
    ));
    assert!(!stderr_means_unknown_host_key(
        "REMOTE HOST IDENTIFICATION HAS CHANGED!"
    ));
    assert!(!stderr_means_unknown_host_key(
        "Permission denied (publickey)."
    ));
}

#[test]
fn launch_commands_match_the_typescript_forms() {
    let linux = RemotePlatform {
        platform: RemotePlatformName::Linux,
        arch: RemoteArch::X64,
        home: "/home/me".to_owned(),
        shell: None,
        warnings: Vec::new(),
    };
    assert_eq!(
        launch_command(&linux, "/home/me/.kiana/mobile/tools/kiana-env-abc", false).unwrap(),
        "'/home/me/.kiana/mobile/tools/kiana-env-abc'"
    );
    assert_eq!(
        launch_command(&linux, "/x", true).unwrap(),
        "exec \"$SHELL\" -lc 'exec \"$0\" \"$@\"' '/x'"
    );
    let powershell_shell = RemotePlatform {
        platform: RemotePlatformName::Windows,
        arch: RemoteArch::X64,
        home: "C:\\Users\\me".to_owned(),
        shell: Some(RemoteShell::Powershell),
        warnings: Vec::new(),
    };
    assert_eq!(
        launch_command(&powershell_shell, "C:\\a b\\kiana-env.exe", false).unwrap(),
        "& 'C:\\a b\\kiana-env.exe'"
    );
    let cmd = RemotePlatform {
        platform: RemotePlatformName::Windows,
        arch: RemoteArch::X64,
        home: "C:\\Users\\me".to_owned(),
        shell: Some(RemoteShell::Cmd),
        warnings: Vec::new(),
    };
    assert_eq!(
        launch_command(&cmd, "C:\\a b\\kiana-env.exe", false).unwrap(),
        "\"C:\\a b\\kiana-env.exe\""
    );
    assert_eq!(
        launch_command(&cmd, "C:\\kiana-env.exe", false).unwrap(),
        "C:\\kiana-env.exe"
    );
    assert!(launch_command(&cmd, "C:/%TEMP%/daemon.exe", false).is_err());
    assert_eq!(
        launch_command(&cmd, "C:/A&B/daemon.exe", false).unwrap(),
        "\"C:/A&B/daemon.exe\""
    );
}

/// 写一个假的 `ssh`：把收到的远端命令逐行记到 `log`，再用 `body` 回答。
#[cfg(unix)]
fn fake_ssh(directory: &std::path::Path, body: &str, log: &std::path::Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let path = directory.join("ssh");
    let script = format!(
        "#!/bin/sh\nfor last do :; done\nprintf '%s\\n' \"$last\" >> '{}'\n{body}\n",
        log.display()
    );
    std::fs::write(&path, script).expect("write the fake ssh");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .expect("make the fake ssh executable");
    path.to_string_lossy().into_owned()
}

#[cfg(unix)]
fn fake_target(directory: &std::path::Path, ssh: String) -> SshTarget {
    SshTarget {
        host: "fake-host".to_owned(),
        user: None,
        port: None,
        identity_file: None,
        known_hosts_file: directory.join("known_hosts").to_string_lossy().into_owned(),
        host_key_alias: "kiana-env-fake".to_owned(),
        ssh: Some(ssh),
        config_file: None,
    }
}

/// Rerun the test fixture if a concurrent test forked while the fake SSH script was being written.
#[cfg(unix)]
async fn detect_platform_with_clean_log(
    target: &SshTarget,
    log: &std::path::Path,
) -> Result<RemotePlatform, SshFailure> {
    for _ in 0..20 {
        std::fs::write(log, "").expect("truncate the fake ssh log");
        let result = detect_platform(target).await;
        let invocations = std::fs::read_to_string(log).unwrap_or_default();
        let posix_ran = invocations
            .lines()
            .next()
            .is_some_and(|line| line.contains("uname"));
        let contaminated = !posix_ran || result.as_ref().err().is_some_and(is_text_file_busy);
        if !contaminated {
            return result;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    detect_platform(target).await
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detect_platform_reports_unparseable_output_without_retrying() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let log = directory.path().join("ssh.log");
    let ssh = fake_ssh(directory.path(), "echo 'Welcome token=probe-secret'", &log);
    let target = fake_target(directory.path(), ssh);
    let error = detect_platform_with_clean_log(&target, &log)
        .await
        .expect_err("the response has no probe marker");
    assert!(
        error
            .message()
            .contains("did not return a platform probe response")
    );
    assert!(!error.message().contains("probe-secret"));
    let invocations = std::fs::read_to_string(&log).expect("the fake ssh log");
    assert_eq!(invocations.lines().count(), 1, "no Windows-probe retry");
}

#[cfg(unix)]
#[tokio::test]
async fn detect_platform_probes_windows_when_the_remote_shell_reports_missing_sh() {
    use std::sync::{Arc, Mutex};

    use super::platform::detect_platform_with_control;
    use super::progress::{SshOperationControl, SshProgress, SshProgressStage};

    let directory = tempfile::tempdir().expect("temporary directory");
    let log = directory.path().join("ssh.log");
    let body = r#"case "$last" in
  *uname*) printf '%s\n' "'sh' is not recognized as an internal or external command," 'operable program or batch file.' >&2; exit 1;;
  *powershell*) printf '%s\n' 'KIANA-ENV-PROBE' 'Windows' 'AMD64' '-' 'C:\Users\tester' '-' '-';;
  *%OS%*) echo 'Windows_NT';;
esac"#;
    let ssh = fake_ssh(directory.path(), body, &log);
    let target = fake_target(directory.path(), ssh);
    let events = Arc::new(Mutex::new(Vec::new()));
    let control = SshOperationControl {
        on_progress: Some(Arc::new({
            let events = Arc::clone(&events);
            move |event| events.lock().expect("progress events").push(event)
        })),
        cancellation: None,
    };
    let remote = detect_platform_with_control(&target, &control)
        .await
        .expect("detect Windows");
    assert_eq!(
        remote,
        RemotePlatform {
            platform: RemotePlatformName::Windows,
            arch: RemoteArch::X64,
            home: "C:\\Users\\tester".to_owned(),
            shell: Some(RemoteShell::Cmd),
            warnings: Vec::new(),
        }
    );
    let invocations = std::fs::read_to_string(&log).expect("the fake ssh log");
    assert_eq!(
        invocations.lines().count(),
        3,
        "POSIX probe, Windows probe, echo %OS%"
    );
    assert_eq!(
        *events.lock().expect("progress events"),
        [
            SshProgressStage::ProbingPlatform,
            SshProgressStage::ProbingWindows,
            SshProgressStage::DetectingWindowsShell,
        ]
        .map(|stage| SshProgress {
            stage,
            transferred_bytes: 0,
            total_bytes: None,
        })
    );
}

#[cfg(unix)]
#[tokio::test]
async fn detect_platform_probes_windows_when_uname_identifies_mingw() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let log = directory.path().join("ssh.log");
    let body = r#"case "$last" in
  *uname*) printf '%s\n' 'KIANA-ENV-PROBE' 'MINGW64_NT-10.0' 'x86_64' '-' '/c/Users/tester' '-' '-';;
  *powershell*) printf '%s\n' 'KIANA-ENV-PROBE' 'Windows' 'ARM64' '-' 'C:\Users\tester' '-' '-';;
  *%OS%*) echo '%OS%';;
esac"#;
    let ssh = fake_ssh(directory.path(), body, &log);
    let target = fake_target(directory.path(), ssh);
    let remote = detect_platform_with_clean_log(&target, &log)
        .await
        .expect("detect Windows through its compatibility shell");
    assert_eq!(remote.platform, RemotePlatformName::Windows);
    assert_eq!(remote.arch, RemoteArch::Arm64);
    assert_eq!(remote.home, "C:\\Users\\tester");
}

#[cfg(unix)]
#[tokio::test]
async fn detect_platform_returns_connection_and_authentication_failures_without_retrying() {
    for diagnostic in [
        "ssh: connect to host fake-host port 22: Connection timed out",
        "fake-host: Permission denied (publickey).",
        "ssh: connect to host fake-host port 22: No route to host",
        "Host key verification failed.",
    ] {
        let directory = tempfile::tempdir().expect("temporary directory");
        let log = directory.path().join("ssh.log");
        let body = format!("printf '%s\\n' '{diagnostic}' 'sh: command not found' >&2; exit 255");
        let ssh = fake_ssh(directory.path(), &body, &log);
        let target = fake_target(directory.path(), ssh);
        let error = detect_platform_with_clean_log(&target, &log)
            .await
            .expect_err("SSH could not connect");
        if diagnostic.contains("Host key verification failed") {
            assert!(matches!(error, SshFailure::HostKeyUnknown(_)));
        } else {
            let SshFailure::Ssh(error) = error else {
                panic!("expected an SSH error, got {error:?}");
            };
            assert_eq!(error.exit_code, Some(255));
        }
        let invocations = std::fs::read_to_string(&log).expect("the fake ssh log");
        assert_eq!(
            invocations.lines().count(),
            1,
            "no Windows retry for {diagnostic}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_a_platform_probe_signals_the_ssh_child() {
    use tokio_util::sync::CancellationToken;

    use super::platform::detect_platform_with_control;
    use super::progress::SshOperationControl;

    let directory = tempfile::tempdir().expect("temporary directory");
    let log = directory.path().join("ssh.log");
    let started = directory.path().join("started");
    let stopped = directory.path().join("stopped");
    let body = format!(
        "trap 'touch {}; exit 0' TERM\ntouch '{}'\nwhile :; do sleep 0.02; done",
        stopped.display(),
        started.display()
    );
    let ssh = fake_ssh(directory.path(), &body, &log);
    let target = fake_target(directory.path(), ssh);
    let cancellation = CancellationToken::new();
    let control = SshOperationControl {
        cancellation: Some(cancellation.clone()),
        ..SshOperationControl::default()
    };
    let wait_for_marker = |path: std::path::PathBuf| async move {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !path.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the child should write the marker promptly");
    };
    let probe = detect_platform_with_control(&target, &control);
    tokio::pin!(probe);
    tokio::select! {
        result = &mut probe => panic!("the probe finished before cancellation: {result:?}"),
        () = wait_for_marker(started) => {}
    }
    cancellation.cancel();
    let result = tokio::time::timeout(Duration::from_secs(2), probe)
        .await
        .expect("probe responds to cancellation promptly");
    assert!(
        matches!(result, Err(SshFailure::Cancelled { .. })),
        "{result:?}"
    );
    wait_for_marker(stopped).await;
    let invocations = std::fs::read_to_string(&log).expect("the fake ssh log");
    assert_eq!(invocations.lines().count(), 1, "no Windows-probe retry");
}

/// host key 变化不在重试之列：只调用一次 `ssh`，错误原样上抛（ssh.ts:331-333）。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detect_platform_propagates_a_changed_host_key_without_retrying() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let log = directory.path().join("ssh.log");
    let body = r#"case "$last" in
  *uname*) echo 'REMOTE HOST IDENTIFICATION HAS CHANGED!' >&2; exit 255;;
  *) printf '%s\n' 'KIANA-ENV-PROBE' 'Windows' 'AMD64' '-' 'C:\Users\tester' '-' '-';;
esac"#;
    let ssh = fake_ssh(directory.path(), body, &log);
    let target = fake_target(directory.path(), ssh);
    match detect_platform_with_clean_log(&target, &log).await {
        Err(SshFailure::HostKeyChanged(_)) => {}
        Err(error) => panic!("expected HostKeyChanged, got {error}"),
        Ok(remote) => panic!("expected HostKeyChanged, got {remote:?}"),
    }
    let invocations = std::fs::read_to_string(&log).expect("the fake ssh log");
    assert_eq!(invocations.lines().count(), 1, "no Windows-probe retry");
}

/// 回归（review finding）：同一个 known-hosts 文件的所有重写严格串行，无论多少个调用者重叠。
/// TS 的 `knownHostsChanges` 永远存着该文件最新的 promise（ssh.ts:224-251）。
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn known_hosts_changes_are_serialized_for_every_overlapping_caller() {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    let directory = tempfile::tempdir().expect("temporary directory");
    let file = directory
        .path()
        .join("known_hosts")
        .to_string_lossy()
        .into_owned();
    let (a_started_tx, a_started) = channel::<()>();
    let (release_a_tx, release_a) = channel::<()>();
    let (b_started_tx, b_started) = channel::<()>();
    let (release_b_tx, release_b) = channel::<()>();
    let (d_started_tx, d_started) = channel::<()>();
    let (release_d_tx, release_d) = channel::<()>();

    let a = {
        let file = file.clone();
        tokio::spawn(async move {
            change_known_hosts(&file, move |mut lines| {
                a_started_tx.send(()).expect("signal A");
                release_a
                    .recv_timeout(Duration::from_secs(10))
                    .expect("release A");
                lines.push("a".to_owned());
                Ok(lines)
            })
            .await
        })
    };
    a_started
        .recv_timeout(Duration::from_secs(10))
        .expect("A starts");
    let b = {
        let file = file.clone();
        tokio::spawn(async move {
            change_known_hosts(&file, move |mut lines| {
                b_started_tx.send(()).expect("signal B");
                release_b
                    .recv_timeout(Duration::from_secs(10))
                    .expect("release B");
                lines.push("b".to_owned());
                Ok(lines)
            })
            .await
        })
    };
    release_a_tx.send(()).expect("release A");
    a.await.expect("A completes").expect("A succeeds");
    b_started
        .recv_timeout(Duration::from_secs(10))
        .expect("B starts");
    // A 完成时旧实现会删掉表项（B 还持有旧锁）。修复后 D 必须排在 B 后面。
    let d = {
        let file = file.clone();
        tokio::spawn(async move {
            change_known_hosts(&file, move |mut lines| {
                d_started_tx.send(()).expect("signal D");
                release_d
                    .recv_timeout(Duration::from_secs(10))
                    .expect("release D");
                lines.push("d".to_owned());
                Ok(lines)
            })
            .await
        })
    };
    assert!(
        d_started.recv_timeout(Duration::from_millis(500)).is_err(),
        "D must wait for B's change to finish"
    );
    release_b_tx.send(()).expect("release B");
    b.await.expect("B completes").expect("B succeeds");
    release_d_tx.send(()).expect("release D");
    d.await.expect("D completes").expect("D succeeds");
    let mut lines: Vec<String> = std::fs::read_to_string(&file)
        .expect("known_hosts")
        .lines()
        .map(str::to_owned)
        .collect();
    lines.sort();
    assert_eq!(lines, ["a", "b", "d"], "no rewrite is lost");
}

// -----------------------------------------------------------------------
// 回归（review findings）：本地文件系统失败用 Node 的 fs 消息；local 的 Node 名字
// -----------------------------------------------------------------------

#[cfg(unix)]
fn running_as_root() -> bool {
    // SAFETY: `geteuid` 只读进程的 euid。
    unsafe { libc::geteuid() == 0 }
}

fn remote_for_tests() -> RemotePlatform {
    RemotePlatform {
        platform: RemotePlatformName::Linux,
        arch: RemoteArch::X64,
        home: "/home/me".to_owned(),
        shell: None,
        warnings: Vec::new(),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn deploy_daemon_reports_local_read_failures_without_echoing_the_binary_path() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("temporary directory");
    let remote = remote_for_tests();
    let target = target();
    let as_directory = directory.path().to_string_lossy().into_owned();
    let error = deploy_daemon(&target, &remote, Some(&as_directory))
        .await
        .expect_err("a directory cannot be read as a binary");
    assert!(error.message().contains("is a directory"), "{error}");
    assert!(!error.message().contains(&as_directory), "{error}");
    if !running_as_root() {
        let file = directory.path().join("daemon");
        std::fs::write(&file, b"x").expect("write the binary");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000))
            .expect("make the binary unreadable");
        let as_file = file.to_string_lossy().into_owned();
        let error = deploy_daemon(&target, &remote, Some(&as_file))
            .await
            .expect_err("the binary is unreadable");
        assert!(error.message().contains("permission was denied"), "{error}");
        assert!(!error.message().contains(&as_file), "{error}");
    }
}

/// 回归（review finding）：`changeKnownHosts` 的 mkdir/read/write/rename 失败都用 Node 的
/// fs 消息；写入失败的 syscall 是 `open`，路径是临时文件。
#[cfg(unix)]
#[tokio::test]
async fn change_known_hosts_reports_node_write_errors() {
    use std::os::unix::fs::PermissionsExt;
    if running_as_root() {
        return;
    }
    let directory = tempfile::tempdir().expect("temporary directory");
    let read_only = directory.path().join("ro");
    std::fs::create_dir(&read_only).expect("create the read-only directory");
    std::fs::set_permissions(&read_only, std::fs::Permissions::from_mode(0o500))
        .expect("make the directory read-only");
    let mut target = target();
    target.known_hosts_file = read_only.join("known_hosts").to_string_lossy().into_owned();
    let error = forget_host_key(&target)
        .await
        .expect_err("the file cannot be written");
    let message = error.to_string();
    assert!(
        message.starts_with(&format!(
            "EACCES: permission denied, open '{}.",
            target.known_hosts_file
        )),
        "unexpected message: {message}"
    );
    assert!(message.ends_with(".tmp'"), "unexpected message: {message}");
}

/// 回归（review finding）：`rename` 失败的 Node 消息是
/// `<CODE>: <描述>, rename '<from>' -> '<to>'`。
#[cfg(unix)]
#[test]
fn rename_errors_use_the_node_message() {
    let error = std::io::Error::from_raw_os_error(libc::ENOENT);
    assert_eq!(
        node_fs_error_pair(&error, "rename", "/x", "/y").to_string(),
        "ENOENT: no such file or directory, rename '/x' -> '/y'"
    );
    let error = std::io::Error::from_raw_os_error(libc::EACCES);
    assert_eq!(
        node_fs_error(&error, "open", "/tmp/x").to_string(),
        "EACCES: permission denied, open '/tmp/x'"
    );
}

/// 回归（review finding）：递归 `mkdir` 的错误带失败的那一级路径（Node 的
/// `mkdir '/ro/a'`），已存在的文件报 EEXIST，已存在的目录成功。
#[cfg(unix)]
#[test]
fn make_directory_reports_the_failing_component() {
    use std::os::unix::fs::PermissionsExt;
    if running_as_root() {
        return;
    }
    let directory = tempfile::tempdir().expect("temporary directory");
    let read_only = directory.path().join("ro");
    std::fs::create_dir(&read_only).expect("create the read-only directory");
    std::fs::set_permissions(&read_only, std::fs::Permissions::from_mode(0o500))
        .expect("make the directory read-only");
    let error = make_directory(&read_only.join("a/b/c")).expect_err("mkdir fails");
    assert_eq!(
        error.to_string(),
        format!(
            "EACCES: permission denied, mkdir '{}'",
            read_only.join("a").display()
        )
    );
    let file = directory.path().join("file");
    std::fs::write(&file, "x").expect("write the file");
    assert_eq!(
        make_directory(&file).unwrap_err().to_string(),
        format!("EEXIST: file already exists, mkdir '{}'", file.display())
    );
    make_directory(&read_only).expect("an existing directory is fine");
}

/// 回归（review finding）：`mkdtemp` 失败用 Node 的 `mkdtemp '<path>'` 消息（路径带随机
/// 后缀），不是固定的 "could not create a temporary directory"。
#[cfg(unix)]
#[test]
fn mkdtemp_reports_the_node_error() {
    use std::os::unix::fs::PermissionsExt;
    if running_as_root() {
        return;
    }
    let directory = tempfile::tempdir().expect("temporary directory");
    let read_only = directory.path().join("ro");
    std::fs::create_dir(&read_only).expect("create the read-only directory");
    std::fs::set_permissions(&read_only, std::fs::Permissions::from_mode(0o500))
        .expect("make the directory read-only");
    let message = mkdtemp_in(&read_only, "kiana-env-hostkey-")
        .expect_err("mkdtemp fails")
        .to_string();
    let prefix = format!(
        "EACCES: permission denied, mkdtemp '{}/kiana-env-hostkey-",
        read_only.display()
    );
    assert!(
        message.starts_with(&prefix),
        "unexpected message: {message}"
    );
    assert!(message.ends_with('\''), "unexpected message: {message}");
}

/// 回归（review finding）：`localDaemon` 的错误消息用 `process.platform`/`process.arch`
/// 的拼写（`sunos`、`ia32`、`ppc`、`ppc64`、`loong64`），不是 Rust 的 `solaris`/`x86`/…
#[test]
fn local_names_follow_process_platform_and_arch() {
    assert_eq!(node_platform_name("solaris"), "sunos");
    assert_eq!(node_platform_name("illumos"), "sunos");
    assert_eq!(node_platform_name("macos"), "darwin");
    assert_eq!(node_platform_name("windows"), "win32");
    assert_eq!(node_platform_name("linux"), "linux");
    assert_eq!(node_arch_name("x86_64"), "x64");
    assert_eq!(node_arch_name("aarch64"), "arm64");
    assert_eq!(node_arch_name("x86"), "ia32");
    assert_eq!(node_arch_name("powerpc"), "ppc");
    assert_eq!(node_arch_name("powerpc64"), "ppc64");
    assert_eq!(node_arch_name("powerpc64le"), "ppc64");
    assert_eq!(node_arch_name("loongarch64"), "loong64");
    assert_eq!(node_arch_name("riscv64"), "riscv64");
    assert_eq!(
        normalize_arch(node_arch_name("x86"))
            .unwrap_err()
            .to_string(),
        "Unsupported remote architecture: ia32"
    );
}

/// 回归（review finding）：`spawn()` 同步抛出的 errno（ENAMETOOLONG 等）不是 `SshError`
/// （Node 的 ErrnoException 直接让 runSsh 的 Promise 拒绝），诊断不回显可执行文件路径。
#[cfg(unix)]
#[tokio::test]
async fn a_synchronously_rejected_spawn_is_not_an_ssh_error() {
    let mut target = target();
    // 单个路径分量超过 NAME_MAX：`spawn()` 同步失败。
    target.ssh = Some(format!("/tmp/{}", "x".repeat(300)));
    match run_ssh(&target, "exit 0", RunSshOptions::default()).await {
        Err(SshFailure::Other(message)) => {
            assert!(message.contains("executable path is invalid or too long"));
            assert!(message.contains("ssh -V"));
            assert!(!message.contains("/tmp/"));
        }
        other => panic!("expected a plain error, got {other:?}"),
    }
}
