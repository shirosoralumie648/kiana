//! Execution supervision and an out-of-band exit status channel.

#[cfg(unix)]
use std::fs::File;
#[cfg(unix)]
use std::io::{self, Read};
#[cfg(unix)]
use std::os::fd::{AsRawFd, OwnedFd};
#[cfg(unix)]
use std::sync::Mutex;

#[cfg(unix)]
use crate::error::SandboxError;
use crate::execution_policy::ExecutionStatus;

/// The supervisor owns fd 3, and clears it before invoking the command.
/// Explicitly preserve stdin for an asynchronous POSIX shell command.
/// A non-empty `KIANA_RELAY_PARENT` makes a watchdog kill the relay's process
/// group when the Kiana parent dies (including SIGKILL); an empty value marks
/// a background task whose command must outlive the parent.
#[cfg(unix)]
const RELAY_SCRIPT: &str = r#"
exec 9<&0 || exit 125
__kiana_parent=${KIANA_RELAY_PARENT-}
unset KIANA_RELAY_PARENT
if ! command printf 'started %s\n' "$$" >&3; then
  exit 125
fi
relay_pid=$$
__kiana_watchdog() {
  trap '' INT HUP QUIT
  while command kill -0 "$1" 2>/dev/null && command kill -0 "$2" 2>/dev/null; do
    command sleep 0.1
  done
  if ! command kill -0 "$1" 2>/dev/null; then
    command kill -KILL "-$2" 2>/dev/null ||
      { [ -n "${3-}" ] && command kill -KILL "$3" 2>/dev/null; }
  fi
}
case "$__kiana_parent" in
  ''|*[!0-9]*) ;;
  *)
    if command kill -0 "-$relay_pid" 2>/dev/null; then
      ( __kiana_watchdog "$__kiana_parent" "$relay_pid" ) </dev/null >/dev/null 2>&1 3>&- 9<&- &
    else
      __kiana_watchdog_late=1
    fi
    ;;
esac
"$@" <&9 9<&- 3>&- &
child=$!
exec 9<&-
if [ -n "${__kiana_watchdog_late-}" ]; then
  ( __kiana_watchdog "$__kiana_parent" "$relay_pid" "$child" ) </dev/null >/dev/null 2>&1 3>&- 9<&- &
fi
unset __kiana_parent __kiana_watchdog_late relay_pid
forward() { command kill -TERM "$child" 2>/dev/null; }
trap forward TERM INT HUP QUIT
while :; do
  wait "$child"
  code=$?
  if command kill -0 "$child" 2>/dev/null; then
    continue
  fi
  break
done
command printf 'exit %s\n' "$code" >&3 2>/dev/null
exit "$code"
"#;

#[cfg(unix)]
const STATUS_FD: i32 = 3;

#[cfg(unix)]
const MAX_STATUS_BYTES: usize = 128;

/// A child process and its trusted status channel.
pub struct RelayedChild {
    child: tokio::process::Child,
    pub(crate) retry_manager: Option<crate::SandboxManager>,
    #[cfg(target_os = "linux")]
    pub(crate) proxy_log: Option<crate::bwrap::proxy_transport::DenialLog>,
    #[cfg(unix)]
    status: RelayStatus,
    #[cfg(windows)]
    status: crate::windows_relay::WindowsRelay,
}

impl std::fmt::Debug for RelayedChild {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RelayedChild")
            .field("pid", &self.child.id())
            .finish_non_exhaustive()
    }
}

impl RelayedChild {
    #[cfg(unix)]
    pub(crate) fn new(child: tokio::process::Child, status: RelayStatus) -> Self {
        Self {
            child,
            retry_manager: None,
            status,
            #[cfg(target_os = "linux")]
            proxy_log: None,
        }
    }

    #[cfg(windows)]
    pub(crate) fn new(
        child: tokio::process::Child,
        status: crate::windows_relay::WindowsRelay,
    ) -> Self {
        Self {
            child,
            status,
            retry_manager: None,
        }
    }

    /// Child process to wait on and use for standard streams.
    pub fn child_mut(&mut self) -> &mut tokio::process::Child {
        &mut self.child
    }

    /// Process ID used for cancellation.
    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    /// Host-observed proxy denials for this launch. Child stderr cannot write this log.
    pub fn proxy_denials(&self) -> Vec<crate::proxy::ProxyDenial> {
        #[cfg(target_os = "linux")]
        if let Some(log) = &self.proxy_log
            && let Ok(entries) = log.lock()
        {
            return entries.clone();
        }
        Vec::new()
    }

    /// Obtain the outcome after the child has been waited on.
    pub fn outcome(&self) -> ExecutionStatus {
        #[cfg(any(unix, windows))]
        {
            self.status.outcome()
        }
        #[cfg(not(any(unix, windows)))]
        {
            ExecutionStatus::BackendUnavailable {
                reason: "the sandbox relay is unsupported on this platform".to_string(),
            }
        }
    }
}

#[cfg(unix)]
pub(crate) struct RelayStatus {
    input: Mutex<(File, Vec<u8>)>,
}

