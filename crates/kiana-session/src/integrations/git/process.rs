//! 子进程环境、输出上限、超时和取消处理。

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use super::GitError;

pub const GIT_OUTPUT_LIMIT_BYTES: usize = 8 * 1024 * 1024;
pub const DEFAULT_GIT_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) const SCRUBBED_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_COMMON_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_LITERAL_PATHSPECS",
    "GIT_GLOB_PATHSPECS",
    "GIT_NOGLOB_PATHSPECS",
    "GIT_ICASE_PATHSPECS",
];

pub(crate) const FIXED_ENV: &[(&str, &str)] = &[
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_ASKPASS", "true"),
    ("GIT_EDITOR", "true"),
    ("SSH_ASKPASS", "false"),
    ("GIT_PAGER", "cat"),
    ("LC_ALL", "C"),
    ("LC_MESSAGES", "C"),
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitOutput {
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub truncated: bool,
}

impl GitOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }

    pub(crate) fn checked(self) -> Result<Self, GitError> {
        if self.success() {
            Ok(self)
        } else {
            Err(GitError::CommandFailed {
                exit_code: self.exit_code,
                stderr: String::from_utf8_lossy(&self.stderr).trim().to_owned(),
            })
        }
    }
}

/// 流式读取 git stdout 时的分块接收器。
/// 满足 `FnMut(&[u8]) -> Result<(), GitError> + Send` 的闭包自动实现它。
pub trait GitStreamSink: Send {
    /// 收到一段 stdout 字节；返回错误会中止命令并清理子进程。
    fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), GitError>;
}

impl<F> GitStreamSink for F
where
    F: FnMut(&[u8]) -> Result<(), GitError> + Send,
{
    fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), GitError> {
        self(chunk)
    }
}

#[allow(clippy::double_must_use)]
#[async_trait]
pub trait GitRunner: Send + Sync {
    /// 分别限制 stdout 和 stderr 保留的字节数。
    async fn run(
        &self,
        cwd: &Path,
        args: &[&str],
        max_bytes: usize,
        cancel: &CancellationToken,
    ) -> Result<GitOutput, GitError>;

    /// 边读边把 stdout 分块交给 `sink`，不把完整输出攒进内存。
    /// 默认实现退回有界 `run`；`SystemGitRunner` 覆写为流式读取，不受单次捕获上限约束。
    async fn run_stream(
        &self,
        cwd: &Path,
        args: &[&str],
        sink: &mut dyn GitStreamSink,
        cancel: &CancellationToken,
    ) -> Result<(), GitError> {
        if cancel.is_cancelled() {
            return Err(GitError::Cancelled);
        }
        let output = self
            .run(cwd, args, GIT_OUTPUT_LIMIT_BYTES, cancel)
            .await?
            .checked()?;
        if output.truncated {
            return Err(GitError::OutputTruncated("stdout"));
        }
        sink.write_chunk(&output.stdout)
    }
}

#[derive(Debug, Clone)]
pub struct SystemGitRunner {
    program: OsString,
    index: Option<std::path::PathBuf>,
    timeout: Duration,
    local_history: bool,
}

impl Default for SystemGitRunner {
    fn default() -> Self {
        Self::with_program("git")
    }
}

impl SystemGitRunner {
    pub fn with_program(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
            index: None,
            timeout: DEFAULT_GIT_TIMEOUT,
            local_history: false,
        }
    }

    /// Use an isolated index for candidate snapshots. Never inherit it from
    /// the caller's environment.
    pub(crate) fn with_index(mut self, path: std::path::PathBuf) -> Self {
        self.index = Some(path);
        self
    }

    /// History summaries must never trigger a network fetch in a partial
    /// clone or consult replacement refs instead of the named commit.
    pub(crate) fn local_history() -> Self {
        Self {
            local_history: true,
            ..Self::default()
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "git 集成子进程需保留 program、参数与环境语义"
    )]
    fn command(&self, cwd: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(&self.program);
        command
            .current_dir(cwd)
            .args(args)
            .envs(FIXED_ENV.iter().copied())
            .stdin(Stdio::null())
            .kill_on_drop(true);
        for name in SCRUBBED_ENV {
            command.env_remove(name);
        }
        if self.local_history {
            command
                .env("GIT_NO_LAZY_FETCH", "1")
                .env("GIT_NO_REPLACE_OBJECTS", "1")
                .env("GIT_ALLOW_PROTOCOL", "")
                .env_remove("GIT_EXTERNAL_DIFF");
        }
        if let Some(index) = &self.index {
            command.env("GIT_INDEX_FILE", index);
        }
        #[cfg(unix)]
        command.process_group(0);
        command
    }
}

