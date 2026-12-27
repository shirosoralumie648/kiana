//! 系统钥匙串的整表读写契约与子进程执行边界。

use std::time::Duration;
#[cfg(any(target_os = "linux", target_os = "macos", test))]
use std::{
    io,
    process::{Output, Stdio},
};

use async_trait::async_trait;
#[cfg(any(target_os = "linux", target_os = "macos", test))]
use tokio::{io::AsyncWriteExt, process::Command};

use super::KeyringKey;

pub(super) const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

/// 钥匙串错误及其稳定诊断码。消息中只包含操作信息。
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeyringError {
    #[error("{0}")]
    Unavailable(String),
    #[error("The keychain is locked")]
    Locked,
    #[error("The keyring operation timed out after 5 seconds")]
    Timeout,
    #[error("Keyring verification failed")]
    VerifyFailed,
    #[error("{0}")]
    BackendError(String),
}

impl KeyringError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Unavailable(_) => "keyring_unavailable",
            Self::Locked => "keyring_locked",
            Self::Timeout => "keyring_timeout",
            Self::VerifyFailed => "keyring_verify_failed",
            Self::BackendError(_) => "keyring_backend_error",
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos", test))]
    pub(super) fn exit_failure(output: &Output) -> Self {
        // 子进程可能把敏感内容写入 stderr，错误只报告退出状态。
        Self::Unavailable(format!("Command failed ({})", output.status))
    }
}

/// 同一个键下读写整份单行 JSON。平台特定编码由后端负责。
#[allow(
    clippy::double_must_use,
    reason = "async_trait adds must_use to methods that already return must-use futures"
)]
#[async_trait]
pub trait KeyringBackend: Send + Sync {
    fn name(&self) -> &str;

    fn unavailable_hint(&self) -> &'static str {
        if cfg!(target_os = "macos") {
            "Unlock your macOS keychain or set credentials.store=file."
        } else {
            "Install libsecret (secret-tool) and make a D-Bus session available, or set credentials.store=file."
        }
    }

    /// 只有确认条目缺失时才返回 `Ok(None)`。
    async fn get(&self, key: &KeyringKey) -> Result<Option<String>, KeyringError>;
    async fn set(&self, key: &KeyringKey, payload: &str) -> Result<(), KeyringError>;
    async fn delete(&self, key: &KeyringKey) -> Result<(), KeyringError>;

    /// 缺少凭据条目时，后端仍可用。
    async fn available(&self, key: &KeyringKey) -> bool {
        matches!(
            tokio::time::timeout(COMMAND_TIMEOUT, self.get(key)).await,
            Ok(Ok(_))
        )
    }
}

pub(super) struct UnsupportedKeyring;

#[async_trait]
impl KeyringBackend for UnsupportedKeyring {
    fn name(&self) -> &str {
        "system keyring"
    }

    async fn get(&self, _: &KeyringKey) -> Result<Option<String>, KeyringError> {
        Err(KeyringError::Unavailable("unsupported platform".into()))
    }

    async fn set(&self, _: &KeyringKey, _: &str) -> Result<(), KeyringError> {
        Err(KeyringError::Unavailable("unsupported platform".into()))
    }

    async fn delete(&self, _: &KeyringKey) -> Result<(), KeyringError> {
        Err(KeyringError::Unavailable("unsupported platform".into()))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
#[expect(
    clippy::disallowed_methods,
    reason = "keyring 子进程需保留平台命令行参数、输出解析与超时语义"
)]
pub(super) async fn run_command(
    program: &str,
    args: &[&str],
    input: Option<&str>,
) -> Result<Output, KeyringError> {
    tokio::time::timeout(COMMAND_TIMEOUT, async {
        let mut child = Command::new(program)
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| {
                KeyringError::Unavailable(format!("Could not start command: {error}"))
            })?;
        let stdin = child.stdin.take();
        let (written, output) = tokio::join!(
            async {
                if let Some((mut stdin, payload)) = stdin.zip(input) {
                    stdin.write_all(payload.as_bytes()).await?;
                }
                Ok::<_, io::Error>(())
            },
            child.wait_with_output(),
        );
        let output = output.map_err(|error| {
            KeyringError::BackendError(format!("Could not read command output: {error}"))
        })?;
        // 提前退出可能同时关闭 stdin，优先保留后端的退出状态。
        if output.status.success() {
            written.map_err(|error| {
                KeyringError::BackendError(format!("Could not write command input: {error}"))
            })?;
        }
        Ok(output)
    })
    .await
    .map_err(|_| KeyringError::Timeout)?
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
pub(super) fn payload_from_stdout(output: Output) -> Result<String, KeyringError> {
    String::from_utf8(output.stdout)
        .map_err(|_| KeyringError::BackendError("Keyring payload is not UTF-8".into()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn command_pipes_stdin_and_drains_stdout() {
        // 两侧数据都大于管道容量，串行写入和读取会互相阻塞。
        let payload = "test-secret".repeat(16_384);
        let output = run_command(
            "/bin/sh",
            &["-c", "test \"$#\" -eq 0 && cat"],
            Some(&payload),
        )
        .await
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, payload.as_bytes());
    }

    #[tokio::test]
    async fn command_times_out_after_five_seconds() {
        let start = tokio::time::Instant::now();
        let error = run_command("/bin/sh", &["-c", "exec sleep 30"], None)
            .await
            .unwrap_err();
        assert_eq!(error, KeyringError::Timeout);
        assert!((COMMAND_TIMEOUT..=Duration::from_millis(5500)).contains(&start.elapsed()));
    }
}
