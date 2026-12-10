//! Desktop command backend backed by a supervised local HTTP host.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex, PoisonError},
    time::Duration,
};

use kiana_desktop_core::{HttpSidecarSupervisor, SidecarConfig, SidecarFailure, SidecarState};
use kiana_session_core::work_protocol::{
    SCHEMA_VERSION,
    errors::{ErrorCode, ProtocolError},
};
use serde_json::{Value, json};
use tokio::runtime::{Builder as RuntimeBuilder, Runtime};

use crate::commands::Backend;

mod sync_status;
pub use sync_status::sync_status_from_local_settings;

/// Environment override for the desktop sidecar executable path.
pub const HOST_BIN_ENV: &str = "KIANA_DESKTOP_HOST_BIN";
/// Environment override for the workspace opened by the desktop sidecar.
pub const WORKSPACE_PATH_ENV: &str = "KIANA_DESKTOP_WORKSPACE";

const READY_WAIT_TIMEOUT: Duration = Duration::from_secs(10);
const RESTART_READY_WAIT: Duration = Duration::from_secs(5);
const MAX_LOG_LINES: usize = 1000;

/// Explicit overrides for the host executable and workspace.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostLaunchOptions {
    pub host_bin: Option<PathBuf>,
    pub workspace: Option<PathBuf>,
}

/// Resolves the host executable from an override, the app bundle, or PATH.
pub fn resolve_host_binary(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = explicit.filter(|path| !path.as_os_str().is_empty()) {
        return existing_file(path)
            .ok_or_else(|| format!("host binary not found: {}", path.display()));
    }
    if let Some(env_path) = env_path(HOST_BIN_ENV) {
        return existing_file(&env_path)
            .ok_or_else(|| format!("{HOST_BIN_ENV} not found: {}", env_path.display()));
    }
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let plain = format!("kiana-host{ext}");
    let target = option_env!("KIANA_DESKTOP_TARGET").filter(|value| !value.is_empty());
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let mut candidates = vec![dir.join(&plain)];
        if let Some(triple) = target {
            candidates.push(dir.join(format!("kiana-host-{triple}{ext}")));
        }
        if let Some(resources) = dir.parent().map(|parent| parent.join("Resources")) {
            candidates.push(resources.join(&plain));
            if let Some(triple) = target {
                candidates.push(resources.join(format!("kiana-host-{triple}{ext}")));
            }
        }
        for candidate in candidates {
            if let Some(found) = existing_file(&candidate) {
                return Ok(found);
            }
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(&plain);
            if let Some(found) = existing_file(&candidate) {
                return Ok(found);
            }
        }
    }
    Err(format!(
        "could not locate kiana-host binary; pass --host-bin <PATH>, set {HOST_BIN_ENV}, or bundle binaries/kiana-host"
    ))
}

/// Resolves the workspace path from an override or the current directory.
pub fn resolve_workspace_path(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = explicit
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| env_path(WORKSPACE_PATH_ENV))
    {
        return Ok(path);
    }
    std::env::current_dir().map_err(|err| format!("failed to determine workspace directory: {err}"))
}

fn env_path(name: &str) -> Option<PathBuf> {
    let value: OsString = std::env::var_os(name)?;
    if value.is_empty() {
        None
    } else {
        Some(PathBuf::from(value))
    }
}

fn existing_file(path: &Path) -> Option<PathBuf> {
    path.is_file().then(|| path.to_path_buf())
}

/// Owns the workspace and local host supervisor used by desktop commands.
pub struct LiveHostBackend {
    runtime: Runtime,
    config: SidecarConfig,
    workspace: PathBuf,
    daemon: Mutex<DaemonState>,
    daemon_idle: Condvar,
}

struct DaemonState {
    supervisor: Option<HttpSidecarSupervisor>,
    shutdown: bool,
    stopping: bool,
}

impl LiveHostBackend {
    /// Validates the workspace and starts the host sidecar.
    pub fn start_with_daemon(options: HostLaunchOptions) -> Result<Self, String> {
        let binary = resolve_host_binary(options.host_bin.as_deref())?;
        let workspace = resolve_workspace_path(options.workspace.as_deref())?
            .canonicalize()
            .map_err(|error| format!("invalid workspace: {error}"))?;
        if !workspace.is_dir() {
            return Err("workspace must be a directory".into());
        }
        let mut config = SidecarConfig::new(binary);
        config.cwd = Some(workspace.clone());
        let runtime = RuntimeBuilder::new_multi_thread()
            .worker_threads(2)
            .thread_name("kiana-desktop-http")
            .enable_all()
            .build()
            .map_err(|error| format!("failed to create desktop host runtime: {error}"))?;
        let daemon = HttpSidecarSupervisor::start(runtime.handle(), config.clone());
        Ok(Self {
            runtime,
            config,
            workspace,
            daemon: Mutex::new(DaemonState {
                supervisor: Some(daemon),
                shutdown: false,
                stopping: false,
            }),
            daemon_idle: Condvar::new(),
        })
    }

