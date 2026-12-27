//! Lifecycle state and termination of the supervised Kiana child process.

use std::collections::VecDeque;
use std::future::Future;
use std::io;
use std::panic::AssertUnwindSafe;
use std::process::ExitStatus;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Child;
use tokio::sync::{oneshot, watch};
use tokio::task::{JoinError, JoinHandle};
use tokio::time::{sleep, timeout};

use super::{ControlResult, PIPE_DRAIN_TIMEOUT, Routes};
use crate::{CancellationToken, SdkError, StderrLineCallback};

pub(super) struct ChildExit {
    status: ExitStatus,
    shutdown_escalated: bool,
}

pub(crate) enum StdoutFailure {
    Fatal(SdkError),
    Tail(SdkError),
}

pub(crate) type StdoutResult = Result<(), StdoutFailure>;

pub(super) struct PipeReaders {
    pub(super) stdout: JoinHandle<StdoutResult>,
    pub(super) stderr: JoinHandle<io::Result<()>>,
    pub(super) stderr_tail: Arc<Mutex<StderrTail>>,
    pub(super) stop: CancellationToken,
}

pub(super) async fn supervise(
    reaper: impl Future<Output = io::Result<ChildExit>>,
    mut readers: PipeReaders,
    routes: Arc<Mutex<Routes>>,
    reaped: CancellationToken,
    kill: CancellationToken,
    exit: watch::Sender<Option<ControlResult>>,
) {
    let (status, stdout) = wait_for_child(reaper, &mut readers.stdout, &routes, &kill).await;
    reaped.cancel();

    let drain = async {
        let stdout = async {
            match stdout {
                Some(output) => output,
                None => stdout_output(readers.stdout.await),
            }
        };
        tokio::join!(stdout, readers.stderr)
    };
    tokio::pin!(drain);
    let (stdout, stderr) = match timeout(PIPE_DRAIN_TIMEOUT, &mut drain).await {
        Ok(output) => output,
        Err(_) => {
            readers.stop.cancel();
            drain.await
        }
    };

    let (outcome, pending) = {
        let mut routes = crate::lock_unpoisoned(&routes);
        let outcome = child_outcome(status, stdout, stderr, &readers.stderr_tail, &routes);
        let pending = routes.finish(
            outcome
                .as_ref()
                .err()
                .map_or(SdkError::Closed, SdkError::duplicate),
        );
        (outcome, pending)
    };
    exit.send_replace(Some(outcome));
    if let Some(pending) = pending {
        pending.deliver().await;
    }
}

pub(super) async fn reap(
    mut child: Child,
    shutdown: oneshot::Receiver<(Duration, Duration)>,
    force_kill: CancellationToken,
    stalled: CancellationToken,
    stalled_termination: Duration,
) -> io::Result<ChildExit> {
    // 只有此任务拥有 Child，因此所有路径都在这里 wait 并回收进程。
    let mut shutdown_escalated = false;
    let status = 'wait: {
        let timeouts = tokio::select! {
            biased;
            status = child.wait() => break 'wait status,
            _ = force_kill.cancelled() => None,
            _ = stalled.cancelled() => Some((Duration::ZERO, stalled_termination)),
            requested = shutdown => requested.ok(),
        };
        if let Some((graceful, termination)) = timeouts {
            let terminate_now = tokio::select! {
                biased;
                status = child.wait() => break 'wait status,
                _ = force_kill.cancelled() => false,
                _ = stalled.cancelled() => true,
                _ = sleep(graceful) => true,
            };
            if terminate_now {
                shutdown_escalated = terminate(&mut child);
                tokio::select! {
                    biased;
                    status = child.wait() => break 'wait status,
                    _ = force_kill.cancelled() => {},
                    _ = sleep(termination) => {},
                }
            }
        }
        shutdown_escalated |= child.start_kill().is_ok();
        child.wait().await
    };
    status.map(|status| ChildExit {
        status,
        shutdown_escalated,
    })
}

#[cfg(unix)]
fn terminate(child: &mut Child) -> bool {
    child
        .id()
        .and_then(|pid| i32::try_from(pid).ok())
        .filter(|pid| *pid > 1)
        .is_some_and(|pid| {
            // SAFETY: pid 来自本任务独占且尚未回收的子进程。kill 不访问内存。
            unsafe { libc::kill(pid, libc::SIGTERM) == 0 }
        })
}

