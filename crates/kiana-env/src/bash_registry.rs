//! Protocol-owned Bash processes. Each shell permits one active command and ordered input.

use crate::dispatch::{field, number};
use crate::errors::{Failure, check_working_directory};
use crate::exec::{
    Control, DEFAULT_TERMINATION_GRACE, Groups, PROCESS_POLL, ProcessStatus, RunningGroup,
    grace_period,
};
use crate::frame::{EVENT, Frame};
use crate::output::Output;
use crate::pty::{BashInput, BashTerminal, PtyRequest, Terminals};
use crate::sys;
use kiana_env::bash_session::{BashConfig, BashSession, BashSessionError};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const MAX_SESSIONS: usize = 16;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct BashSessions {
    registry: Mutex<Registry>,
    next: AtomicU64,
}

#[derive(Default)]
struct Registry {
    sessions: HashMap<u64, Arc<Session>>,
    opening: usize,
}

struct Opening<'a> {
    registry: &'a Mutex<Registry>,
    committed: bool,
}

impl Opening<'_> {
    fn commit(mut self, id: u64, session: Session) {
        let mut registry = lock(self.registry);
        registry.sessions.insert(id, Arc::new(session));
        registry.opening -= 1;
        self.committed = true;
    }
}

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        if !self.committed {
            lock(self.registry).opening -= 1;
        }
    }
}

struct Session {
    // Drop the group before shutting down PTY IO, including during startup failures.
    group: RunningGroup,
    status: ProcessStatus,
    shell: Mutex<BashSession<BashTerminal>>,
    input: Arc<BashInput>,
    state: Mutex<State>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    Starting,
    Running,
    Interrupt,
    Closed,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl BashSessions {
    pub(super) fn open(
        &self,
        id: u32,
        json: &Value,
        groups: &Groups,
        terminals: &Terminals,
        control: &Control,
    ) -> Result<Value, Failure> {
        let cwd = field(json, "cwd")?;
        check_working_directory(cwd)?;
        let configured = optional_string(json, "shellPath")?;
        let program = sys::shell_config(configured)?.program;
        if configured.is_none() && program == "sh" {
            return Err(Failure::new(
                "shell_unavailable",
                "The remote host has no Bash executable. Install Bash or pass shellPath.",
            ));
        }
        let source = optional_string(json, "startupSource")?;
        if control.is_cancelled() {
            return Err(Failure::new("aborted", "Bash session opening was aborted"));
        }
        let opening = self.reserve()?;
        let config = BashConfig::new(&program);
        let mut env = json["env"].as_object().cloned().unwrap_or_default();
        for (name, value) in config.environment() {
            env.insert(name.to_owned(), json!(value));
        }
        let init = source.map(|path| startup_script(path, &config));
        let request = PtyRequest::from_json(&json!({
            "cwd": cwd,
            "argv": config.argv(),
            "env": env,
            "inheritEnv": json["inheritEnv"],
            "cols": 80,
            "rows": 24,
        }))?;
        let (transport, group, status) =
            BashTerminal::spawn(id, request, program, groups, terminals)?;
        let pid = group.pid;
        let input = transport.input.clone();
        let mut shell =
            BashSession::attach(config, transport, STARTUP_TIMEOUT).map_err(bash_failure)?;
        if let Some(script) = init {
            shell.start(&script).map_err(bash_failure)?;
            let exit_code = shell
                .wait_streaming(STARTUP_TIMEOUT, |_| {})
                .map_err(bash_failure)?;
            if exit_code != 0 {
                return Err(
                    Failure::new("bash_startup", "The Bash startupSource script failed")
                        .extra(json!({ "exitCode": exit_code })),
                );
            }
        }
        if control.is_cancelled() {
            return Err(Failure::new("aborted", "Bash session opening was aborted"));
        }
        let session_id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        opening.commit(
            session_id,
            Session {
                group,
                status,
                shell: Mutex::new(shell),
                input,
                state: Mutex::new(State::Idle),
            },
        );
        Ok(json!({ "sessionId": session_id, "pid": pid }))
    }

    fn reserve(&self) -> Result<Opening<'_>, Failure> {
        let mut registry = lock(&self.registry);
        registry
            .sessions
            .retain(|_, session| session.status.get().is_none());
        if registry.sessions.len() + registry.opening >= MAX_SESSIONS {
            return Err(session_limit());
        }
        registry.opening += 1;
        Ok(Opening {
            registry: &self.registry,
            committed: false,
        })
    }

