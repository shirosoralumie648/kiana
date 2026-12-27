//! Supervises the HTTP host process and yields its endpoint after validating the readiness frame.

use std::{
    collections::BTreeSet,
    net::SocketAddrV4,
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use kiana_core::project_environment::ProjectEnvironment;
use kiana_session_core::work_protocol::SCHEMA_VERSION;
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader},
    process::{Child, Command},
    runtime::Handle,
    sync::watch,
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use super::{
    SidecarConfig, SidecarFailure, SidecarState, SidecarStatus, TOKEN_ENV, generate_host_token,
    process_group::ProcessGroup, stderr::collect_stderr,
};

const READY_LIMIT: u64 = 4096;

// The endpoint contains a session credential. Keep it out of diagnostics.
/// The verified loopback HTTP and WebSocket URLs and credential for a ready host.
#[derive(Clone, Serialize)]
pub struct DaemonEndpoint {
    base_url: String,
    ws_url: String,
    token: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadyFrame {
    ok: bool,
    protocol: String,
    base_url: String,
    ws_url: String,
    pid: u32,
    protocol_schema: u32,
    capabilities: Vec<String>,
}

struct Observation {
    status: SidecarStatus,
    endpoint: Option<DaemonEndpoint>,
}

impl Observation {
    fn pending(state: SidecarState, attempt: usize, failure: Option<SidecarFailure>) -> Self {
        Self {
            status: SidecarStatus {
                state,
                attempt,
                failure,
            },
            endpoint: None,
        }
    }
}

/// Owns the background task that starts, watches, and stops the desktop's local HTTP host.
pub struct HttpSidecarSupervisor {
    observed: watch::Receiver<Observation>,
    diagnostics: Arc<Mutex<String>>,
    stopping: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl HttpSidecarSupervisor {
    /// Spawns supervision on the supplied runtime and returns before the host is ready.
    pub fn start(runtime: &Handle, config: SidecarConfig) -> Self {
        let (updates, observed) =
            watch::channel(Observation::pending(SidecarState::Starting, 0, None));
        let stopping = CancellationToken::new();
        let diagnostics = Arc::new(Mutex::new(String::new()));
        let task = runtime.spawn(supervise(
            config,
            updates,
            diagnostics.clone(),
            stopping.clone(),
        ));
        Self {
            observed,
            diagnostics,
            stopping,
            task: Some(task),
        }
    }

    /// Waits for a validated endpoint or returns the observed sidecar failure.
    pub fn endpoint(&self) -> impl Future<Output = Result<DaemonEndpoint, SidecarFailure>> + use<> {
        let mut observed = self.observed.clone();
        async move {
            let state = observed
                .wait_for(|entry| {
                    matches!(
                        entry.status.state,
                        SidecarState::Ready | SidecarState::Failed | SidecarState::Stopped
                    )
                })
                .await
                .map_err(|_| SidecarFailure::Exited)?;
            state.endpoint.clone().ok_or_else(|| {
                state
                    .status
                    .failure
                    .clone()
                    .unwrap_or(SidecarFailure::Exited)
            })
        }
    }

    /// Returns the supervisor's latest lifecycle observation.
    pub fn status(&self) -> SidecarStatus {
        self.observed.borrow().status.clone()
    }

    /// Returns the bounded and sanitized host stderr captured so far.
    pub fn stderr_tail(&self) -> String {
        self.diagnostics
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Requests shutdown and waits for the supervised process to finish cleanup.
    pub async fn stop(mut self) {
        self.stopping.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for HttpSidecarSupervisor {
    fn drop(&mut self) {
        self.stopping.cancel();
    }
}

async fn supervise(
    config: SidecarConfig,
    updates: watch::Sender<Observation>,
    diagnostics: Arc<Mutex<String>>,
    stopping: CancellationToken,
) {
    let mut attempt = 0;
    while !stopping.is_cancelled() {
        let failure = run_host(&config, &updates, &diagnostics, &stopping, &mut attempt).await;
        if stopping.is_cancelled() {
            break;
        }
        let Some(delay) = config.restart_backoff.get(attempt) else {
            updates.send_replace(Observation::pending(
                SidecarState::Failed,
                attempt,
                Some(failure),
            ));
            return;
        };
        attempt += 1;
        updates.send_replace(Observation::pending(
            SidecarState::Restarting,
            attempt,
            Some(failure),
        ));
        tokio::select! {
            biased;
            () = stopping.cancelled() => break,
            () = tokio::time::sleep(*delay) => {}
        }
    }
    updates.send_replace(Observation::pending(SidecarState::Stopped, attempt, None));
}

async fn run_host(
    config: &SidecarConfig,
    updates: &watch::Sender<Observation>,
    diagnostics: &Arc<Mutex<String>>,
    stopping: &CancellationToken,
    attempt: &mut usize,
) -> SidecarFailure {
    let token = match generate_host_token() {
        Ok(token) => token,
        Err(_) => return SidecarFailure::Spawn,
    };
    let Ok(mut child) = spawn_host(config, &token) else {
        return SidecarFailure::Spawn;
    };
    let Ok(mut group) = ProcessGroup::attach(&child) else {
        return SidecarFailure::Spawn;
    };
    let pid = child.id().expect("child was spawned");
    let mut stdout = child.stdout.take().expect("piped host stdout");
    let stderr_cancel = CancellationToken::new();
    let mut secrets = config.diagnostic_secrets.clone();
    secrets.push(token.clone());
    let stderr = child.stderr.take().expect("piped host stderr");
    let diagnostics_task = tokio::spawn(collect_stderr(
        stderr,
        diagnostics.clone(),
        secrets,
        stderr_cancel.clone(),
    ));
    let connected = tokio::select! {
        biased;
        () = stopping.cancelled() => Err(SidecarFailure::Cancelled),
        ready = tokio::time::timeout(config.startup_timeout, read_ready(&mut stdout, pid, token)) =>
            ready.unwrap_or(Err(SidecarFailure::StartupTimeout)),
    };
    let failure = match connected {
        Ok(endpoint) => {
            let drain =
                tokio::spawn(
                    async move { tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await },
                );
            updates.send_replace(Observation {
                status: SidecarStatus {
                    state: SidecarState::Ready,
                    attempt: *attempt,
                    failure: None,
                },
                endpoint: Some(endpoint),
            });
            wait_for_exit(
                &mut group,
                &mut child,
                stopping,
                config.stable_ready_after,
                attempt,
            )
            .await;
            updates.send_replace(Observation::pending(
                SidecarState::Degraded,
                *attempt,
                Some(SidecarFailure::Exited),
            ));
            drain.abort();
            SidecarFailure::Exited
        }
        Err(failure) => failure,
    };
    if group.request_shutdown() {
        let _ = tokio::time::timeout(config.shutdown_grace, group.wait(&mut child)).await;
    }
    group.terminate();
    let _ = child.start_kill();
    let _ = child.wait().await;
    // Let the reader flush final stderr after an exit before cancelling it.
    let _ = tokio::time::timeout(Duration::from_millis(200), diagnostics_task).await;
    stderr_cancel.cancel();
    failure
}

#[expect(
    clippy::disallowed_methods,
    reason = "sidecar 宿主进程需继承 stdio、注入 token 环境并保留进程生命周期语义"
)]
fn spawn_host(config: &SidecarConfig, token: &str) -> std::io::Result<Child> {
    let mut command = Command::new(&config.binary);
    command.args([
        "--protocol",
        "http",
        "--listen",
        "127.0.0.1:0",
        "--token-env",
        TOKEN_ENV,
        "--print-ready-json",
    ]);
    if let Some(cwd) = &config.cwd {
        command.arg("--cwd").arg(cwd);
    }
    if config.project_environment
        && let Some(cwd) = &config.cwd
    {
        let project = ProjectEnvironment::resolve(Path::new(cwd), Path::new(cwd), true);
        if project.has_runtime() {
            for key in project.removed_env() {
                command.env_remove(key);
            }
            let inherited = std::env::var_os("PATH");
            if let Ok(path) = project.path(inherited.as_deref()) {
                command.env("PATH", path);
            }
            for (key, value) in project.env_overrides() {
                command.env(key, value);
            }
        }
    }
    command
        .env(TOKEN_ENV, token)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if config.terminal_approvals {
        command.env("KIANA_IDE_PROJECT_APPROVALS", "1");
    } else {
        command.env_remove("KIANA_IDE_PROJECT_APPROVALS");
    }
    ProcessGroup::configure(&mut command);
    command.spawn()
}

async fn wait_for_exit(
    group: &mut ProcessGroup,
    child: &mut Child,
    stopping: &CancellationToken,
    stable_after: Duration,
    attempt: &mut usize,
) {
    let stable = tokio::time::sleep(stable_after);
    tokio::pin!(stable);
    loop {
        tokio::select! {
            biased;
            () = stopping.cancelled() => return,
            _ = group.wait(child) => return,
            () = &mut stable, if *attempt > 0 => *attempt = 0,
        }
    }
}

async fn read_ready(
    stdout: impl AsyncRead + Unpin,
    pid: u32,
    token: String,
) -> Result<DaemonEndpoint, SidecarFailure> {
    let mut line = Vec::new();
    BufReader::new(stdout)
        .take(READY_LIMIT)
        .read_until(b'\n', &mut line)
        .await
        .map_err(|_| SidecarFailure::ReadinessIo)?;
    if !line.ends_with(b"\n") {
        return Err(SidecarFailure::InvalidReadiness);
    }
    parse_ready(&line, pid, token)
}

fn parse_ready(line: &[u8], pid: u32, token: String) -> Result<DaemonEndpoint, SidecarFailure> {
    let ready: ReadyFrame =
        serde_json::from_slice(line).map_err(|_| SidecarFailure::InvalidReadiness)?;
    if !ready.ok
        || ready.protocol != "kiana-local-http-v1"
        || ready.protocol_schema != SCHEMA_VERSION
    {
        return Err(SidecarFailure::ProtocolVersion);
    }
    let addr = ready
        .base_url
        .strip_prefix("http://")
        .and_then(|addr| addr.parse::<SocketAddrV4>().ok());
    let mut capabilities = BTreeSet::new();
    if ready.pid != pid
        || !addr.is_some_and(|addr| {
            addr.ip().octets() == [127, 0, 0, 1]
                && addr.port() != 0
                && ready.base_url == format!("http://{addr}")
                && ready.ws_url == format!("ws://{addr}")
        })
        || !ready
            .capabilities
            .iter()
            .all(|name| is_capability_name(name) && capabilities.insert(name))
    {
        return Err(SidecarFailure::InvalidReadiness);
    }
    Ok(DaemonEndpoint {
        base_url: ready.base_url,
        ws_url: ready.ws_url,
        token,
    })
}

fn is_capability_name(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && name.split('_').all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: &str = r#"{"ok":true,"protocol":"kiana-local-http-v1","base_url":"http://127.0.0.1:12345","ws_url":"ws://127.0.0.1:12345","pid":456,"protocol_schema":3,"capabilities":["rpc_v3","workspace_fs","lsp_bridge","git_ops","pty_terminal","models","fleet","workflows","charters"]}"#;

    #[tokio::test]
    async fn poisoned_stderr_tail_still_collects_redacted_diagnostics() {
        let (_, observed) = watch::channel(Observation::pending(SidecarState::Stopped, 0, None));
        let diagnostics = Arc::new(Mutex::new(String::new()));
        assert!(
            std::panic::catch_unwind(|| {
                let _tail = diagnostics.lock().unwrap();
                panic!("poison stderr tail");
            })
            .is_err()
        );
        let supervisor = HttpSidecarSupervisor {
            observed,
            diagnostics: diagnostics.clone(),
            stopping: CancellationToken::new(),
            task: None,
        };
        collect_stderr(
            b"Daemon pairing code (valid for 60 seconds): sample-code\n".as_slice(),
            diagnostics,
            Vec::new(),
            CancellationToken::new(),
        )
        .await;
        assert_eq!(
            supervisor.stderr_tail(),
            "Daemon pairing code (valid for 60 seconds): [redacted]\n"
        );
    }

    #[test]
    fn endpoint_is_bound_to_the_child_and_canonical_loopback_origin() {
        let endpoint = parse_ready(FRAME.as_bytes(), 456, "secret".into()).unwrap();
        let response = serde_json::to_value(endpoint).unwrap();
        assert_eq!(
            response,
            serde_json::json!({"base_url":"http://127.0.0.1:12345","ws_url":"ws://127.0.0.1:12345","token":"secret"})
        );
        assert!(parse_ready(FRAME.as_bytes(), 457, String::new()).is_err());
        for invalid in [
            FRAME.replace("127.0.0.1", "127.0.0.2"),
            FRAME.replace("127.0.0.1", "example.com"),
            FRAME.replace("ws://127.0.0.1:12345", "ws://127.0.0.1:12346"),
            FRAME.replace("12345", "0"),
            FRAME.replace("12345", "012345"),
            FRAME.replace("\"rpc_v3\"", "\"rpc_v3\",\"rpc_v3\""),
            FRAME.replace("\"rpc_v3\"", "\"unknown-capability\""),
        ] {
            assert!(
                parse_ready(invalid.as_bytes(), 456, String::new()).is_err(),
                "{invalid}"
            );
        }
    }
}
