use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use kiana_core::shell::{
    CommandTransport, ShellConfig, get_shell_env, kill_process_tree, track_detached_child_pid,
    untrack_detached_child_pid,
};
use kiana_sandbox::env_policy::redact_proxy_credentials;
use kiana_sandbox::{ExecutionStatus, RelayedChild, SandboxManager};
use tokio::process::Child;
use tokio::runtime::Handle;

use super::{BashExecOptions, BashOperationError};
use crate::shell_snapshot::{ShellSnapshot, SnapshotCommandRequest};

/// Shell startup policy stays with the call even when the host supplies `BashOperations`.
#[derive(Clone, Copy)]
pub(super) struct ShellInvocation {
    pub(super) project_trusted: bool,
    pub(super) home_from_settings: bool,
    pub(super) sandbox_configured: bool,
}

tokio::task_local! {
    pub(super) static SHELL_INVOCATION: ShellInvocation;
}

pub(super) fn shell_invocation() -> ShellInvocation {
    SHELL_INVOCATION
        .try_with(|context| *context)
        .unwrap_or(ShellInvocation {
            // Direct Rust callers explicitly select local shell operations and have no project context.
            project_trusted: true,
            home_from_settings: false,
            sandbox_configured: false,
        })
}

tokio::task_local! {
    static BACKGROUND_TASK: ();
}

fn background_task() -> bool {
    BACKGROUND_TASK.try_with(|_| ()).is_ok()
}

/// Run a background task whose commands outlive the foreground process.
pub async fn with_background_task<F: std::future::Future>(execution: F) -> F::Output {
    BACKGROUND_TASK.scope((), execution).await
}

/// Keep a foreground command's process group tied to the Kiana process that
/// started it. The shell is a session leader, so killing its process group
/// stops the command and its descendants even when Kiana dies from SIGKILL
/// (macOS has no parent-death signal).
///
/// The watchdog starts inside a command substitution, so it is not a job of the
/// user's shell: a bare `wait` in the command would otherwise never return, and
/// `$!` and `jobs` would show it.
pub(super) fn guard_parent_death(script: &str, sandboxed: bool) -> String {
    if sandboxed || !cfg!(unix) || background_task() {
        return script.to_owned();
    }
    let parent = std::process::id();
    format!(
        "__kiana_parent_pid={parent}\n\
         __kiana_self_pid=$$\n\
         __kiana_watchdog_pid=$( (\n\
           trap '' INT HUP QUIT\n\
           while command kill -0 \"$__kiana_parent_pid\" 2>/dev/null && command kill -0 \"$__kiana_self_pid\" 2>/dev/null; do command sleep 0.1; done\n\
           if ! command kill -0 \"$__kiana_parent_pid\" 2>/dev/null; then command kill -KILL \"-$__kiana_self_pid\" 2>/dev/null; fi\n\
         ) </dev/null >/dev/null 2>&1 & echo $!)\n\
         unset __kiana_parent_pid __kiana_self_pid\n\
         {script}\n\
         __kiana_status=$?\n\
         command kill \"${{__kiana_watchdog_pid-}}\" 2>/dev/null || :\n\
         exit \"$__kiana_status\"\n"
    )
}

/// The sandbox relay runs on the host and can watch the Kiana parent directly.
/// A background task carries an empty marker so the relay and spawner leave its
/// process group alone when Kiana exits.
pub(super) fn apply_relay_parent(
    env: &mut Vec<(OsString, OsString)>,
    sandbox: Option<&SandboxManager>,
) {
    env.retain(|(key, _)| key != OsStr::new("KIANA_RELAY_PARENT"));
    if sandbox.is_none() || !cfg!(unix) {
        return;
    }
    let parent = if background_task() {
        String::new()
    } else {
        std::process::id().to_string()
    };
    env.push((OsString::from("KIANA_RELAY_PARENT"), OsString::from(parent)));
}

/// The sandbox relay also owns the out-of-band command exit status.
pub(crate) enum RunningChild {
    Direct(Child),
    Relayed(RelayedChild),
}

impl RunningChild {
    fn child_mut(&mut self) -> &mut Child {
        match self {
            Self::Direct(child) => child,
            Self::Relayed(relayed) => relayed.child_mut(),
        }
    }

    fn relay_outcome(&self) -> Option<ExecutionStatus> {
        match self {
            Self::Direct(_) => None,
            Self::Relayed(relayed) => Some(relayed.outcome()),
        }
    }
}

pub(crate) struct ChildCleanupGuard {
    child: Option<RunningChild>,
    pid: Option<u32>,
    runtime: Handle,
}

impl ChildCleanupGuard {
    pub(crate) fn new(mut child: RunningChild) -> Self {
        let pid = if background_task() {
            None
        } else {
            child.child_mut().id()
        };
        if let Some(pid) = pid {
            track_detached_child_pid(pid);
        }
        Self {
            child: Some(child),
            pid,
            runtime: Handle::current(),
        }
    }

    pub(crate) fn child_mut(&mut self) -> &mut Child {
        self.child.as_mut().expect("shell child").child_mut()
    }

    pub(super) fn relay_outcome(&self) -> Option<ExecutionStatus> {
        self.child.as_ref().and_then(RunningChild::relay_outcome)
    }

    pub(super) fn kill(&self) {
        if let Some(pid) = self.pid {
            kill_process_tree(pid);
        }
    }

    pub(crate) fn disarm(&mut self) {
        if let Some(pid) = self.pid.take() {
            untrack_detached_child_pid(pid);
        }
    }
}