    fn get(&self, id: u64) -> Result<Arc<Session>, Failure> {
        lock(&self.registry)
            .sessions
            .get(&id)
            .cloned()
            .ok_or_else(session_closed)
    }

    pub(super) fn exec(
        &self,
        id: u32,
        json: &Value,
        output: &Output,
        control: &Control,
    ) -> Result<Value, Failure> {
        let session_id = number(json, "sessionId")?;
        let session = self.get(session_id)?;
        let grace = grace_period(json)?.unwrap_or(DEFAULT_TERMINATION_GRACE);
        let timeout = crate::pty::timeout(json)?;
        let script = field(json, "command")?;
        let result = session.exec(id, script, output, control, timeout, grace);
        if *lock(&session.state) == State::Closed {
            lock(&self.registry).sessions.remove(&session_id);
        }
        result
    }

    pub(super) fn write(&self, json: &Value, payload: &[u8]) -> Result<Value, Failure> {
        let session = self.get(number(json, "sessionId")?)?;
        let state = lock(&session.state);
        match *state {
            State::Closed => return Err(session_closed()),
            State::Running => session.input.write(payload)?,
            _ => {
                return Err(Failure::new(
                    "EBUSY",
                    "The Bash session has no command accepting input",
                ));
            }
        }
        Ok(json!({}))
    }

    pub(super) fn interrupt(&self, json: &Value) -> Result<Value, Failure> {
        let session = self.get(number(json, "sessionId")?)?;
        let mut state = lock(&session.state);
        match *state {
            State::Closed => return Err(session_closed()),
            State::Running | State::Interrupt => *state = State::Interrupt,
            _ => {
                return Err(Failure::new(
                    "EBUSY",
                    "The Bash session has no active command to interrupt",
                ));
            }
        }
        Ok(json!({}))
    }

    pub(super) fn close(&self, json: &Value) -> Result<Value, Failure> {
        let id = number(json, "sessionId")?;
        let grace = grace_period(json)?.unwrap_or(DEFAULT_TERMINATION_GRACE);
        let session = lock(&self.registry)
            .sessions
            .remove(&id)
            .ok_or_else(session_closed)?;
        let prior = {
            let mut state = lock(&session.state);
            std::mem::replace(&mut *state, State::Closed)
        };
        let deadline = Instant::now() + grace;
        // A quiet, idle Bash can run its EXIT trap and reap its own children.
        let exiting = !grace.is_zero()
            && prior == State::Idle
            && session.input.write(b"builtin exit\n").is_ok();
        if !exiting {
            session.group.begin_termination(grace);
        }
        if reported_exit(&session.status, deadline).is_some() {
            session.group.finish();
        } else {
            session.group.kill();
        }
        Ok(json!({}))
    }
}

