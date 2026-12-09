use std::io;
use std::net::Ipv6Addr;

use crate::remote::ssh::{
    HostKeyChangedError, HostKeyUnknownError, SshError, SshFailure, SshTarget,
};

const MISSING_POSIX_SHELL: &str = "The remote shell could not run the POSIX probe command sh.";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::remote) enum SshOperation {
    ProbePlatform,
    ProbeWindows,
    DetectWindowsShell,
    ScanHostKey,
    CheckDaemon,
    UploadDaemon,
    StartDaemon,
    #[default]
    RunCommand,
}

impl SshOperation {
    fn description(self) -> &'static str {
        match self {
            Self::ProbePlatform => "probing the remote platform with the POSIX shell",
            Self::ProbeWindows => "probing the remote platform with PowerShell",
            Self::DetectWindowsShell => "identifying the Windows SSH shell",
            Self::ScanHostKey => "checking the SSH host key",
            Self::CheckDaemon => "checking the kiana-env daemon",
            Self::UploadDaemon => "uploading the kiana-env daemon",
            Self::StartDaemon => "starting the kiana-env daemon",
            Self::RunCommand => "running a remote command",
        }
    }
}

// Render only a hostname or an IP literal. SSH usernames, URL userinfo, identity paths, remote
// commands, and child output can include secrets and are never used in diagnostic text.
fn diagnostic_host(target: &SshTarget) -> Option<&str> {
    let host = target
        .host
        .rsplit_once('@')
        .map_or(target.host.as_str(), |(_, host)| host);
    if host.is_empty() || host.starts_with('-') {
        return None;
    }
    if host.contains(':') {
        let address = host
            .strip_prefix('[')
            .and_then(|address| address.strip_suffix(']'))
            .unwrap_or(host);
        let (ip, scope) = address
            .split_once('%')
            .map_or((address, None), |(ip, scope)| (ip, Some(scope)));
        return (ip.parse::<Ipv6Addr>().is_ok() && scope.is_none_or(is_host_name))
            .then_some(address);
    }
    is_host_name(host).then_some(host)
}

fn is_host_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn ssh_check_command(target: &SshTarget, options: &str, remote_command: &str) -> String {
    let Some(host) = diagnostic_host(target) else {
        return "ssh -V".to_owned();
    };
    let port = target
        .port
        .filter(|port| (1..=65535).contains(port))
        .map_or_else(String::new, |port| format!(" -p {port}"));
    format!("ssh {options}{port} -- {host}{remote_command}")
}

fn diagnostic(target: &SshTarget, operation: SshOperation, cause: &str, next_step: &str) -> String {
    let host = diagnostic_host(target).unwrap_or("<configured host>");
    let operation = operation.description();
    format!("{cause}\nSSH target {host} while {operation}.\n{next_step}")
}

/// Formats a diagnostic from a fixed cause or numeric metadata. Child output belongs in the
/// classification step, where only recognized wording is carried into the diagnostic.
pub(in crate::remote) fn ssh_operation_message(
    target: &SshTarget,
    operation: SshOperation,
    cause: &str,
) -> String {
    let check = ssh_check_command(target, "-v -T -o BatchMode=yes", " \"echo SSH-OK\"");
    diagnostic(target, operation, cause, &format!("Try running `{check}`."))
}

pub(in crate::remote) fn ssh_spawn_message(
    target: &SshTarget,
    operation: SshOperation,
    error: &io::Error,
) -> String {
    let cause = match error.kind() {
        io::ErrorKind::NotFound => "The SSH client could not be found.",
        io::ErrorKind::PermissionDenied => "Permission was denied when starting the SSH client.",
        io::ErrorKind::ExecutableFileBusy => "The SSH client executable is temporarily busy.",
        io::ErrorKind::InvalidFilename => "The SSH executable path is invalid or too long.",
        io::ErrorKind::ArgumentListTooLong => "The SSH command has too many argument bytes.",
        _ => "The SSH client could not be started.",
    };
    diagnostic(
        target,
        operation,
        cause,
        "Check the configured executable and run `ssh -V` to verify OpenSSH is available.",
    )
}

pub(in crate::remote) fn ssh_keygen_message(target: &SshTarget, error: &io::Error) -> String {
    let cause = match error.kind() {
        io::ErrorKind::NotFound => "The OpenSSH fingerprint tool ssh-keygen could not be found.",
        io::ErrorKind::PermissionDenied => "Permission was denied when starting ssh-keygen.",
        _ => "The OpenSSH fingerprint tool ssh-keygen could not be started.",
    };
    diagnostic(
        target,
        SshOperation::ScanHostKey,
        cause,
        "Check the OpenSSH installation with `ssh -V`.",
    )
}

