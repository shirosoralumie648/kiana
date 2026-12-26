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
    Starting,
    Ready,
    Degraded,
    Restarting,
    Failed,
    Stopped,
}

/// A startup, readiness, or shutdown failure observed by the sidecar supervisor.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SidecarFailure {
    #[error("Could not start host process")]
    Spawn,
    #[error("Host process exited")]
    Exited,
    #[error("Host startup timed out")]
    StartupTimeout,
    #[error("Could not read host readiness output")]
    ReadinessIo,
    #[error("Host returned an invalid readiness frame")]
    InvalidReadiness,
    #[error("Host readiness protocol version differs")]
    ProtocolVersion,
    #[error("Host startup cancelled")]
    Cancelled,
}

/// Executable and launch settings for the desktop's local HTTP host.
#[derive(Clone)]
pub struct SidecarConfig {
    pub binary: PathBuf,
    pub cwd: Option<PathBuf>,
    pub startup_timeout: Duration,
    pub shutdown_grace: Duration,
    /// Delays before restarting after consecutive transient failures.
    pub restart_backoff: [Duration; 4],
    /// How long the host must stay ready before restoring its retry budget.
    pub stable_ready_after: Duration,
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
    pub state: SidecarState,
    pub attempt: usize,
    pub failure: Option<SidecarFailure>,
}

/// Generates a 256-bit bearer credential for the local host and encodes it in hexadecimal.
pub fn generate_host_token() -> Result<String, getrandom::Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)?;
    Ok(hex::encode(bytes))
}