    fn restart_or_shutdown(&self, shutdown: bool) -> Result<(), ProtocolError> {
        let old = {
            let mut daemon = self.daemon.lock().unwrap_or_else(PoisonError::into_inner);
            daemon.shutdown |= shutdown;
            let mut daemon = self
                .daemon_idle
                .wait_while(daemon, |daemon| daemon.stopping)
                .unwrap_or_else(PoisonError::into_inner);
            let Some(old) = daemon.supervisor.take() else {
                return if shutdown {
                    Ok(())
                } else {
                    Err(ProtocolError::new(ErrorCode::NotInitialized))
                };
            };
            daemon.stopping = true;
            old
        };
        self.runtime.block_on(old.stop());

        let mut daemon = self.daemon.lock().unwrap_or_else(PoisonError::into_inner);
        daemon.stopping = false;
        self.daemon_idle.notify_all();
        if !daemon.shutdown {
            daemon.supervisor = Some(HttpSidecarSupervisor::start(
                self.runtime.handle(),
                self.config.clone(),
            ));
        } else if !shutdown {
            return Err(ProtocolError::new(ErrorCode::NotInitialized));
        }
        Ok(())
    }

    fn daemon_endpoint(&self, timeout: Duration) -> Result<Value, ProtocolError> {
        let ready = self
            .daemon
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .supervisor
            .as_ref()
            .ok_or_else(|| ProtocolError::new(ErrorCode::NotInitialized))?
            .endpoint();
        let endpoint = self.runtime.block_on(async {
            tokio::time::timeout(timeout, ready)
                .await
                .map_err(|_| ProtocolError::new(ErrorCode::Timeout))?
                .map_err(|error| {
                    ProtocolError::new(match error {
                        SidecarFailure::InvalidReadiness => ErrorCode::InvalidParams,
                        SidecarFailure::ProtocolVersion => ErrorCode::ProtocolVersion,
                        SidecarFailure::StartupTimeout => ErrorCode::Timeout,
                        _ => ErrorCode::NotInitialized,
                    })
                })
        })?;
        serde_json::to_value(endpoint).map_err(|_| ProtocolError::new(ErrorCode::Invalid))
    }
}

impl Backend for LiveHostBackend {
    fn shutdown(&self) {
        let _ = self.restart_or_shutdown(true);
    }

    fn host_status(&self) -> Result<Value, ProtocolError> {
        let status = self
            .daemon
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .supervisor
            .as_ref()
            .map(HttpSidecarSupervisor::status);
        let binary = self
            .config
            .binary
            .file_name()
            .map_or_else(|| "kiana-host".into(), |name| name.to_string_lossy());
        let state = match status.as_ref().map(|status| status.state) {
            Some(SidecarState::Starting) => "starting",
            Some(SidecarState::Ready) => "ready",
            Some(SidecarState::Degraded) => "degraded",
            Some(SidecarState::Restarting) => "restarting",
            Some(SidecarState::Failed) => "failed",
            Some(SidecarState::Stopped) | None => "stopped",
        };
        Ok(json!({
            "state": state,
            "attempt": status.as_ref().map_or(0, |status| status.attempt),
            "schema_version": SCHEMA_VERSION,
            "binary": binary,
            "failure": status.and_then(|status| status.failure).map(|error| error.to_string()),
        }))
    }

    fn host_restart(&self) -> Result<Value, ProtocolError> {
        self.restart_or_shutdown(false)?;
        let _ = self.daemon_endpoint(RESTART_READY_WAIT);
        self.host_status()
    }

    fn logs_tail(&self, limit: u32) -> Result<Value, ProtocolError> {
        let tail = self
            .daemon
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .supervisor
            .as_ref()
            .map(HttpSidecarSupervisor::stderr_tail)
            .unwrap_or_default();
        let cap = usize::try_from(limit)
            .unwrap_or(MAX_LOG_LINES)
            .min(MAX_LOG_LINES);
        let lines: Vec<&str> = tail.lines().collect();
        let start = lines.len().saturating_sub(cap);
        Ok(
            json!({"lines": &lines[start..], "truncated": start > 0 || tail.starts_with("[... older stderr lines omitted ...]")}),
        )
    }

    fn get_sync_status(&self) -> Result<Value, ProtocolError> {
        let agent_dir = sync_status::agent_dir(&self.workspace);
        let offline = std::env::var("KIANA_OFFLINE").is_ok_and(|value| {
            value == "1" || value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("yes")
        });
        Ok(sync_status_from_local_settings(
            agent_dir.as_deref(),
            offline,
        ))
    }

    fn get_daemon_endpoint(&self) -> Result<Value, ProtocolError> {
        self.daemon_endpoint(READY_WAIT_TIMEOUT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_recover_from_a_poisoned_daemon_lock() {
        let backend = LiveHostBackend {
            runtime: RuntimeBuilder::new_current_thread().build().unwrap(),
            config: SidecarConfig::new(PathBuf::from("kiana-host")),
            workspace: PathBuf::new(),
            daemon: Mutex::new(DaemonState {
                supervisor: None,
                shutdown: true,
                stopping: false,
            }),
            daemon_idle: Condvar::new(),
        };
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _daemon = backend.daemon.lock().unwrap();
                panic!("poison daemon lock");
            }))
            .is_err()
        );
        assert_eq!(backend.host_status().unwrap()["state"], "stopped");
        assert_eq!(backend.logs_tail(1).unwrap()["lines"], json!([]));
        assert!(backend.host_restart().is_err());
        backend.shutdown();
    }
}
