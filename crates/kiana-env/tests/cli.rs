//! CLI 行为（spec §3.1）：`--version`、usage、退出码、多余参数、stdin EOF。

use crate::common;

use common::{Daemon, TOKEN, TempDir};
use serde_json::Value;
use std::process::{Command, ExitStatus};
use std::time::Duration;

fn code(status: ExitStatus) -> i32 {
    status.code().expect("kiana-env exits normally")
}

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kiana-env"))
}

#[test]
fn prints_the_version_for_both_aliases() {
    for flag in ["--version", "-V"] {
        let output = binary().arg(flag).output().unwrap();
        assert_eq!(code(output.status), 0);
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("kiana-env {}\n", env!("KIANA_ENV_VERSION"))
        );
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn prints_help_for_both_aliases() {
    let help = binary().arg("--help").output().unwrap();
    let alias = binary().arg("-h").output().unwrap();
    assert_eq!(code(help.status), 0);
    assert_eq!(code(alias.status), 0);
    assert!(help.stderr.is_empty());
    assert!(alias.stderr.is_empty());
    assert_eq!(help.stdout, alias.stdout);
    let text = String::from_utf8(help.stdout).unwrap();
    for entry in [
        "serve --token <hex>",
        "doctor",
        "--version",
        "TMPDIR",
        "SHELL",
    ] {
        assert!(text.contains(entry), "help omitted {entry}: {text}");
    }
}

#[test]
fn prints_the_version_when_more_arguments_follow() {
    // `--version` only counts as args[1]; extra arguments are ignored.
    let mut daemon = Daemon::spawn_with_args(&["--version", "extra"]);
    assert_eq!(
        daemon.handshake(),
        format!("kiana-env {}\n", env!("KIANA_ENV_VERSION"))
    );
    daemon.close_stdin();
    assert_eq!(code(daemon.wait(Duration::from_secs(10))), 0);
}

#[test]
fn prints_usage_without_arguments() {
    let mut daemon = Daemon::spawn_with_args(&[]);
    assert_eq!(code(daemon.wait(Duration::from_secs(10))), 2);
    assert!(daemon.stderr_text().contains("kiana-env --help"));
}

#[test]
fn prints_usage_for_an_unknown_command() {
    let mut daemon = Daemon::spawn_with_args(&["foo"]);
    assert_eq!(code(daemon.wait(Duration::from_secs(10))), 2);
    assert!(daemon.stderr_text().contains("kiana-env --help"));
}

#[test]
fn explains_a_missing_token_without_handshaking() {
    for args in [&["serve"][..], &["serve", "--token"][..]] {
        let output = binary().args(args).output().unwrap();
        assert_eq!(code(output.status), 2);
        assert!(output.stdout.is_empty());
        let diagnostic = String::from_utf8(output.stderr).unwrap();
        assert!(diagnostic.contains("Missing --token"));
        assert!(diagnostic.contains("forward the client-provided token unchanged"));
    }
}

#[test]
fn rejects_tokens_outside_ascii_hex_before_handshaking() {
    for token in [
        "",
        " ",
        "12\n34",
        "dead\r",
        "ab\tcd",
        "invalid-token-secret",
        "ＦF",
    ] {
        let output = binary().args(["serve", "--token", token]).output().unwrap();
        assert_eq!(code(output.status), 2, "accepted token {token:?}");
        assert!(output.stdout.is_empty());
        let diagnostic = String::from_utf8(output.stderr).unwrap();
        assert!(diagnostic.contains("Invalid --token"));
        assert!(diagnostic.contains("ASCII hexadecimal digits"));
        assert!(!diagnostic.contains("invalid-token-secret"));
    }
}

#[test]
fn explains_conflicting_tokens_without_disclosing_either_value() {
    let output = binary()
        .args(["serve", "--token", "5eC0a1", "--token", "5ec0a1"])
        .output()
        .unwrap();
    assert_eq!(code(output.status), 2);
    assert!(output.stdout.is_empty());
    let diagnostic = String::from_utf8(output.stderr).unwrap();
    assert!(diagnostic.contains("Conflicting --token values"));
    assert!(diagnostic.contains("SSH wrapper"));
    for value in ["5eC0a1", "5ec0a1"] {
        assert!(!diagnostic.contains(value));
    }
}

#[cfg(unix)]
#[test]
fn rejects_non_utf8_tokens_without_panicking() {
    use std::os::unix::ffi::OsStrExt;
    let output = binary()
        .args(["serve", "--token"])
        .arg(std::ffi::OsStr::from_bytes(b"a\xff"))
        .output()
        .unwrap();
    assert_eq!(code(output.status), 2);
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("Invalid --token")
    );
}

