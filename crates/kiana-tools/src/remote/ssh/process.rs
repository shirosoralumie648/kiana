use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

use crate::remote::child_process::terminate_child;
use crate::remote::ssh_diagnostics::{
    SshOperation, ssh_cancelled_message, ssh_exit_failure, ssh_operation_message,
    ssh_spawn_message, ssh_timeout_message,
};

use super::daemon::DaemonUpload;
use super::{SshError, SshFailure, SshOperationControl, SshTarget, lock, ssh_arguments};

const SSH_TIMEOUT_MS: u64 = 60_000;
pub(super) const UPLOAD_TIMEOUT_MS: u64 = 300_000;

/// Options for one child process. Host-key scanning supplies its own arguments.
#[derive(Default)]
pub(super) struct RunSshOptions<'a> {
    pub(super) upload: Option<DaemonUpload<'a>>,
    pub(super) args: Option<Vec<String>>,
    pub(super) timeout_ms: Option<u64>,
    pub(super) control: Option<&'a SshOperationControl>,
    pub(super) operation: SshOperation,
}

/// Collects output from a host-key fingerprint subprocess.
pub(super) async fn read_all(
    mut stream: impl tokio::io::AsyncRead + Unpin,
    sink: Arc<Mutex<Vec<u8>>>,
) {
    let mut chunk = vec![0u8; 16 * 1024];
    loop {
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => lock(&sink).extend_from_slice(&chunk[..read]),
        }
    }
}

/// Runs one SSH command, advancing all pipes and the child wait together.
pub(super) async fn run_ssh(
    target: &SshTarget,
    command: &str,
    options: RunSshOptions<'_>,
) -> Result<String, SshFailure> {
    let default_control = SshOperationControl::default();
    let control = options.control.unwrap_or(&default_control);
    let operation = options.operation;
    let cancelled = || SshFailure::Cancelled {
        message: ssh_cancelled_message(target, operation),
    };
    control.check_cancelled().map_err(|_| cancelled())?;
    let arguments = match options.args {
        Some(arguments) => arguments,
        None => ssh_arguments(target)?,
    };
    let timeout_ms = options.timeout_ms.unwrap_or(SSH_TIMEOUT_MS);
    let mut child = spawn_ssh(target, command, arguments, operation)?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let mut stdout_bytes = Vec::new();
    let mut stderr_bytes = Vec::new();

    let wait = async {
        let write = async move {
            match options.upload {
                Some(upload) => upload.write(&mut stdin, control).await,
                None => Ok(()),
            }
        };
        let (status, _, _, write_result) = tokio::join!(
            child.wait(),
            stdout.read_to_end(&mut stdout_bytes),
            stderr.read_to_end(&mut stderr_bytes),
            write,
        );
        (status, write_result)
    };

    let status = tokio::select! {
        biased;
        () = control.cancelled() => None,
        status = tokio::time::timeout(Duration::from_millis(timeout_ms), wait) => Some(status),
    };
    drop((stdout, stderr));
    let Some(status) = status.filter(|_| control.check_cancelled().is_ok()) else {
        let _ = terminate_child(&mut child).await;
        return Err(cancelled());
    };
    match status {
        Err(_) => {
            tokio::spawn(async move {
                let _ = terminate_child(&mut child).await;
            });
            Err(SshError {
                message: ssh_timeout_message(target, operation, timeout_ms),
                exit_code: None,
                stderr: String::new(),
            }
            .into())
        }
        Ok((status, write)) => {
            let code = status.ok().and_then(|status| status.code());
            if code == Some(0) {
                if write.is_err() {
                    return Err(SshFailure::Other(ssh_operation_message(
                        target,
                        operation,
                        "SSH stopped accepting input before the transfer finished.",
                    )));
                }
                return Ok(String::from_utf8_lossy(&stdout_bytes).into_owned());
            }
            Err(ssh_exit_failure(
                target,
                operation,
                code,
                &String::from_utf8_lossy(&stderr_bytes),
            ))
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "ssh 子进程需保留参数、stdio 与取消语义"
)]
fn spawn_ssh(
    target: &SshTarget,
    command: &str,
    arguments: Vec<String>,
    operation: SshOperation,
) -> Result<Child, SshFailure> {
    let mut process = Command::new(target.ssh.as_deref().unwrap_or("ssh"));
    process.args(&arguments);
    if !command.is_empty() {
        process.arg(command);
    }
    process
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    process.spawn().map_err(|error| {
        let message = ssh_spawn_message(target, operation, &error);
        if crate::remote::spawn_error_is_asynchronous(&error) {
            SshError {
                message,
                exit_code: None,
                stderr: String::new(),
            }
            .into()
        } else {
            SshFailure::Other(message)
        }
    })
}
