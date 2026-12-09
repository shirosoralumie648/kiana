#[cfg(unix)]
use std::time::Duration;
use std::{io, process::ExitStatus};

use tokio::process::Child;

pub(in crate::remote) async fn terminate_child(child: &mut Child) -> io::Result<ExitStatus> {
    #[cfg(unix)]
    {
        const TERMINATION_GRACE: Duration = Duration::from_secs(2);
        if let Some(pid) = child.id().and_then(|id| i32::try_from(id).ok()) {
            // SAFETY: The child handle has not been reaped, so its PID cannot be reused.
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
        if let Ok(result) = tokio::time::timeout(TERMINATION_GRACE, child.wait()).await {
            return result;
        }
    }
    child.start_kill()?;
    child.wait().await
}
