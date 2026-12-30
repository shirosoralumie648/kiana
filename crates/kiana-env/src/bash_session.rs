//! Stateful Bash over a job-controlling PTY. The transport owns the shell's lifecycle.

use std::fmt;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

mod prompt;
mod syntax;

use prompt::{PROMPT_FIELDS, find, find_prompt, render_prompt, strip_marker};

pub use syntax::check_syntax;
use syntax::{encode_script, reject_nul};

type OutputSink<'a> = &'a mut dyn FnMut(&[u8]);

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
const BASH_FLAGS: [&str; 2] = ["--noprofile", "--norc"];
const KILL_STOPPED_JOB: &[u8] =
    br#"if [[ $? -eq $((128 + $(builtin kill -l TSTP))) && -n $(builtin jobs -sp %+) ]]; then
    if [[ $(builtin jobs -p %+) == "$(builtin jobs -p %1 2>/dev/null)" ]]; then
        builtin kill -9 %1
    else
        builtin kill -9 %+
    fi
fi
"#;

/// Launch a fresh interactive shell with this argv and environment before attaching.
pub struct BashConfig {
    bash: String,
    prompt: String,
    continuation: String,
}

impl BashConfig {
    pub fn new(bash: impl Into<String>) -> Self {
        let id = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        let marker = format!("kiana-bash-{}-{id}", std::process::id());
        Self {
            bash: bash.into(),
            prompt: format!(r"\036{marker}-PS1:${{?}}:\#\037"),
            continuation: format!(r"\036{marker}-PS2\037"),
        }
    }

    pub fn argv(&self) -> [&str; 5] {
        [
            &self.bash,
            BASH_FLAGS[0],
            BASH_FLAGS[1],
            "--noediting",
            "-i",
        ]
    }

    pub fn environment(&self) -> [(&str, &str); 5] {
        [
            ("PS0", ""),
            ("PS1", &self.prompt),
            ("PS2", &self.continuation),
            ("PROMPT_COMMAND", ""),
            ("TERM", "dumb"),
        ]
    }
}

pub trait BashTransport {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()>;