#[cfg(not(unix))]
fn terminate(child: &mut Child) -> bool {
    child.start_kill().is_ok()
}

async fn wait_for_child(
    reaper: impl Future<Output = io::Result<ChildExit>>,
    stdout: &mut JoinHandle<StdoutResult>,
    routes: &Mutex<Routes>,
    kill: &CancellationToken,
) -> (io::Result<ChildExit>, Option<StdoutResult>) {
    tokio::pin!(reaper);
    let output = tokio::select! {
        biased;
        status = &mut reaper => return (status, None),
        output = stdout => stdout_output(output),
    };

    let error = match &output {
        Err(StdoutFailure::Fatal(error)) => error.duplicate(),
        _ => {
            // 正常 EOF 可能先于 wait 就绪。若进程仍存活，则不能再等待任何协议回复。
            if let Ok(status) = timeout(PIPE_DRAIN_TIMEOUT, &mut reaper).await {
                return (status, Some(output));
            }
            match &output {
                Err(StdoutFailure::Tail(error)) => error.duplicate(),
                _ => SdkError::Protocol("Kiana stdout closed before the child exited".into()),
            }
        }
    };
    let pending = crate::lock_unpoisoned(routes).finish(error);
    kill.cancel();
    if let Some(pending) = pending {
        pending.deliver().await;
    }
    (reaper.await, Some(output))
}

fn stdout_output(output: Result<StdoutResult, JoinError>) -> StdoutResult {
    output.unwrap_or_else(|error| {
        Err(StdoutFailure::Fatal(SdkError::Protocol(format!(
            "Kiana stdout task failed: {error}"
        ))))
    })
}

fn child_outcome(
    status: io::Result<ChildExit>,
    stdout: StdoutResult,
    stderr: Result<io::Result<()>, JoinError>,
    stderr_tail: &Mutex<StderrTail>,
    routes: &Routes,
) -> ControlResult {
    if let Some(error) = &routes.terminal {
        return Err(error.duplicate());
    }
    let ChildExit {
        status,
        shutdown_escalated,
    } = status?;
    let tail_error = match stdout {
        Ok(()) => None,
        Err(StdoutFailure::Tail(error)) => Some(error),
        Err(StdoutFailure::Fatal(error)) => return Err(error),
    };
    let read_result =
        stderr.map_err(|error| SdkError::Protocol(format!("Kiana stderr task failed: {error}")))?;
    read_result.map_err(|error| {
        SdkError::Io(io::Error::new(
            error.kind(),
            format!("reading Kiana stderr: {error}"),
        ))
    })?;

    let code = status.code();
    let expected_failed_turn =
        code == Some(1) && routes.end_session_acknowledged && routes.last_result_failed;
    // Windows 强制终止会以 1 报告，Unix 的 SIGTERM 处理函数也可以自行退出。
    if shutdown_escalated || (!status.success() && !expected_failed_turn) {
        let stderr = crate::lock_unpoisoned(stderr_tail).snapshot();
        return Err(SdkError::from_exit(code, stderr));
    }
    tail_error.map_or(Ok(()), Err)
}

pub(crate) struct StderrTail {
    bytes: VecDeque<u8>,
    truncated: bool,
}

impl StderrTail {
    const LIMIT: usize = 64 * 1024;

    pub(crate) fn new() -> Self {
        Self {
            bytes: VecDeque::with_capacity(Self::LIMIT),
            truncated: false,
        }
    }

    pub(crate) fn append(&mut self, bytes: &[u8]) {
        let skip = bytes.len().saturating_sub(Self::LIMIT);
        let bytes = &bytes[skip..];
        let discard = self.bytes.len().saturating_sub(Self::LIMIT - bytes.len());
        self.truncated |= skip != 0 || discard != 0;
        self.bytes.drain(..discard);
        self.bytes.extend(bytes);
    }

    pub(crate) fn snapshot(&mut self) -> String {
        let prefix = if self.truncated {
            "[stderr truncated]\n"
        } else {
            ""
        };
        let text = String::from_utf8_lossy(self.bytes.make_contiguous());
        format!("{prefix}{text}")
    }
}