#[test]
fn serves_after_extra_arguments_and_finds_the_token_anywhere() {
    let mut daemon = Daemon::spawn_with_args(&["serve", "extra", "--token", TOKEN, "more"]);
    assert_eq!(daemon.handshake(), format!("KIANA-ENV {TOKEN}\n"));
    daemon.close_stdin();
    assert_eq!(code(daemon.wait(Duration::from_secs(10))), 0);
}

#[test]
fn reports_the_remote_environment_and_cleans_the_doctor_probe() {
    let temp = TempDir::with_prefix("kiana-env-rs-doctor-");
    let tmpdir = temp.scratch_dir().to_path_buf();
    let cwd = std::env::current_dir().unwrap();
    let report = doctor(&tmpdir, &cwd);
    assert_eq!(report["version"], env!("KIANA_ENV_VERSION"));
    assert_eq!(report["protocol"], 1);
    assert_eq!(report["os"], std::env::consts::OS);
    assert_eq!(report["arch"], std::env::consts::ARCH);
    assert_eq!(report["cwd"], cwd.to_string_lossy().as_ref());
    assert!(
        report["shell"]["program"].is_string() || report["shell"]["code"] == "shell_unavailable"
    );
    assert!(report["pty"]["shell"].is_string());
    assert!(report["pty"]["available"].is_boolean());
    assert!(report["watch"]["native"]["available"].is_boolean());
    assert_eq!(report["watch"]["polling"]["available"], true);
    assert_eq!(report["handles"]["maxPerConnection"], 4096);
    #[cfg(unix)]
    {
        let soft = &report["handles"]["osOpenFileLimit"]["soft"];
        assert!(soft.is_number() || soft == "unlimited");
    }
    assert_eq!(report["tmpdir"]["path"], tmpdir.to_string_lossy().as_ref());
    assert_eq!(report["tmpdir"]["writable"], true);
    assert!(tmpdir.read_dir().unwrap().next().is_none());
}

#[test]
fn reports_a_temporary_directory_write_failure() {
    let temp = TempDir::with_prefix("kiana-env-rs-doctor-no-tmp-");
    let missing = temp.path().join("missing-directory");
    let report = doctor(&missing, temp.path());
    assert_eq!(report["tmpdir"]["path"], missing.to_string_lossy().as_ref());
    assert_eq!(report["tmpdir"]["writable"], false);
    assert!(report["tmpdir"]["error"].is_string());
    assert!(!missing.exists());
}

fn doctor(temporary: &std::path::Path, cwd: &std::path::Path) -> Value {
    let output = binary()
        .arg("doctor")
        .current_dir(cwd)
        .env("TMPDIR", temporary)
        .env("TMP", temporary)
        .env("TEMP", temporary)
        .output()
        .unwrap();
    assert_eq!(code(output.status), 0);
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).expect("doctor prints one JSON object")
}

#[test]
fn exits_zero_at_the_end_of_stdin() {
    let mut daemon = Daemon::start(&[]);
    assert_eq!(daemon.handshake(), format!("KIANA-ENV {TOKEN}\n"));
    daemon.close_stdin();
    assert_eq!(code(daemon.wait(Duration::from_secs(10))), 0);
    assert_eq!(daemon.stderr_text(), "");
}

#[test]
fn treats_a_partial_length_header_as_a_clean_end() {
    // `read_exact` reports UnexpectedEof for 1..3 bytes too, so the daemon stops without an error.
    let mut daemon = Daemon::start(&[]);
    assert_eq!(daemon.handshake(), format!("KIANA-ENV {TOKEN}\n"));
    daemon.send_raw(&[0, 0, 0]);
    daemon.close_stdin();
    assert_eq!(code(daemon.wait(Duration::from_secs(10))), 0);
    assert_eq!(daemon.stderr_text(), "");
}