#[cfg(unix)]
impl RelayStatus {
    pub(crate) fn pipe() -> Result<(Self, OwnedFd), SandboxError> {
        let (reader, writer) = io::pipe().map_err(relay_error)?;
        Self::new_pair(reader.into(), writer.into())
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn landlock_pipe() -> Result<(Self, OwnedFd), SandboxError> {
        // Landlock shares the host PID namespace. Unlike a FIFO, an anonymous
        // Unix socket cannot be re-opened through a procfs fd link. The Landlock
        // seccomp filter also rejects ptrace and pidfd_getfd.
        let (reader, writer) = std::os::unix::net::UnixStream::pair().map_err(relay_error)?;
        // Each endpoint stays in its owning process. Avoid shutdown(2), which
        // can be unavailable inside containers that still permit socketpair(2).
        Self::new_pair(reader.into(), writer.into())
    }

    fn new_pair(reader: OwnedFd, writer: OwnedFd) -> Result<(Self, OwnedFd), SandboxError> {
        let fd = reader.as_raw_fd();
        // SAFETY: reader keeps fd open and F_SETFL accepts an integer flag argument.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } == -1 {
            return Err(relay_error(io::Error::last_os_error()));
        }
        let status = Self {
            input: Mutex::new((reader.into(), Vec::new())),
        };
        Ok((status, writer))
    }

    fn outcome(&self) -> ExecutionStatus {
        let mut guard = self.input.lock().unwrap_or_else(|error| error.into_inner());
        let (reader, bytes) = &mut *guard;
        let remaining = MAX_STATUS_BYTES.saturating_sub(bytes.len());
        let read = reader.take(remaining as u64).read_to_end(bytes);
        if let Err(error) = read {
            // A failed read cannot establish that a command never started.
            return ExecutionStatus::Unconfirmed {
                reason: format!("cannot obtain a complete sandbox relay status: {error}"),
            };
        }
        match std::str::from_utf8(bytes) {
            Ok(contents) if bytes.len() < MAX_STATUS_BYTES => parse_status(contents),
            _ => ExecutionStatus::Unconfirmed {
                reason: "invalid sandbox relay status".to_string(),
            },
        }
    }
}

#[cfg(unix)]
fn relay_error(error: io::Error) -> SandboxError {
    SandboxError::Relay(format!(
        "could not prepare the anonymous status pipe: {error}"
    ))
}

#[cfg(unix)]
pub(crate) fn inherit_writer(fd: i32) -> io::Result<()> {
    // SAFETY: Only the just-forked relay changes the descriptor table. dup2
    // clears CLOEXEC except when source and destination are the same FD.
    let result = unsafe {
        if fd == STATUS_FD {
            libc::fcntl(STATUS_FD, libc::F_SETFD, 0)
        } else {
            libc::dup2(fd, STATUS_FD)
        }
    };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Parse status records from the supervisor's private channel.
pub fn parse_status(contents: &str) -> ExecutionStatus {
    let mut started = false;
    for line in contents
        .split_inclusive('\n')
        .filter_map(|line| line.strip_suffix('\n'))
    {
        if line == "started"
            || line
                .strip_prefix("started ")
                .is_some_and(|pid| pid.parse::<u32>().is_ok())
        {
            started = true;
        } else if started
            && let Some(raw) = line.strip_prefix("exit ")
            && let Ok(code) = raw.parse::<i32>()
        {
            return ExecutionStatus::ConfirmedExit { code, signal: None };
        }
    }
    if started {
        ExecutionStatus::Unconfirmed {
            reason: "the sandbox relay was terminated after the command started".to_string(),
        }
    } else {
        ExecutionStatus::BackendUnavailable {
            reason: "the sandbox relay exited before the command could start".to_string(),
        }
    }
}

#[cfg(unix)]
pub(crate) fn relay_command(program: &str, args: &[String]) -> (&'static str, Vec<String>) {
    let mut relay_args = Vec::with_capacity(args.len() + 4);
    relay_args.push("-c".to_string());
    relay_args.push(RELAY_SCRIPT.to_string());
    relay_args.push("kiana-relay".to_string());
    relay_args.push(program.to_string());
    relay_args.extend_from_slice(args);
    ("/bin/sh", relay_args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_status_matrix() {
        for (contents, code) in [("started\nexit 0\n", 0), ("started\nexit 137\n", 137)] {
            assert_eq!(
                parse_status(contents),
                ExecutionStatus::ConfirmedExit { code, signal: None },
                "{contents:?}"
            );
        }
        for contents in ["started\n", "started\nbogus\n", "started\nexit 13"] {
            assert!(
                matches!(parse_status(contents), ExecutionStatus::Unconfirmed { .. }),
                "{contents:?}"
            );
        }
        for contents in ["", "garbage\n", "exit 0\n"] {
            assert!(
                matches!(
                    parse_status(contents),
                    ExecutionStatus::BackendUnavailable { reason }
                        if reason.contains("before the command could start")
                ),
                "{contents:?}"
            );
        }
    }

    #[test]
    fn confirmed_exit_is_parsed() {
        let status = parse_status("started 42\nexit 7\n");
        assert_eq!(
            status,
            ExecutionStatus::ConfirmedExit {
                code: 7,
                signal: None
            }
        );
    }

    #[test]
    fn signal_like_exit_codes_are_not_guessed_as_signals() {
        // 137 也可能是命令自己 `exit 137`；relay 没有 wait status，不能推断信号。
        let status = parse_status("started 42\nexit 137\n");
        assert_eq!(
            status,
            ExecutionStatus::ConfirmedExit {
                code: 137,
                signal: None
            }
        );
    }

    #[test]
    fn started_without_exit_is_unconfirmed() {
        let status = parse_status("started 42\n");
        assert!(matches!(status, ExecutionStatus::Unconfirmed { .. }));
        assert!(status.user_message().contains("Do not retry automatically"));
    }

    #[test]
    fn missing_markers_mean_the_command_never_started() {
        let status = parse_status("");
        assert!(matches!(status, ExecutionStatus::BackendUnavailable { .. }));
    }

    #[test]
    fn unknown_lines_are_ignored() {
        let status = parse_status("garbage\nstarted 1\nmore garbage\nexit 0\n");
        assert_eq!(status.exit_code(), Some(0));
    }
}
