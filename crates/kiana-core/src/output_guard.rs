//! Process-wide stdout routing for CLI protocol modes.
//!
//! On Unix, takeover redirects descriptor 1 to stderr. Protocol records use the
//! saved descriptor through a single FIFO writer. On other platforms, the
//! application and TUI output hooks route ordinary output to stderr.
//!
//! The writer bounds both pending records and bytes. A failed delivery stops the
//! protocol stream and reports the first failure through the fallible APIs. Call
//! [`try_flush_raw_stdout`] before exiting to detect pending delivery failures.

use std::io::{self, Write};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

#[cfg(not(unix))]
#[path = "output_guard/fallback.rs"]
mod platform;
#[cfg(unix)]
#[path = "output_guard/unix.rs"]
mod platform;

const MAX_QUEUED_RECORDS: usize = 256;
const MAX_PENDING_BYTES: usize = 32 * 1024 * 1024;
const OUTPUT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct State {
    redirect: Option<platform::Redirect>,
    pending_bytes: usize,
    failure: Option<Arc<io::Error>>,
}

impl State {
    fn status(&self) -> io::Result<()> {
        match &self.failure {
            Some(error) => Err(copy_error(error)),
            None => Ok(()),
        }
    }

    fn record_failure(&mut self, error: io::Error) -> Option<Arc<io::Error>> {
        if self.failure.is_some() {
            return None;
        }
        let error = Arc::new(error);
        self.failure = Some(Arc::clone(&error));
        Some(error)
    }
}

struct Output {
    state: Mutex<State>,
    progress: watch::Sender<()>,
}

static OUTPUT: LazyLock<Output> = LazyLock::new(|| Output {
    state: Mutex::new(State::default()),
    progress: watch::channel(()).0,
});

fn state() -> MutexGuard<'static, State> {
    OUTPUT
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn copy_error(error: &Arc<io::Error>) -> io::Error {
    match error.raw_os_error() {
        Some(code) => io::Error::from_raw_os_error(code),
        None => io::Error::new(error.kind(), Arc::clone(error)),
    }
}

struct Job {
    destination: platform::Destination,
    text: String,
}

static WRITER: LazyLock<Result<SyncSender<Job>, Arc<io::Error>>> = LazyLock::new(|| {
    let (sender, receiver) = mpsc::sync_channel(MAX_QUEUED_RECORDS);
    std::thread::Builder::new()
        .name("kiana-raw-stdout".into())
        .spawn(move || writer_loop(receiver))
        .map_err(Arc::new)?;
    Ok(sender)
});

fn report_progress(failure: Option<Arc<io::Error>>) {
    OUTPUT.progress.send_replace(());
    if let Some(error) = failure {
        tracing::error!(%error, "Raw stdout failed");
    }
}

fn writer_loop(receiver: Receiver<Job>) {
    if let Err(error) = platform::prepare_writer() {
        let failure = state().record_failure(error);
        report_progress(failure);
        return;
    }
    while let Ok(job) = receiver.recv() {
        let byte_count = job.text.len();
        let status = state().status();
        let result = status.and_then(|()| job.destination.write(job.text.as_bytes()));
        let failure = {
            let mut state = state();
            state.pending_bytes -= byte_count;
            result.err().and_then(|error| state.record_failure(error))
        };
        report_progress(failure);
    }
}

fn send_write(state: &State, text: &str) -> io::Result<()> {
    if text.len() > MAX_PENDING_BYTES - state.pending_bytes {
        return Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "raw stdout pending byte limit reached",
        ));
    }
    let sender = WRITER.as_ref().map_err(copy_error)?;
    let destination = platform::Destination::capture(state.redirect.as_ref())?;
    let job = Job {
        destination,
        text: text.to_owned(),
    };
    sender.try_send(job).map_err(|error| match error {
        TrySendError::Full(_) => {
            io::Error::new(io::ErrorKind::WouldBlock, "raw stdout write queue is full")
        }
        TrySendError::Disconnected(_) => io::Error::new(
            io::ErrorKind::BrokenPipe,
            "raw stdout writer is unavailable",
        ),
    })
}

fn enqueue(text: &str, raw: bool) -> io::Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    let mut routing = state();
    if !raw && routing.redirect.is_some() {
        drop(routing);
        return write_stderr(text.as_bytes());
    }
    routing.status()?;
    match send_write(&routing, text) {
        Ok(()) => {
            routing.pending_bytes += text.len();
            Ok(())
        }
        Err(error) => {
            let failure = routing.record_failure(error);
            let status = routing.status();
            drop(routing);
            report_progress(failure);
            status
        }
    }
}

fn write_stderr(bytes: &[u8]) -> io::Result<()> {
    let mut stderr = io::stderr().lock();
    stderr.write_all(bytes)?;
    stderr.flush()
}

/// Take over ordinary stdout. On Unix a failed redirection disables protocol
/// writes and closes fd 1 when stderr cannot be substituted.
pub fn try_take_over_stdout() -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    let mut routing = state();
    if routing.redirect.is_none() {
        match platform::Redirect::take_over() {
            Ok(redirect) => routing.redirect = Some(redirect),
            Err(error) => {
                let failure = routing.record_failure(error);
                let status = routing.status();
                drop(routing);
                drop(stdout);
                report_progress(failure);
                return status;
            }
        }
        // Flush any buffered ordinary text to stderr after switching descriptors.
        drop(routing);
        if cfg!(unix) {
            let _ = stdout.flush();
        }
    }
    Ok(())
}

