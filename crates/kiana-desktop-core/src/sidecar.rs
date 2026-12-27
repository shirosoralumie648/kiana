//! Configuration, lifecycle state, and credentials for the locally supervised HTTP host.

use std::{path::PathBuf, time::Duration};

mod http;
mod process_group;
mod stderr;

pub use http::{DaemonEndpoint, HttpSidecarSupervisor};
pub use stderr::STDERR_TAIL_BYTES;

const TOKEN_ENV: &str = "KIANA_HOST_TOKEN";
const RESTART_BACKOFF: [Duration; 4] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
];

/// Lifecycle state of the supervised local host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidecarState {
    /// 监督已启动，正在等待宿主进程的就绪帧。
    Starting,
    /// 已收到并验证就绪帧，端点可用。
    Ready,
    /// 就绪后宿主进程退出。
    Degraded,
    /// 启动失败，正在按退避等待重启。
    Restarting,
    /// 连续失败用尽重试预算，不再重启。
    Failed,
    /// 监督已停止。
    Stopped,
}

/// A startup, readiness, or shutdown failure observed by the sidecar supervisor.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SidecarFailure {
    /// 无法启动宿主进程或挂接进程组。
    #[error("Could not start host process")]
    Spawn,
    /// 宿主进程已退出（或就绪通道关闭）。
    #[error("Host process exited")]
    Exited,
    /// 在 `startup_timeout` 内没有收到就绪帧。
    #[error("Host startup timed out")]
    StartupTimeout,
    /// 读取宿主就绪输出时发生 I/O 错误。
    #[error("Could not read host readiness output")]
    ReadinessIo,
    /// 就绪帧不是合法 JSON，或字段不符合约定。
    #[error("Host returned an invalid readiness frame")]
    InvalidReadiness,
    /// 就绪帧的协议版本或协议 schema 与当前不匹配。
    #[error("Host readiness protocol version differs")]
    ProtocolVersion,
    /// 启动过程被取消。
    #[error("Host startup cancelled")]
    Cancelled,
}

/// Executable and launch settings for the desktop's local HTTP host.
#[derive(Clone)]
pub struct SidecarConfig {
    /// 宿主可执行文件路径。
    pub binary: PathBuf,
    /// 宿主进程的工作目录。
    pub cwd: Option<PathBuf>,
    /// 等待宿主就绪的最长时间。
    pub startup_timeout: Duration,
    /// 请求关闭后等待宿主退出的时间。
    pub shutdown_grace: Duration,
    /// Delays before restarting after consecutive transient failures.
    pub restart_backoff: [Duration; 4],
    /// How long the host must stay ready before restoring its retry budget.
    pub stable_ready_after: Duration,
    /// 诊断输出里需要抹掉的字符串（如 token）。
    pub diagnostic_secrets: Vec<String>,
    /// Opt in to the separate, project-scoped local terminal approval channel.
    pub terminal_approvals: bool,
    /// Apply the trusted project's resolved runtime environment to the host process.
    pub project_environment: bool,
}

impl SidecarConfig {
    /// Uses the supplied host executable with the default launch and timeout settings.
    pub fn new(binary: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
            cwd: None,
            startup_timeout: Duration::from_secs(45),
            shutdown_grace: Duration::from_secs(5),
            restart_backoff: RESTART_BACKOFF,
            stable_ready_after: Duration::from_secs(15),
            diagnostic_secrets: vec![],
            terminal_approvals: false,
            project_environment: false,
        }
    }
}

/// Current sidecar state and the most recent observed failure, if present.
#[derive(Clone, Debug, PartialEq)]
pub struct SidecarStatus {
    /// 当前生命周期状态。
    pub state: SidecarState,
    /// 当前重启尝试序号。
    pub attempt: usize,
    /// 最近一次观察到的失败；没有失败时为 `None`。
    pub failure: Option<SidecarFailure>,
}

/// Generates a 256-bit bearer credential for the local host and encodes it in hexadecimal.
pub fn generate_host_token() -> Result<String, getrandom::Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)?;
    Ok(hex::encode(bytes))
}