impl Drop for ChildCleanupGuard {
    fn drop(&mut self) {
        if self.pid.is_none() {
            return;
        }
        self.kill();
        self.disarm();
        if let Some(mut child) = self.child.take()
            && !matches!(child.child_mut().try_wait(), Ok(Some(_)))
        {
            // Tokio's fallback orphan queue is driven by later process activity. Wait
            // explicitly so an idle runtime still reaps the killed process.
            self.runtime.spawn(async move {
                let _ = child.child_mut().wait().await;
            });
        }
    }
}

pub use kiana_sandbox::env_policy::is_sensitive_env_name as is_sensitive_subprocess_env_name;

/// Filter inherited credentials without changing the order of the surviving variables.
pub fn scrub_sensitive_env(env: &mut IndexMap<String, String>) {
    env.retain(|key, value| {
        if let Some(redacted) = redact_proxy_credentials(key, value) {
            *value = redacted;
        }
        !is_sensitive_subprocess_env_name(key)
    });
}

/// Variables supplied explicitly by trusted host configuration can override inherited values.
pub fn scrubbed_shell_env() -> IndexMap<String, String> {
    let mut env = get_shell_env()
        .into_iter()
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect();
    scrub_sensitive_env(&mut env);
    env
}

pub(crate) fn scrub_process_env(
    env: &mut Vec<(OsString, OsString)>,
    scrub_credentials: bool,
    allow_startup_env: bool,
) {
    env.retain_mut(|(key, value)| {
        let key = key.to_string_lossy();
        if let Some(redacted) = redact_proxy_credentials(&key, &value.to_string_lossy()) {
            *value = redacted.into();
        }
        let startup_env = key.eq_ignore_ascii_case("BASH_ENV") || key.eq_ignore_ascii_case("ENV");
        (allow_startup_env || !startup_env)
            && (!scrub_credentials || !is_sensitive_subprocess_env_name(&key))
    });
}

pub(crate) fn bash_home(env: &[(OsString, OsString)]) -> Option<&Path> {
    env.iter()
        .find(|(key, _)| {
            key == OsStr::new("HOME")
                || (cfg!(windows) && key.to_string_lossy().eq_ignore_ascii_case("HOME"))
        })
        .map(|(_, home)| Path::new(home))
}

pub(super) struct ShellStartup {
    pub(super) login: bool,
    pub(super) snapshot_path: Option<PathBuf>,
    pub(super) diagnostics: Vec<String>,
}

pub(super) async fn prepare_shell_startup(
    snapshot: Option<&ShellSnapshot>,
    shell: &ShellConfig,
    cwd: &str,
    env: &[(OsString, OsString)],
    sandboxed: bool,
    options: &BashExecOptions<'_>,
) -> Result<ShellStartup, BashOperationError> {
    let invocation = shell_invocation();
    let startup_restriction = if !invocation.project_trusted {
        Some("the project is untrusted")
    } else if invocation.home_from_settings {
        Some("HOME comes from shell settings")
    } else if bash_home(env).is_some_and(|home| !home.is_absolute()) {
        Some("HOME is not absolute")
    } else if invocation.sandbox_configured && !sandboxed {
        Some("sandbox execution is configured")
    } else {
        None
    };
    let mut startup = ShellStartup {
        login: options.login && startup_restriction.is_none(),
        snapshot_path: None,
        diagnostics: Vec::new(),
    };
    if options.login
        && let Some(reason) = startup_restriction
    {
        startup
            .diagnostics
            .push(format!("shell login disabled because {reason}"));
    }
    let Some(snapshot) =
        snapshot.filter(|_| shell.command_transport != Some(CommandTransport::Stdin))
    else {
        return Ok(startup);
    };
    if let Some(reason) =
        startup_restriction.or(sandboxed.then_some("sandbox execution is configured"))
    {
        startup
            .diagnostics
            .push(format!("shell snapshot disabled because {reason}"));
        return Ok(startup);
    }
    let prepare = snapshot.prepare(
        options.login,
        SnapshotCommandRequest {
            path: PathBuf::new(),
            shell: shell.shell.clone(),
            args: vec!["-lc".to_owned()],
            script: String::new(),
            cwd: cwd.to_owned(),
            env: env.to_vec(),
        },
    );
    let outcome = match &options.signal {
        Some(signal) => tokio::select! {
            biased;
            _ = signal.cancelled() => return Err(BashOperationError::new("aborted")),
            outcome = prepare => outcome,
        },
        None => prepare.await,
    };
    startup.login |= outcome.fallback_login;
    startup.snapshot_path = outcome.path;
    startup.diagnostics.extend(outcome.diagnostics);
    Ok(startup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_kiana_mcp_prefix_and_bare_key_case_insensitively() {
        for sensitive in ["KEY", "key", "KIANA_MCP_TOKEN", "kiana_mcp_server_url"] {
            assert!(
                is_sensitive_subprocess_env_name(sensitive),
                "{sensitive} must be scrubbed"
            );
        }
        for safe in ["PATH", "HOME", "LANG", "KEYBOARD_LAYOUT"] {
            assert!(
                !is_sensitive_subprocess_env_name(safe),
                "{safe} should remain allowed"
            );
        }
        let mut env = IndexMap::from([
            ("KEY".to_owned(), "secret-1".to_owned()),
            ("KIANA_MCP_CUSTOM".to_owned(), "secret-2".to_owned()),
            ("PATH".to_owned(), "/usr/bin".to_owned()),
        ]);
        scrub_sensitive_env(&mut env);
        assert_eq!(env.len(), 1);
        assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin"));
    }
}
