//! Stdio subprocess cleanup and bounded pipe draining.

use std::future::{Future, poll_fn};
use std::sync::Arc;
use std::time::Duration;
#[cfg(unix)]
use std::{
    collections::HashMap,
    io,
    sync::{Mutex, Once, OnceLock},
};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Child;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until, timeout};

use super::{DEFAULT_CLOSE_TIMEOUT_MS, Inner, STDIN_CLOSE_GRACE_MS};
use crate::MAX_TIMER_DELAY_MS;
use crate::auth_provider::McpTransportError;

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

#[cfg(unix)]
const SIGTERM: i32 = libc::SIGTERM;
#[cfg(unix)]
const SIGKILL: i32 = libc::SIGKILL;
#[cfg(not(unix))]
const SIGTERM: i32 = 15;
#[cfg(not(unix))]
const SIGKILL: i32 = 9;

#[cfg(unix)]
struct Group {
    owner: usize,
    present: bool,
}

#[cfg(unix)]
fn live_process_groups() -> &'static Mutex<HashMap<i32, Group>> {
    static LIVE: OnceLock<Mutex<HashMap<i32, Group>>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(unix)]
extern "C" fn kill_live_process_groups_at_exit() {
    if let Ok(groups) = live_process_groups().lock() {
        for (&pgid, group) in groups.iter() {
            if group.present {
                kill_process_tree(pgid, SIGTERM);
            }
        }
    }
}

pub(super) fn register_process_group(inner: &Inner, pid: Option<u32>) -> Option<i32> {
    #[cfg(unix)]
    {
        let pgid = i32::try_from(pid?).ok().filter(|pgid| *pgid > 1)?;
        static INSTALLED: Once = Once::new();
        INSTALLED.call_once(|| {
            // SAFETY: The callback takes no arguments and does not unwind.
            unsafe { libc::atexit(kill_live_process_groups_at_exit) };
        });
        live_process_groups()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                pgid,
                Group {
                    owner: group_owner(inner),
                    present: true,
                },
            );
        Some(pgid)
    }
    #[cfg(not(unix))]
    {
        let _ = (inner, pid);
        None
    }
}

#[cfg(unix)]
fn group_owner(inner: &Inner) -> usize {
    std::ptr::from_ref(inner).addr()
}

#[cfg(unix)]
fn kill_process_tree(pgid: i32, signal: i32) {
    // SAFETY: Registration accepts only positive process group IDs greater than one.
    // The direct child can already have been reaped. Signal only the process group.
    unsafe { libc::killpg(pgid, signal) };
}

#[cfg(not(unix))]
#[expect(
    clippy::disallowed_methods,
    reason = "非 Unix 平台用 taskkill 结束进程树，需保留参数与忽略失败语义"
)]
fn kill_process_tree(pid: u32, _signal: i32) {
    use std::process::{Command, Stdio};
    if pid <= 1 {
        return;
    }
    let _ = Command::new("taskkill")
        .arg("/pid")
        .arg(pid.to_string())
        .args(["/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn signal_process_tree(inner: &Inner, signal: i32) {
    let state = inner.lock();
    #[cfg(unix)]
    if let Some(pgid) = state.process_group_id {
        let groups = live_process_groups()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if groups
            .get(&pgid)
            .is_some_and(|group| group.owner == group_owner(inner) && group.present)
        {
            kill_process_tree(pgid, signal);
        }
    }
    #[cfg(not(unix))]
    if let Some(pid) = state.pid {
        kill_process_tree(pid, signal);
    }
}

/// Keep the group registered while handling the close event, including if a listener unwinds.
pub(super) struct ChildClose<'a>(pub(super) &'a Inner);

impl Drop for ChildClose<'_> {
    fn drop(&mut self) {
        let inner = self.0;
        let mut state = inner.lock();
        #[cfg(unix)]
        if let Some(pgid) = state.process_group_id {
            let mut groups = live_process_groups()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(group) = groups.get(&pgid)
                && group.owner == group_owner(inner)
            {
                // Descendants may have closed or never inherited the pipes.
                if group.present {
                    kill_process_tree(pgid, SIGKILL);
                }
                groups.remove(&pgid);
            }
        }
        state.process_group_id = None;
        state.close_pending = false;
        inner.child_closed.send_replace(true);
    }
}