    /// Read once, returning zero for EOF and `TimedOut` if there is no data in time.
    fn read(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize>;

    /// Remote transports can override this to run the preflight on the shell host.
    fn check_syntax(&mut self, bash: &str, script: &str) -> Result<(), BashSessionError> {
        check_syntax(bash, script)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct BashSyntaxError {
    pub exit_code: Option<i32>,
    pub diagnostic: String,
}

#[derive(Debug)]
pub enum BashSessionError {
    Io(io::Error),
    Syntax(BashSyntaxError),
    State(&'static str),
}

impl fmt::Display for BashSessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Syntax(error) => write!(f, "Bash syntax error: {}", error.diagnostic),
            Self::State(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for BashSessionError {}

impl From<io::Error> for BashSessionError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct BashOutput {
    pub output: Vec<u8>,
    pub exit_code: u8,
}

/// The next Bash prompt or an application-defined interactive marker.
#[derive(Debug, PartialEq, Eq)]
pub enum BashEvent {
    Prompt(BashOutput),
    Expected(Vec<u8>),
}

/// Keeps assignments, exports, functions and cwd in one Bash process. The prompt variables,
/// prompt expansion and terminal job-control characters are reserved for the protocol.
pub struct BashSession<T> {
    transport: T,
    bash: String,
    prompt: Vec<u8>,
    continuation: Vec<u8>,
    pending: Vec<u8>,
    busy: bool,
    command: u64,
}

impl<T: BashTransport> BashSession<T> {
    pub fn attach(
        config: BashConfig,
        transport: T,
        timeout: Duration,
    ) -> Result<Self, BashSessionError> {
        let mut session = Self {
            transport,
            bash: config.bash,
            prompt: render_prompt(
                config
                    .prompt
                    .split_once("${?}")
                    .expect("BashConfig::new embeds the exit status in PS1")
                    .0,
            ),
            continuation: render_prompt(&config.continuation),
            pending: Vec::new(),
            busy: true,
            command: 0,
        };
        session.wait(timeout)?;
        session.submit(b"command stty -echo\n")?;
        if session.wait(timeout)?.exit_code != 0 {
            return Err(BashSessionError::State(
                "could not disable Bash terminal echo",
            ));
        }
        Ok(session)
    }

    pub fn into_transport(self) -> T {
        self.transport
    }

    /// Validate first, then run the script in the current shell using one Bash command.
    pub fn start(&mut self, script: &str) -> Result<(), BashSessionError> {
        if self.busy {
            return Err(BashSessionError::State(
                "Bash already has an active command",
            ));
        }
        reject_nul(script)?;
        self.transport.check_syntax(&self.bash, script)?;
        self.submit(encode_script(script).as_bytes())
    }

    fn submit(&mut self, bytes: &[u8]) -> Result<(), BashSessionError> {
        self.busy = true;
        Ok(self.transport.write_all(bytes)?)
    }

    pub fn run(&mut self, script: &str, timeout: Duration) -> Result<BashOutput, BashSessionError> {
        self.start(script)?;
        self.wait(timeout)
    }

    pub fn wait(&mut self, timeout: Duration) -> Result<BashOutput, BashSessionError> {
        match self.expect(&[], timeout)? {
            BashEvent::Prompt(output) => Ok(output),
            BashEvent::Expected(_) => unreachable!("no interactive marker was supplied"),
        }
    }

    /// Stream available bytes as they arrive and return the exit status at the next prompt.
    /// A timeout leaves the command active and callers can continue waiting.
    pub fn wait_streaming(
        &mut self,
        timeout: Duration,
        mut output: impl FnMut(&[u8]),
    ) -> Result<u8, BashSessionError> {
        match self.read_until(&[], timeout, Some(&mut output))? {
            BashEvent::Prompt(result) => {
                if !result.output.is_empty() {
                    output(&result.output);
                }
                Ok(result.exit_code)
            }
            BashEvent::Expected(_) => unreachable!("no interactive marker was supplied"),
        }
    }

    /// Wait for raw terminal output or completion. Bytes after a match carry over to the next wait.
    pub fn expect(
        &mut self,
        needle: &[u8],
        timeout: Duration,
    ) -> Result<BashEvent, BashSessionError> {
        self.read_until(needle, timeout, None)
    }

    fn read_until(
        &mut self,
        needle: &[u8],
        timeout: Duration,
        mut output: Option<OutputSink<'_>>,
    ) -> Result<BashEvent, BashSessionError> {
        if !self.busy {
            return Err(BashSessionError::State("Bash has no active command"));
        }
        let deadline = Instant::now().checked_add(timeout).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "Bash timeout is too large")
        })?;
        let overlap = (self.prompt.len() + PROMPT_FIELDS).max(needle.len());
        let mut offset = 0;
        let mut chunk = [0; 8192];
        loop {
            let data = &self.pending[offset..];
            let prompt = find_prompt(data, &self.prompt);
            let expected =
                find(data, needle).filter(|&index| prompt.as_ref().is_none_or(|p| index < p.index));
            if let Some(index) = expected {
                return Ok(BashEvent::Expected(self.take(offset + index, needle.len())));
            }
            if let Some(prompt) = prompt {
                let index = offset + prompt.index;
                // Ctrl-C at an idle prompt redraws it without completing another command.
                if prompt.command <= self.command {
                    self.pending.drain(index..index + prompt.length);
                    continue;
                }
                self.command = prompt.command;
                self.busy = false;
                return Ok(BashEvent::Prompt(BashOutput {
                    output: self.take(index, prompt.length),
                    exit_code: prompt.status,
                }));
            }
            if let Some(output) = &mut output {
                self.stream_pending(output);
                offset = 0;
            } else {
                offset = self.pending.len().saturating_sub(overlap);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(
                    io::Error::new(io::ErrorKind::TimedOut, "waiting for Bash output").into(),
                );
            }
            match self.transport.read(&mut chunk, remaining) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Bash terminal closed",
                    )
                    .into());
                }
                Ok(read) => self.pending.extend_from_slice(&chunk[..read]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn stream_pending(&mut self, output: &mut dyn FnMut(&[u8])) {
        let keep = self
            .pending
            .iter()
            .rposition(|byte| *byte == 0x1e)
            .filter(|&at| {
                let tail = &self.pending[at..];
                (tail.len() < self.continuation.len() && self.continuation.starts_with(tail))
                    || self.prompt.starts_with(tail)
                    || (tail.starts_with(&self.prompt)
                        && tail.len() < self.prompt.len() + PROMPT_FIELDS
                        && !tail.contains(&0x1f))
            });
        let ready = keep.unwrap_or(self.pending.len());
        if ready > 0 {
            let bytes = self.take(ready, 0);
            if !bytes.is_empty() {
                output(&bytes);
            }
        }
    }

    fn take(&mut self, index: usize, length: usize) -> Vec<u8> {
        let rest = self.pending.split_off(index + length);
        let mut output = std::mem::replace(&mut self.pending, rest);
        output.truncate(index);
        strip_marker(output, &self.continuation)
    }

    pub fn write_input(&mut self, bytes: &[u8]) -> Result<(), BashSessionError> {
        if !self.busy {
            return Err(BashSessionError::State("Bash has no active command"));
        }
        Ok(self.transport.write_all(bytes)?)
    }

    /// Send Ctrl-C repeatedly, then stop the foreground job and kill it through Bash job control.
    pub fn interrupt(
        &mut self,
        retries: u8,
        timeout: Duration,
    ) -> Result<BashOutput, BashSessionError> {
        for _ in 0..retries {
            self.write_input(b"\x03")?;
            match self.wait(timeout) {
                Err(BashSessionError::Io(error)) if error.kind() == io::ErrorKind::TimedOut => (),
                result => return result,
            }
        }
        self.write_input(b"\x1a")?;
        let mut stopped = self.wait(timeout)?;
        if stopped.exit_code <= 128 {
            return Ok(stopped);
        }
        // In the usual single-job session the stopped foreground job is %1. If earlier jobs
        // occupy that slot, Bash's current-job pointer identifies the job we just stopped.
        self.submit(KILL_STOPPED_JOB)?;
        let cleanup = self.wait(timeout)?;
        stopped.output.extend(cleanup.output);
        if cleanup.exit_code != 0 {
            return Err(BashSessionError::State(
                "could not kill the stopped Bash job",
            ));
        }
        Ok(stopped)
    }
}

#[cfg(test)]
#[path = "bash_session_tests.rs"]
mod tests;
