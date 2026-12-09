use std::future::pending;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::SshFailure;

/// The current stage of SSH initialization.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum SshProgressStage {
    ProbingPlatform,
    ProbingWindows,
    DetectingWindowsShell,
    CheckingDaemon,
    UploadingDaemon,
    StartingDaemon,
    Ready,
}

/// Progress within one stage of an SSH operation.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct SshProgress {
    pub stage: SshProgressStage,
    /// Daemon bytes written to the SSH process during this upload.
    pub transferred_bytes: u64,
    /// Daemon size during upload. Other stages have no byte total.
    pub total_bytes: Option<u64>,
}

/// Runs synchronously when progress changes. Callbacks should return promptly.
pub type SshProgressCallback = Arc<dyn Fn(SshProgress) + Send + Sync>;

/// Optional controls for SSH probing, deployment, and connection startup.
#[derive(Clone, Default)]
pub struct SshOperationControl {
    pub on_progress: Option<SshProgressCallback>,
    /// Cancel this startup and subsequent attempts that reuse this token.
    /// Callers can forward process interrupts such as `Ctrl-C` by cancelling it.
    /// Once a daemon is ready, use [`crate::remote::Connection::close`] to close it.
    pub cancellation: Option<CancellationToken>,
}

impl SshOperationControl {
    pub(in crate::remote) fn emit(
        &self,
        stage: SshProgressStage,
        transferred_bytes: u64,
        total_bytes: Option<u64>,
    ) {
        if let Some(callback) = &self.on_progress {
            callback(SshProgress {
                stage,
                transferred_bytes,
                total_bytes,
            });
        }
    }

    pub(in crate::remote) fn check_cancelled(&self) -> Result<(), SshFailure> {
        if self
            .cancellation
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
        {
            return Err(SshFailure::Cancelled {
                message: "SSH initialization was cancelled.".to_owned(),
            });
        }
        Ok(())
    }

    pub(in crate::remote) async fn cancelled(&self) {
        match &self.cancellation {
            Some(cancellation) => cancellation.cancelled().await,
            None => pending().await,
        }
    }
}