impl Session {
    fn exec(
        &self,
        id: u32,
        script: &str,
        output: &Output,
        control: &Control,
        timeout: Option<Duration>,
        grace: Duration,
    ) -> Result<Value, Failure> {
        if control.is_cancelled() {
            return Err(command_aborted());
        }
        let mut shell = {
            let mut state = lock(&self.state);
            match *state {
                State::Closed => return Err(session_closed()),
                State::Idle => *state = State::Starting,
                _ => {
                    return Err(Failure::new(
                        "EBUSY",
                        "The Bash session already has an active command",
                    ));
                }
            }
            drop(state);
            lock(&self.shell)
        };
        if let Err(error) = shell.start(script) {
            let usable = matches!(error, BashSessionError::Syntax(_));
            self.set_idle_or_close(usable);
            return Err(bash_failure(error));
        }
        {
            let mut state = lock(&self.state);
            if *state == State::Closed {
                return Err(session_closed());
            }
            *state = State::Running;
        }
        output.control(Frame::new(
            EVENT,
            id,
            json!({ "kind": "started", "pid": self.group.pid }),
        ));
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        let mut forward = |bytes: &[u8]| {
            output.bulk_with_abort(
                Frame::with_payload(EVENT, id, json!({ "kind": "output" }), bytes.to_vec()),
                None,
                || {
                    control.is_cancelled()
                        || deadline.is_some_and(|deadline| Instant::now() >= deadline)
                        || matches!(*lock(&self.state), State::Interrupt | State::Closed)
                },
            );
        };
        let mut interrupt_deadline = None;
        let mut failure = None;
        let (result, usable) = loop {
            let now = Instant::now();
            let state = *lock(&self.state);
            if state == State::Closed {
                break (Err(session_closed()), false);
            }
            if control.killed.load(Ordering::SeqCst) {
                break (Ok(json!({ "exitCode": 137 })), false);
            }
            if deadline.is_some_and(|deadline| now >= deadline) {
                failure = Some(Failure::new(
                    "timeout",
                    "The Bash command exceeded timeoutMs",
                ));
            } else if failure.is_none() && control.aborted.load(Ordering::SeqCst) {
                failure = Some(command_aborted());
            }
            if interrupt_deadline.is_none() && (state == State::Interrupt || failure.is_some()) {
                if let Err(error) = shell.write_input(b"\x03") {
                    break (Err(failure.unwrap_or_else(|| bash_failure(error))), false);
                }
                interrupt_deadline = Some(now + grace);
            }
            if interrupt_deadline.is_some_and(|deadline| now >= deadline) {
                let error = failure.unwrap_or_else(|| {
                    Failure::new(
                        "timeout",
                        "The Bash command did not respond to interruption",
                    )
                });
                break (Err(error), false);
            }

            let wait = interrupt_deadline
                .or(deadline)
                .map_or(PROCESS_POLL, |deadline| {
                    deadline.saturating_duration_since(now).min(PROCESS_POLL)
                });
            match shell.wait_streaming(wait, &mut forward) {
                Ok(code) => {
                    break (
                        failure.map_or_else(|| Ok(json!({ "exitCode": code })), Err),
                        true,
                    );
                }
                Err(BashSessionError::Io(error)) if error.kind() == io::ErrorKind::TimedOut => {}
                Err(error) => {
                    let result = failure.map_or_else(|| self.shell_exit(error), Err);
                    break (result, false);
                }
            }
        };
        self.set_idle_or_close(usable);
        result
    }

    fn shell_exit(&self, error: BashSessionError) -> Result<Value, Failure> {
        // PTY EOF may precede the process waiter publishing the shell's exit status.
        if matches!(&error, BashSessionError::Io(error) if error.kind() == io::ErrorKind::UnexpectedEof)
            && let Some(status) = reported_exit(&self.status, Instant::now() + PROCESS_POLL)
        {
            return Ok(json!({ "exitCode": sys::exit_code(status) }));
        }
        Err(bash_failure(error))
    }

    fn set_idle_or_close(&self, usable: bool) {
        let mut state = lock(&self.state);
        if *state != State::Closed {
            if usable {
                *state = State::Idle;
            } else {
                *state = State::Closed;
                self.group.kill();
            }
        }
    }
}

fn reported_exit(status: &ProcessStatus, deadline: Instant) -> Option<ExitStatus> {
    loop {
        if let Some((_, result)) = status.get() {
            return result.ok();
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

fn optional_string<'a>(json: &'a Value, key: &str) -> Result<Option<&'a str>, Failure> {
    json.get(key).map(|_| field(json, key)).transpose()
}

fn session_closed() -> Failure {
    Failure::new(
        "EBADF",
        "The Bash session has ended or the sessionId is unknown",
    )
}

fn session_limit() -> Failure {
    Failure::new(
        "EBUSY",
        format!("At most {MAX_SESSIONS} Bash sessions may remain open"),
    )
}

fn command_aborted() -> Failure {
    Failure::new("aborted", "The Bash command was aborted")
}

fn bash_failure(error: BashSessionError) -> Failure {
    let message = error.to_string();
    match error {
        BashSessionError::Syntax(error) => {
            Failure::new("bash_syntax", message).extra(json!({ "exitCode": error.exit_code }))
        }
        BashSessionError::State(_) => Failure::new("EINVAL", message),
        BashSessionError::Io(error) if error.kind() == io::ErrorKind::TimedOut => {
            Failure::new("timeout", message)
        }
        BashSessionError::Io(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            session_closed()
        }
        BashSessionError::Io(_) => Failure::new("EIO", message),
    }
}

fn startup_script(path: &str, config: &BashConfig) -> String {
    let quote = |text: &str| format!("'{}'", text.replace('\'', "'\\''"));
    let mut script = format!(
        "builtin source -- {}\n__kiana_startup_status=$?\n",
        quote(path)
    );
    for (key, value) in config.environment() {
        use std::fmt::Write as _;
        writeln!(script, "{key}={}", quote(value)).expect("writing to a String");
    }
    script.push_str("command stty -echo\n(exit \"$__kiana_startup_status\")");
    script
}