#[async_trait]
impl GitRunner for SystemGitRunner {
    async fn run(
        &self,
        cwd: &Path,
        args: &[&str],
        max_bytes: usize,
        cancel: &CancellationToken,
    ) -> Result<GitOutput, GitError> {
        if cancel.is_cancelled() {
            return Err(GitError::Cancelled);
        }

        let mut command = self.command(cwd, args);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().map_err(GitError::Spawn)?;
        let mut group = ProcessGroupGuard(child.id());
        let stdout = child.stdout.take().expect("stdout was configured as piped");
        let stderr = child.stderr.take().expect("stderr was configured as piped");
        let limit = max_bytes.min(GIT_OUTPUT_LIMIT_BYTES);
        let capture = async {
            let ((stdout, stdout_truncated), (stderr, stderr_truncated)) =
                tokio::try_join!(read_capped(stdout, limit), read_capped(stderr, limit))?;
            // 保留组长 PID 至管道读完，超时或取消时仍可结束持有管道的后代进程。
            group.0 = None;
            let exit_code = child.wait().await?.code();
            Ok(GitOutput {
                exit_code,
                stdout,
                stderr,
                truncated: stdout_truncated || stderr_truncated,
            })
        };

        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(GitError::Cancelled),
            result = tokio::time::timeout(self.timeout, capture) => {
                result.unwrap_or(Err(GitError::TimedOut))
            }
        };
        if result.is_err() {
            drop(group);
            let _ = child.kill().await;
        }
        result
    }

    async fn run_stream(
        &self,
        cwd: &Path,
        args: &[&str],
        sink: &mut dyn GitStreamSink,
        cancel: &CancellationToken,
    ) -> Result<(), GitError> {
        if cancel.is_cancelled() {
            return Err(GitError::Cancelled);
        }

        let mut command = self.command(cwd, args);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().map_err(GitError::Spawn)?;
        let mut group = ProcessGroupGuard(child.id());
        let mut stdout = child.stdout.take().expect("stdout was configured as piped");
        let stderr = child.stderr.take().expect("stderr was configured as piped");
        let capture = async {
            let drain_stdout = async {
                let mut buffer = [0; 8192];
                loop {
                    let count = stdout.read(&mut buffer).await?;
                    if count == 0 {
                        break;
                    }
                    sink.write_chunk(&buffer[..count])?;
                }
                Ok::<(), GitError>(())
            };
            let drain_stderr = async {
                read_capped(stderr, GIT_OUTPUT_LIMIT_BYTES)
                    .await
                    .map_err(GitError::from)
            };
            let ((), (stderr, stderr_truncated)) = tokio::try_join!(drain_stdout, drain_stderr)?;
            // 保留组长 PID 至管道读完，超时或取消时仍可结束持有管道的后代进程。
            group.0 = None;
            let exit_code = child.wait().await?.code();
            Ok(GitOutput {
                exit_code,
                stdout: Vec::new(),
                stderr,
                truncated: stderr_truncated,
            })
        };

        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(GitError::Cancelled),
            result = tokio::time::timeout(self.timeout, capture) => {
                result.unwrap_or(Err(GitError::TimedOut))
            }
        };
        if result.is_err() {
            drop(group);
            let _ = child.kill().await;
        }
        let output = result?.checked()?;
        if output.truncated {
            return Err(GitError::OutputTruncated("stderr"));
        }
        Ok(())
    }
}

async fn read_capped(
    mut reader: impl AsyncRead + Unpin,
    limit: usize,
) -> io::Result<(Vec<u8>, bool)> {
    let mut buffer = [0; 8192];
    let mut output = Vec::new();
    let mut truncated = false;
    loop {
        let count = reader.read(&mut buffer).await?;
        if count == 0 {
            return Ok((output, truncated));
        }
        let keep = count.min(limit - output.len());
        output.extend_from_slice(&buffer[..keep]);
        truncated |= keep < count;
    }
}

struct ProcessGroupGuard(Option<u32>);

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self
            .0
            .and_then(|pid| i32::try_from(pid).ok())
            .filter(|pid| *pid > 1)
        {
            // SAFETY: 组号来自刚启动的子进程，killpg 不读取调用方内存。
            unsafe {
                libc::killpg(pid, libc::SIGKILL);
            }
        }
    }
}