/// Take over ordinary stdout, reporting a redirection failure via tracing.
pub fn take_over_stdout() {
    let _ = try_take_over_stdout();
}

/// Restore ordinary stdout. Protocol jobs already queued keep their destination.
pub fn try_restore_stdout() -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    if !is_stdout_taken_over() {
        return Ok(());
    }
    platform::flush_ordinary_stdout(&mut stdout)?;
    let mut routing = state();
    if let Some(redirect) = &routing.redirect {
        redirect.restore()?;
    }
    routing.redirect = None;
    Ok(())
}

/// Restore ordinary stdout, reporting any failure via tracing.
pub fn restore_stdout() {
    if let Err(error) = try_restore_stdout() {
        tracing::error!(%error, "Failed to restore stdout");
    }
}

/// stdout 写入钩子：接管时写 stderr，未接管时写真实 stdout。
///
/// 接管是运行时替换输出目标：接管期间**所有**经此钩子的写入（包括 `ProcessTerminal` 的
/// TUI 字节）都进 stderr。Rust 的 `println!` 无法被替换，但 `ProcessTerminal::new()` 的
/// 输出可以经过这里（`kiana-core` 的 output-guard 在接管时安装、恢复时移除）；
/// `with_output()` 的实例（测试/嵌入）不经过钩子。
pub type StdoutWriteHook = fn(&[u8]);

static STDOUT_WRITE_HOOK: Mutex<Option<StdoutWriteHook>> = Mutex::new(None);

/// 安装/移除 `ProcessTerminal::new` 的 stdout 写入钩子（`None` 表示直接写 fd 1）。
///
/// 钩子存放在进程级静态变量（`Mutex`）里，最后一次调用生效；`kiana-core` 的 output-guard
/// 在接管 stdout 时安装、恢复时移除。钩子收到原始字节并负责同步写出；钩子存在时
/// `StdoutWriter` 的 `flush` 是空操作。互斥锁中毒时取回内部值继续，不会因此 panic。
pub fn set_stdout_write_hook(hook: Option<StdoutWriteHook>) {
    *STDOUT_WRITE_HOOK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = hook;
}

#[doc(hidden)]
pub fn stdout_write_hook() -> Option<StdoutWriteHook> {
    *STDOUT_WRITE_HOOK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Write bytes for the TUI stdout hook using the ordinary output route.
pub fn write_tui_stdout_bytes(bytes: &[u8]) {
    if is_stdout_taken_over() {
        let _ = write_stderr(bytes);
    } else {
        let mut stdout = io::stdout().lock();
        let _ = stdout.write_all(bytes).and_then(|()| stdout.flush());
    }
}

/// Whether normal stdout is currently redirected.
pub fn is_stdout_taken_over() -> bool {
    state().redirect.is_some()
}

/// Write ordinary output to stderr during takeover, or queue it on stdout otherwise.
pub fn write_stdout(text: &str) {
    let _ = enqueue(text, false);
}

/// Report the first terminal error of the protocol stream, if any.
pub fn raw_stdout_status() -> io::Result<()> {
    state().status()
}

/// Queue a UTF-8 protocol record without waiting for I/O. A full queue or byte
/// budget fails the stream so callers cannot silently continue after a lost record.
pub fn try_write_raw_stdout(text: &str) -> io::Result<()> {
    enqueue(text, true)
}

/// Queue a protocol record. Use [`raw_stdout_status`] to check for delivery errors.
pub fn write_raw_stdout(text: &str) {
    let _ = try_write_raw_stdout(text);
}

/// Wait for all pending records, including records appended while waiting.
/// A deadline or cancellation ends this wait without cancelling the shared writer.
pub async fn wait_for_raw_stdout_backpressure_with_timeout(
    timeout: Duration,
    cancel: &CancellationToken,
) -> io::Result<()> {
    let mut progress = OUTPUT.progress.subscribe();
    let drained = async {
        loop {
            {
                let state = state();
                state.status()?;
                if state.pending_bytes == 0 {
                    return Ok(());
                }
            }
            // The progress sender is process-global and never closes.
            let _ = progress.changed().await;
        }
    };
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(io::Error::new(
            io::ErrorKind::Interrupted, "raw stdout wait was cancelled"
        )),
        result = tokio::time::timeout(timeout, drained) => result.map_err(|_| {
            io::Error::new(io::ErrorKind::TimedOut, "raw stdout did not drain in time")
        })?,
    }
}

/// Wait for pending protocol records using the default deadline.
pub async fn try_flush_raw_stdout() -> io::Result<()> {
    wait_for_raw_stdout_backpressure_with_timeout(OUTPUT_TIMEOUT, &CancellationToken::new()).await
}

/// Wait for pending protocol records and report failures via tracing.
pub async fn wait_for_raw_stdout_backpressure() {
    if let Err(error) = try_flush_raw_stdout().await
        && raw_stdout_status().is_ok()
    {
        tracing::error!(%error, "Failed to drain raw stdout");
    }
}

/// Flush pending protocol records and report failures via tracing.
pub async fn flush_raw_stdout() {
    wait_for_raw_stdout_backpressure().await;
}
