use super::control::EXIT_DRAIN;
use super::{Message, Signal};
use crate::{
    errors::{Failure, diagnostic_value},
    sys,
};
use serde_json::{Value, json};
#[cfg(unix)]
use std::fs::File;
use std::io;
#[cfg(unix)]
use std::process::Child;
use std::process::ExitStatus;
use std::sync::Condvar;
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

type ProcessExit = (Instant, Result<ExitStatus, String>);

#[derive(Clone, Default)]
pub(crate) struct ProcessStatus(Arc<Mutex<Option<ProcessExit>>>);

impl ProcessStatus {
    pub(crate) fn get(&self) -> Option<ProcessExit> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn drain_expired(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() >= EXIT_DRAIN)
    }

    fn report(&self, status: io::Result<ExitStatus>) {
        let result = (Instant::now(), status.map_err(|error| error.to_string()));
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(result);
    }
}

/// Admission and shutdown share a lock, so every successfully spawned process is
/// registered before shutdown can enumerate it.
#[derive(Clone, Default)]
pub struct Groups(Arc<Mutex<Registry>>);

#[derive(Default)]
struct Registry {
    shutdown_deadline: Option<Instant>,
    active: Vec<Arc<ProcessGroup>>,
}

pub(super) struct ProcessGroup {
    request: (u32, &'static str),
    pid: u32,
    started: Instant,
    #[cfg(unix)]
    terminal: Option<Arc<File>>,
    #[cfg(windows)]
    job: sys::Job,
    state: Mutex<GroupState>,
    release: Condvar,
}

#[derive(Default)]
struct GroupState {
    terminated: bool,
    released: bool,
    reaped: bool,
    kill_at: Option<Instant>,
}

pub(crate) struct ProcessChild {
    pid: u32,
    #[cfg(unix)]
    child: Child,
    #[cfg(unix)]
    terminal: Option<Arc<File>>,
    #[cfg(windows)]
    job: sys::Job,
    #[cfg(windows)]
    wait: Box<dyn FnOnce() -> io::Result<ExitStatus> + Send>,
}

impl ProcessChild {
    #[cfg(unix)]
    pub(crate) fn unix(child: Child) -> Self {
        Self {
            pid: child.id(),
            child,
            terminal: None,
        }
    }

    #[cfg(unix)]
    pub(crate) fn unix_terminal(child: Child, terminal: Arc<File>) -> Self {
        Self {
            terminal: Some(terminal),
            ..Self::unix(child)
        }
    }

    #[cfg(windows)]
    pub(crate) fn windows(
        pid: u32,
        job: sys::Job,
        wait: impl FnOnce() -> io::Result<ExitStatus> + Send + 'static,
    ) -> Self {
        Self {
            pid,
            job,
            wait: Box::new(wait),
        }
    }
}

impl Groups {
    /// Close admission and report the active count once, before terminating the groups.
    pub fn shutdown(&self, grace: Duration, on_start: impl FnOnce(usize)) {
        let (groups, first, deadline) = {
            let mut registry = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let first = registry.shutdown_deadline.is_none();
            let deadline = *registry
                .shutdown_deadline
                .get_or_insert_with(|| Instant::now() + grace);
            (registry.active.clone(), first, deadline)
        };
        if first {
            on_start(groups.len());
        }
        for group in &groups {
            group.begin_termination(deadline);
        }
        while Instant::now() < deadline && !self.is_empty() {
            thread::sleep(Duration::from_millis(10));
        }
        for group in &groups {
            let mut state = group.state();
            let _ = group.terminate(&mut state);
            // An idle Bash session has no request worker to release the leader after shutdown.
            state.released = true;
            group.release.notify_one();
        }
    }

    pub fn status(&self) -> Value {
        let registry = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Value::Array(
            registry
                .active
                .iter()
                .map(|group| {
                    let (id, kind) = group.request;
                    json!({
                        "id": id,
                        "kind": kind,
                        "pid": group.pid,
                        "elapsedMs": group.started.elapsed().as_millis() as u64,
                    })
                })
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .is_empty()
    }

    pub(crate) fn start<T>(
        &self,
        request: (u32, &'static str),
        sender: &SyncSender<Message>,
        program: &str,
        cwd: &str,
        spawn: impl FnOnce() -> io::Result<(T, ProcessChild)>,
    ) -> Result<(T, RunningGroup, ProcessStatus), Failure> {
        let mut registry = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if registry.shutdown_deadline.is_some() {
            return Err(Failure::new("aborted", "daemon is shutting down"));
        }

        // Reserve the only reaper before spawning. If spawning fails, the handoff
        // closes and the waiter can exit without cleanup.
        let (handoff, startup) = mpsc::sync_channel(1);
        let status = ProcessStatus::default();
        let exit = status.clone();
        let registry_ref = self.clone();
        let wake = sender.clone();
        thread::Builder::new()
            .spawn(move || {
                if let Ok((group, wait)) = startup.recv() {
                    wait_for_exit(&registry_ref, group, wait, exit, wake);
                }
            })
            .map_err(|error| {
                Failure::new(
                    spawn_error_code(&error),
                    format!(
                        "Could not start the wait worker for {} in {}. {error}. Check the remote host's thread and process limits before retrying.",
                        diagnostic_value(program),
                        diagnostic_value(cwd),
                    ),
                )
            })?;

        let (io, process) = spawn().map_err(|error| {
            let code = spawn_error_code(&error);
            let next = if code == "ENOTSUP" {
                "Check whether the remote host supports this operation."
            } else {
                "Check the executable path or PATH on the remote host, and make sure the program and cwd are accessible."
            };
            Failure::new(
                code,
                format!(
                    "Could not start {} in {}. {error}. {next}",
                    diagnostic_value(program),
                    diagnostic_value(cwd),
                ),
            )
        })?;
        let pid = process.pid;
        let group = Arc::new(ProcessGroup {
            request,
            pid,
            started: Instant::now(),
            #[cfg(unix)]
            terminal: process.terminal,
            #[cfg(windows)]
            job: process.job,
            state: Mutex::new(GroupState::default()),
            release: Condvar::new(),
        });
        registry.active.push(group.clone());
        #[cfg(unix)]
        let wait = process.child;
        #[cfg(windows)]
        let wait = process.wait;
        // The waiter cannot leave before it receives this child.
        assert!(handoff.send((group.clone(), wait)).is_ok());
        Ok((io, RunningGroup { pid, group }, status))
    }

    fn remove(&self, group: &Arc<ProcessGroup>) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .retain(|registered| !Arc::ptr_eq(registered, group));
    }
}

fn spawn_error_code(error: &io::Error) -> &'static str {
    if error.kind() == io::ErrorKind::Unsupported {
        "ENOTSUP"
    } else {
        "spawn_error"
    }
}

impl ProcessGroup {
    fn state(&self) -> std::sync::MutexGuard<'_, GroupState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn terminate(&self, state: &mut GroupState) -> io::Result<()> {
        if state.terminated || state.reaped {
            return Ok(());
        }
        state.terminated = true;
        state.kill_at = None;
        self.release.notify_one();
        self.send_signal(Signal::Kill)
    }