pub(in crate::remote) fn ssh_timeout_message(
    target: &SshTarget,
    operation: SshOperation,
    timeout_ms: u64,
) -> String {
    let seconds = std::time::Duration::from_millis(timeout_ms).as_secs_f64();
    ssh_operation_message(
        target,
        operation,
        &format!("SSH did not finish within {seconds} s."),
    )
}

pub(in crate::remote) fn ssh_cancelled_message(
    target: &SshTarget,
    operation: SshOperation,
) -> String {
    ssh_operation_message(target, operation, "The SSH operation was cancelled.")
}

pub(in crate::remote) fn ssh_daemon_binary_message(
    target: &SshTarget,
    platform: &str,
    error: &io::Error,
) -> String {
    let explanation = match error.kind() {
        io::ErrorKind::NotFound => "could not be found locally",
        io::ErrorKind::PermissionDenied => "could not be opened because permission was denied",
        io::ErrorKind::IsADirectory => "is a directory",
        _ => "could not be read",
    };
    diagnostic(
        target,
        SshOperation::CheckDaemon,
        &format!("The local kiana-env daemon for {platform} {explanation}."),
        "Check the configured binary or build it with `cargo build --release -p kiana-env`.",
    )
}

pub(in crate::remote) fn ssh_daemon_hash_message(target: &SshTarget) -> String {
    let check = ssh_check_command(
        target,
        "-T -o BatchMode=yes",
        " \"command -v sha256sum || command -v shasum || command -v openssl\"",
    );
    diagnostic(
        target,
        SshOperation::CheckDaemon,
        "The remote host has no available command to verify the daemon's SHA-256 hash.",
        &format!("Check the remote tools with `{check}`."),
    )
}

pub(in crate::remote) fn stderr_means_unknown_host_key(stderr: &str) -> bool {
    stderr.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.contains("host key verification failed")
            || lower
                .split_once(" host key is known")
                .is_some_and(|(prefix, _)| prefix.contains("no "))
    })
}

fn transport_error(stderr: &str, code: Option<i32>) -> Option<&'static str> {
    if (stderr.contains("permission denied") && code == Some(255))
        || stderr.contains("permission denied (publickey")
        || stderr.contains("permission denied (keyboard-interactive")
        || stderr.contains("permission denied (password")
        || stderr.contains("permission denied (gssapi")
        || stderr.contains("authentication failed")
        || stderr.contains("authentication failure")
        || stderr.contains("no supported authentication methods")
    {
        return Some("SSH authentication failed. Check the account and SSH key.");
    }
    if stderr.contains("timed out") || stderr.contains("connection timeout") {
        return Some("The SSH connection timed out.");
    }
    if stderr.contains("connection refused") {
        return Some("The remote host refused the SSH connection.");
    }
    if stderr.contains("no route to host")
        || stderr.contains("unreachable")
        || stderr.contains("host is down")
    {
        return Some("The SSH host could not be reached.");
    }
    if stderr.contains("could not resolve hostname")
        || stderr.contains("temporary failure in name resolution")
        || stderr.contains("name or service not known")
    {
        return Some("The SSH hostname could not be resolved.");
    }
    if stderr.contains("connection reset")
        || stderr.contains("connection closed")
        || stderr.contains("broken pipe")
    {
        return Some("The SSH connection closed before the remote command completed.");
    }
    None
}

fn missing_posix_shell(stderr: &str) -> bool {
    stderr.lines().any(|line| {
        let line = line.trim();
        line.contains("'sh' is not recognized as an internal or external command")
            || line.contains("the term 'sh' is not recognized")
            || (line.starts_with("zsh:") && line.ends_with(" command not found: sh"))
            || line == "fish: unknown command: sh"
            || line.rsplit_once("sh: ").is_some_and(|(prefix, reason)| {
                (prefix.is_empty()
                    || prefix.ends_with(|character: char| {
                        character.is_ascii_whitespace() || character == '/'
                    }))
                    && matches!(
                        reason,
                        "not found" | "command not found" | "no such file or directory"
                    )
            })
    })
}

pub(in crate::remote) fn posix_fallback_evidence(code: Option<i32>, stderr: &str) -> bool {
    if !matches!(code, Some(1..=254)) {
        return false;
    }
    if stderr == MISSING_POSIX_SHELL {
        return true;
    }
    let lower = stderr.to_ascii_lowercase();
    !lower.contains("remote host identification has changed")
        && !stderr_means_unknown_host_key(&lower)
        && transport_error(&lower, code).is_none()
        && missing_posix_shell(&lower)
}