pub(super) async fn monitor_child(inner: Arc<Inner>, mut child: Child) {
    let mut stdout = child
        .stdout
        .take()
        .map(|pipe| tokio::spawn(read_output(Arc::clone(&inner), pipe, Inner::handle_stdout)));
    let mut stderr = child
        .stderr
        .take()
        .map(|pipe| tokio::spawn(read_output(Arc::clone(&inner), pipe, Inner::handle_stderr)));
    let wait_result = poll_fn(|cx| {
        let mut state = inner.lock();
        #[cfg(unix)]
        let mut groups = live_process_groups()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let result = std::pin::pin!(child.wait()).poll(cx);
        if result.is_ready() {
            state.pid = None;
            state.close_pending = true;
            #[cfg(unix)]
            if let Some(pgid) = state.process_group_id
                && let Some(group) = groups.get_mut(&pgid)
                && group.owner == group_owner(&inner)
            {
                // SAFETY: Signal zero only checks whether the registered group still exists.
                if unsafe { libc::killpg(pgid, 0) } == -1
                    && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
                {
                    group.present = false;
                }
            }
        }
        result
    })
    .await;
    inner.end_stdin();
    match wait_result {
        Ok(status) => {
            let mut state = inner.lock();
            state.exit_code = status.code();
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt as _;
                state.exit_signal = status.signal();
            }
        }
        Err(error) if !inner.is_closed() => {
            let _ = inner
                .events
                .emit_error(&McpTransportError::new(error.to_string()));
        }
        Err(_) => {}
    }
    drain_output(&inner, &mut stdout, &mut stderr).await;
    signal_process_tree(&inner, SIGKILL);
    inner.handle_child_close();
}

async fn read_output(
    inner: Arc<Inner>,
    mut pipe: impl AsyncRead + Unpin,
    handle: fn(&Inner, &[u8]),
) {
    // Keep stdout/stderr callback chunks at most as large as a libuv read.
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = tokio::select! {
            biased;
            () = inner.stop_output.cancelled() => break,
            read = pipe.read(&mut buffer) => read,
        };
        match read {
            Ok(0) => break,
            Ok(read) => handle(&inner, &buffer[..read]),
            Err(error) => {
                let _ = inner
                    .events
                    .emit_error(&McpTransportError::new(error.to_string()));
                break;
            }
        }
    }
}

async fn drain_output(
    inner: &Inner,
    stdout: &mut Option<JoinHandle<()>>,
    stderr: &mut Option<JoinHandle<()>>,
) {
    async fn wait(task: &mut Option<JoinHandle<()>>) {
        if let Some(task) = task {
            let _ = task.await;
        }
    }
    if timeout(SHUTDOWN_TIMEOUT, async {
        tokio::join!(wait(stdout), wait(stderr));
    })
    .await
    .is_err()
    {
        inner.stop_output.cancel();
        for task in stdout.iter().chain(stderr.iter()) {
            task.abort();
        }
    }
}

pub(super) async fn close_child(inner: Arc<Inner>) {
    let mut child_closed = inner.child_closed.subscribe();
    let close_timeout_ms = inner
        .options
        .close_timeout_ms
        .unwrap_or(DEFAULT_CLOSE_TIMEOUT_MS);
    let grace = STDIN_CLOSE_GRACE_MS.min(close_timeout_ms);
    let start = Instant::now();
    let term_deadline = start + Duration::from_millis(grace.max(1));
    let kill_delay = grace
        .saturating_add(close_timeout_ms)
        .clamp(1, MAX_TIMER_DELAY_MS);
    let kill_deadline = start + Duration::from_millis(kill_delay);
    inner.end_stdin();

    let escalate = async {
        sleep_until(term_deadline).await;
        signal_process_tree(&inner, SIGTERM);
        sleep_until(kill_deadline).await;
        signal_process_tree(&inner, SIGKILL);
        sleep_until(kill_deadline + SHUTDOWN_TIMEOUT).await;
    };
    tokio::select! {
        biased;
        _ = child_closed.wait_for(|closed| *closed) => {},
        () = escalate => inner.stop_output.cancel(),
    }
    signal_process_tree(&inner, SIGKILL);
}