    fn send_signal(&self, signal: Signal) -> io::Result<()> {
        #[cfg(unix)]
        return sys::signal_tree(self.pid, signal, self.terminal.as_deref());
        #[cfg(windows)]
        match signal {
            Signal::Kill => self.job.terminate(),
            Signal::Interrupt | Signal::Terminate => self.job.interrupt_console(self.pid),
        }
    }

    pub(super) fn signal(&self, signal: Signal) -> io::Result<()> {
        let mut state = self.state();
        if state.reaped {
            return Err(sys::synthetic("ESRCH"));
        }
        if matches!(signal, Signal::Kill) {
            self.terminate(&mut state)
        } else if state.terminated {
            Err(sys::synthetic("ESRCH"))
        } else {
            self.send_signal(signal)
        }
    }

    fn begin_termination(&self, deadline: Instant) {
        let mut state = self.state();
        if state.reaped || state.terminated {
            return;
        }
        if deadline <= Instant::now() {
            let _ = self.terminate(&mut state);
        } else {
            if state.kill_at.is_none() {
                let _ = self.send_signal(Signal::Terminate);
            }
            state.kill_at = Some(
                state
                    .kill_at
                    .map_or(deadline, |earlier| earlier.min(deadline)),
            );
            self.release.notify_one();
        }
    }

    pub(super) fn kill(&self) {
        let _ = self.terminate(&mut self.state());
    }
}

pub(crate) struct RunningGroup {
    // Windows exec needs this field only for PTY's started event.
    pub(crate) pid: u32,
    group: Arc<ProcessGroup>,
}

impl RunningGroup {
    pub(super) fn weak(&self) -> Weak<ProcessGroup> {
        Arc::downgrade(&self.group)
    }

    pub(crate) fn signal(&self, signal: Signal) -> io::Result<()> {
        self.group.signal(signal)
    }

    pub(crate) fn begin_termination(&self, grace: Duration) {
        self.group.begin_termination(Instant::now() + grace);
    }

    pub(super) fn kill_deadline(&self) -> Option<Instant> {
        self.group.state().kill_at
    }

    pub(crate) fn kill(&self) {
        self.group.kill();
    }

    pub(crate) fn finish(&self) {
        let mut state = self.group.state();
        #[cfg(windows)]
        if state.kill_at.is_none() {
            let _ = self.group.terminate(&mut state);
        }
        state.released = true;
        self.group.release.notify_one();
    }
}

impl Drop for RunningGroup {
    fn drop(&mut self) {
        let mut state = self.group.state();
        if !state.released {
            let _ = self.group.terminate(&mut state);
            state.released = true;
            self.group.release.notify_one();
        }
    }
}

#[cfg(unix)]
type Wait = Child;
#[cfg(windows)]
type Wait = Box<dyn FnOnce() -> io::Result<ExitStatus> + Send>;

fn wait_for_exit(
    registry: &Groups,
    group: Arc<ProcessGroup>,
    wait: Wait,
    exit: ProcessStatus,
    wake: SyncSender<Message>,
) {
    #[cfg(unix)]
    let status = sys::observe_exit(group.pid);
    #[cfg(windows)]
    let status = wait();
    #[cfg(unix)]
    if let Err(error) = &status {
        let mut state = group.state();
        if error.raw_os_error() == Some(libc::ECHILD) {
            state.reaped = true;
        } else {
            let _ = group.terminate(&mut state);
        }
    }
    // Exit is reported independently of busy stdout/stderr queues. A full
    // queue already wakes the consumer, so the notification may be coalesced.
    exit.report(status);
    let _ = wake.try_send(Message::Wake);

    let mut state = group
        .release
        .wait_while(group.state(), |state| !state.released)
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Keep the leader's PID reserved through grace, even if the leader exits while other
    // group members are still running their signal handlers.
    while let Some(deadline) = state.kill_at {
        let now = Instant::now();
        if now >= deadline {
            let _ = group.terminate(&mut state);
            break;
        }
        (state, _) = group
            .release
            .wait_timeout(state, deadline - now)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
    }
    #[cfg(unix)]
    if !state.reaped {
        // The process exited but retains its PID until draining completes.
        // Reaping and every signal to this identity share this same lock.
        let _ = { wait }.wait();
    }
    state.reaped = true;
    drop(state);
    registry.remove(&group);
}