pub(in crate::remote) fn ssh_exit_failure(
    target: &SshTarget,
    operation: SshOperation,
    code: Option<i32>,
    stderr: &str,
) -> SshFailure {
    let lower = stderr.to_ascii_lowercase();
    let host_key_check = || {
        let check = ssh_check_command(target, "-G", "");
        format!(
            "Verify the host key fingerprint with the server administrator. Inspect the SSH configuration with `{check}`."
        )
    };
    if lower.contains("remote host identification has changed") {
        return HostKeyChangedError {
            message: diagnostic(
                target,
                operation,
                "The SSH host key changed.",
                &host_key_check(),
            ),
        }
        .into();
    }
    if stderr_means_unknown_host_key(stderr) {
        return HostKeyUnknownError {
            message: diagnostic(
                target,
                operation,
                "The SSH host key is not trusted yet.",
                &host_key_check(),
            ),
        }
        .into();
    }
    let (cause, safe_stderr) = if let Some(cause) = transport_error(&lower, code) {
        (cause.to_owned(), "")
    } else if operation == SshOperation::ProbePlatform && posix_fallback_evidence(code, stderr) {
        (MISSING_POSIX_SHELL.to_owned(), MISSING_POSIX_SHELL)
    } else {
        let cause = match code {
            Some(255) => "The SSH connection failed before the command completed.".to_owned(),
            Some(code) => format!("The remote command failed with exit code {code}."),
            None => "The SSH process stopped without an exit status.".to_owned(),
        };
        (cause, "")
    };
    SshError {
        message: ssh_operation_message(target, operation, &cause),
        exit_code: code,
        stderr: safe_stderr.to_owned(),
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_posix_probe_failures_without_admitting_transport_failures() {
        for diagnostic in [
            "bash: line 1: sh: command not found",
            "zsh:1: command not found: sh",
            "fish: Unknown command: sh",
            "'sh' is not recognized as an internal or external command,\r\noperable program or batch file.",
            "sh : The term 'sh' is not recognized as the name of a cmdlet, function, script file, or executable program.",
        ] {
            assert!(posix_fallback_evidence(Some(1), diagnostic));
            assert!(!posix_fallback_evidence(Some(255), diagnostic));
            assert!(!posix_fallback_evidence(None, diagnostic));
        }
        for diagnostic in [
            "bash: fish: command not found",
            "permission problem\nssh: connect to host dev port 22: No route to host\nsh: not found",
            "dev: Permission denied (publickey,keyboard-interactive).\nsh: not found",
            "Host key verification failed.\nsh: not found",
            "Unknown shell error: run this command for more information",
        ] {
            assert!(!posix_fallback_evidence(Some(1), diagnostic));
        }
    }

    #[test]
    fn authentication_diagnostics_omit_raw_output_and_credentials() {
        let mut target = SshTarget::new("user:password@dev.example", "hosts-secret", "trusted");
        target.user = Some("secret-user".to_owned());
        target.identity_file = Some("identity-secret".to_owned());
        target.port = Some(2222);
        let failure = ssh_exit_failure(
            &target,
            SshOperation::ProbePlatform,
            Some(255),
            "server: Permission denied (publickey).\nBearer secret-token",
        );
        assert!(failure.message().contains("SSH authentication failed"));
        assert!(failure.message().contains("dev.example"));
        assert!(failure.message().contains("probing the remote platform"));
        assert!(failure.message().contains("-p 2222 -- dev.example"));
        let debug = format!("{failure:?}");
        for secret in [
            "password",
            "secret-user",
            "secret-token",
            "identity-secret",
            "hosts-secret",
        ] {
            assert!(!debug.contains(secret));
        }
    }

    #[test]
    fn retains_only_safe_probe_evidence() {
        let target = SshTarget::new("dev.example", "hosts", "trusted");
        let failure = ssh_exit_failure(
            &target,
            SshOperation::ProbePlatform,
            Some(127),
            "sh: not found\nsession-token=secret",
        );
        let SshFailure::Ssh(error) = failure else {
            panic!("expected an SSH command failure");
        };
        assert!(posix_fallback_evidence(error.exit_code, &error.stderr));
        assert!(!format!("{error:?}").contains("session-token"));
    }

    #[test]
    fn troubleshooting_commands_do_not_render_shell_metacharacters() {
        let target = SshTarget::new("dev.example$(command)", "hosts", "trusted");
        let error = ssh_spawn_message(
            &target,
            SshOperation::StartDaemon,
            &io::Error::new(io::ErrorKind::NotFound, "custom-executable-secret"),
        );
        assert!(error.contains("The SSH client could not be found"));
        assert!(error.contains("starting the kiana-env daemon"));
        assert!(error.contains("ssh -V"));
        assert!(!error.contains("$(command)"));
        assert!(!error.contains("custom-executable-secret"));
    }
}