pub(super) async fn read_stderr(
    mut stderr: impl AsyncRead + Unpin,
    tail: Arc<Mutex<StderrTail>>,
    on_line: Option<StderrLineCallback>,
    stop: CancellationToken,
) -> io::Result<()> {
    let mut chunk = [0; 8192];
    let mut line_output = on_line.map(|callback| (StderrTail::new(), callback));
    loop {
        let read = tokio::select! {
            _ = stop.cancelled() => break,
            result = stderr.read(&mut chunk) => result?,
        };
        if read == 0 {
            break;
        }
        let slice = &chunk[..read];
        crate::lock_unpoisoned(&tail).append(slice);
        if let Some((buffer, callback)) = &mut line_output {
            emit_stderr_lines(buffer, slice, callback);
        }
    }
    if let Some((mut buffer, callback)) = line_output
        && !buffer.bytes.is_empty()
    {
        emit_stderr_line(&mut buffer, &callback);
    }
    Ok(())
}

fn emit_stderr_lines(buffer: &mut StderrTail, chunk: &[u8], callback: &StderrLineCallback) {
    for segment in chunk.split_inclusive(|&byte| byte == b'\n') {
        let line_end = segment.strip_suffix(b"\n");
        buffer.append(line_end.unwrap_or(segment));
        if line_end.is_some() {
            emit_stderr_line(buffer, callback);
        }
    }
}

fn emit_stderr_line(buffer: &mut StderrTail, callback: &StderrLineCallback) {
    let text = String::from_utf8_lossy(buffer.bytes.make_contiguous());
    let line = text.trim_end_matches('\r');
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| callback(line)));
    buffer.bytes.clear();
    buffer.truncated = false;
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    #[cfg(windows)]
    use std::os::windows::process::ExitStatusExt;

    use super::*;

    #[test]
    fn oversized_stderr_chunks_keep_only_the_tail() {
        let mut stderr = StderrTail::new();
        let mut chunk = vec![b'x'; StderrTail::LIMIT * 2];
        chunk.extend_from_slice(b"end");
        stderr.append(b"previous output");
        stderr.append(&chunk);
        assert_eq!(stderr.bytes.len(), StderrTail::LIMIT);
        assert_eq!(
            stderr.snapshot(),
            format!(
                "[stderr truncated]\n{}end",
                "x".repeat(StderrTail::LIMIT - 3)
            )
        );
    }

    #[test]
    fn oversized_stderr_line_keeps_its_end_and_the_next_line() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let captured = lines.clone();
        let callback: StderrLineCallback = Arc::new(move |line| {
            crate::lock_unpoisoned(&captured).push(line.to_owned());
        });
        let mut buffer = StderrTail::new();
        emit_stderr_lines(&mut buffer, &vec![b'x'; StderrTail::LIMIT * 2], &callback);
        assert_eq!(buffer.bytes.len(), StderrTail::LIMIT);
        emit_stderr_lines(&mut buffer, b"tail\r\nnext\r\npartial", &callback);
        assert_eq!(
            *crate::lock_unpoisoned(&lines),
            [
                format!("{}tail", "x".repeat(StderrTail::LIMIT - b"tail\r".len())),
                "next".to_owned(),
            ]
        );
        assert_eq!(buffer.snapshot(), "partial");
    }

    #[test]
    #[cfg(any(unix, windows))]
    fn escalated_shutdown_cannot_accept_a_normally_encoded_exit_code() {
        let routes = Routes {
            last_result_failed: true,
            end_session_acknowledged: true,
            ..Routes::default()
        };
        for code in [0, 1] {
            #[cfg(unix)]
            let status = ExitStatus::from_raw(code << 8);
            #[cfg(windows)]
            let status = ExitStatus::from_raw(u32::try_from(code).unwrap());
            let outcome = |shutdown_escalated| {
                child_outcome(
                    Ok(ChildExit {
                        status,
                        shutdown_escalated,
                    }),
                    Ok(()),
                    Ok(Ok(())),
                    &Mutex::new(StderrTail::new()),
                    &routes,
                )
            };

            assert!(outcome(false).is_ok());
            assert!(
                matches!(outcome(true), Err(SdkError::Exit { code: Some(actual), .. })
                if actual == code)
            );
        }
    }
}
