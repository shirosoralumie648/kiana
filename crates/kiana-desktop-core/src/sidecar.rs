use std::{
    io,
    path::PathBuf,
    process::{ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use kiana_session_core::work_protocol::{SCHEMA_VERSION, hello::RECONNECT_BACKOFF_MS};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    sync::watch,
};
use tokio_util::sync::CancellationToken;

use crate::{
    host_link::{HostLink, HostLinkError, MAX_LINE_BYTES, TOKEN_ENV, generate_host_token},
    redact::redact,
};

pub const STDERR_TAIL_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidecarState {
    Starting,
    Ready,
    Degraded,
    Restarting,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SidecarFailure {
    #[error("Session is already open in another process")]
    SessionBusy,
    #[error("Could not start host process")]
    Spawn,
    #[error("Host process exited")]
    Exited,
    #[error("Host startup timed out")]
    StartupTimeout,
    #[error(transparent)]
    Link(HostLinkError),
}

pub struct SidecarConfig {
    pub binary: PathBuf,
    pub session: PathBuf,
    pub locale: String,
    pub startup_timeout: Duration,
    pub shutdown_grace: Duration,
    pub restart_backoff: [Duration; 3],
    pub diagnostic_secrets: Vec<String>,
}

impl SidecarConfig {
    pub fn new(binary: impl Into<PathBuf>, session: impl Into<PathBuf>) -> Self {
        Self {
            binary: binary.into(),
            session: session.into(),
            locale: "zh-CN".into(),
            startup_timeout: Duration::from_secs(45),
            shutdown_grace: Duration::from_secs(5),
            restart_backoff: RECONNECT_BACKOFF_MS.map(Duration::from_millis),
            diagnostic_secrets: vec![],
        }
    }

    /// 通过独立的信息查询进程读取宿主协议 schema。
    pub async fn read_schema(
        &self,
        cancel: &CancellationToken,
    ) -> Result<serde_json::Value, SidecarFailure> {
        if cancel.is_cancelled() {
            return Err(SidecarFailure::Link(HostLinkError::Cancelled));
        }
        let mut command = Command::new(&self.binary);
        command
            .arg("--print-schema")
            .env_remove(TOKEN_ENV)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        ProcessGroup::configure(&mut command);
        let mut child = command.spawn().map_err(|_| SidecarFailure::Spawn)?;
        let mut group = ProcessGroup::attach(&child).map_err(|_| SidecarFailure::Spawn)?;
        let stdout = child.stdout.take().expect("piped schema stdout");
        let read = async {
            let mut bytes = Vec::new();
            stdout
                .take(MAX_LINE_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| SidecarFailure::Link(HostLinkError::Io))?;
            if bytes.len() > MAX_LINE_BYTES {
                return Err(SidecarFailure::Link(HostLinkError::LineTooLong));
            }
            if !child.wait().await.is_ok_and(|status| status.success()) {
                return Err(SidecarFailure::Exited);
            }
            let schema: serde_json::Value = serde_json::from_slice(&bytes)
                .map_err(|_| SidecarFailure::Link(HostLinkError::InvalidFrame))?;
            if schema["schema_version"] != SCHEMA_VERSION {
                return Err(SidecarFailure::Link(HostLinkError::ProtocolVersion));
            }
            Ok(schema)
        };
        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(SidecarFailure::Link(HostLinkError::Cancelled)),
            result = tokio::time::timeout(self.startup_timeout, read) =>
                result.unwrap_or(Err(SidecarFailure::StartupTimeout)),
        };
        group.terminate();
        result
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SidecarStatus {
    pub state: SidecarState,
    pub attempt: usize,
    pub failure: Option<SidecarFailure>,
}

#[derive(Clone)]
struct Observation {
    history: Vec<SidecarStatus>,
    link: Option<HostLink>,
}

pub struct SidecarSupervisor {
    observed: watch::Receiver<Observation>,
    next_transition: usize,
    diagnostics: Arc<Mutex<String>>,
    stopping: CancellationToken,
}

impl SidecarSupervisor {
    pub fn start(config: SidecarConfig, cancel: &CancellationToken) -> Self {
        let (updates, observed) = watch::channel(Observation {
            history: vec![SidecarStatus {
                state: SidecarState::Starting,
                attempt: 0,
                failure: None,
            }],
            link: None,
        });
        let stopping = cancel.child_token();
        let diagnostics = Arc::new(Mutex::new(String::new()));
        tokio::spawn(supervise(
            config,
            updates,
            Arc::clone(&diagnostics),
            stopping.clone(),
        ));
        Self {
            observed,
            next_transition: 1,
            diagnostics,
            stopping,
        }
    }

    pub fn status(&self) -> SidecarStatus {
        self.observed
            .borrow()
            .history
            .last()
            .expect("initial status")
            .clone()
    }

    pub fn link(&self) -> Option<HostLink> {
        self.observed.borrow().link.clone()
    }

    pub fn stderr_tail(&self) -> String {
        self.diagnostics.lock().expect("stderr tail lock").clone()
    }

    pub async fn changed(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<SidecarStatus, HostLinkError> {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(HostLinkError::Cancelled),
            result = self.observed.wait_for(|item| item.history.len() > self.next_transition) => {
                let item = result.map_err(|_| HostLinkError::Closed)?;
                let status = item.history[self.next_transition].clone();
                self.next_transition += 1;
                Ok(status)
            }
        }
    }

    /// 多次调用共用同一次停止操作，各调用方可独立取消等待。
    pub async fn stop(&self, cancel: &CancellationToken) -> Result<(), HostLinkError> {
        self.stopping.cancel();
        let mut observed = self.observed.clone();
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(HostLinkError::Cancelled),
            result = observed.wait_for(|item| item.history.last().is_some_and(|status|
                matches!(status.state, SidecarState::Stopped | SidecarState::Failed)
            )) => result.map(|_| ()).map_err(|_| HostLinkError::Closed),
        }
    }
}

impl Drop for SidecarSupervisor {
    fn drop(&mut self) {
        self.stopping.cancel();
    }
}

fn publish(
    updates: &watch::Sender<Observation>,
    state: SidecarState,
    attempt: usize,
    failure: Option<SidecarFailure>,
    link: Option<HostLink>,
) {
    updates.send_modify(|item| {
        item.history.push(SidecarStatus {
            state,
            attempt,
            failure,
        });
        item.link = link;
    });
}

async fn supervise(
    config: SidecarConfig,
    updates: watch::Sender<Observation>,
    diagnostics: Arc<Mutex<String>>,
    stopping: CancellationToken,
) {
    let mut attempt = 0;
    while !stopping.is_cancelled() {
        let result = run_host(&config, &updates, &diagnostics, &stopping, attempt).await;
        if stopping.is_cancelled() {
            break;
        }
        let failure = result.err().unwrap_or(SidecarFailure::Exited);
        publish(
            &updates,
            SidecarState::Degraded,
            attempt,
            Some(failure.clone()),
            None,
        );
        let delay = config.restart_backoff.get(attempt);
        if matches!(
            failure,
            SidecarFailure::SessionBusy
                | SidecarFailure::Link(
                    HostLinkError::TokenInvalid
                        | HostLinkError::ProtocolVersion
                        | HostLinkError::AlreadyInitialized
                )
        ) || delay.is_none()
        {
            publish(&updates, SidecarState::Failed, attempt, Some(failure), None);
            return;
        }
        attempt += 1;
        publish(
            &updates,
            SidecarState::Restarting,
            attempt,
            Some(failure),
            None,
        );
        tokio::select! {
            biased;
            () = stopping.cancelled() => break,
            () = tokio::time::sleep(*delay.expect("restart delay")) => {}
        }
    }
    publish(&updates, SidecarState::Stopped, attempt, None, None);
}

async fn run_host(
    config: &SidecarConfig,
    updates: &watch::Sender<Observation>,
    diagnostics: &Arc<Mutex<String>>,
    stopping: &CancellationToken,
    attempt: usize,
) -> Result<(), SidecarFailure> {
    let token = generate_host_token().map_err(|_| SidecarFailure::Spawn)?;
    let mut command = Command::new(&config.binary);
    command
        .arg("--session")
        .arg(&config.session)
        .env(TOKEN_ENV, &token)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    ProcessGroup::configure(&mut command);
    let mut child = command.spawn().map_err(|_| SidecarFailure::Spawn)?;
    let mut group = ProcessGroup::attach(&child).map_err(|_| SidecarFailure::Spawn)?;
    let stdout = child.stdout.take().expect("piped host stdout");
    let stdin = child.stdin.take().expect("piped host stdin");
    let stderr = child.stderr.take().expect("piped host stderr");
    let mut secrets = config.diagnostic_secrets.clone();
    secrets.push(token.clone());
    let stderr_cancel = CancellationToken::new();
    let _stderr_guard = stderr_cancel.clone().drop_guard();
    let mut stderr_task = tokio::spawn(collect_stderr(
        stderr,
        Arc::clone(diagnostics),
        secrets,
        stderr_cancel,
    ));
    let connected = tokio::time::timeout(
        config.startup_timeout,
        HostLink::connect(stdout, stdin, &token, &config.locale, stopping),
    )
    .await;
    let result = match connected {
        Ok(Ok(link)) => {
            publish(
                updates,
                SidecarState::Ready,
                attempt,
                None,
                Some(link.clone()),
            );
            let result = tokio::select! {
                biased;
                () = stopping.cancelled() => {
                    graceful_stop(&mut child, &link, config.shutdown_grace).await;
                    Ok(())
                }
                status = child.wait() => Err(exit_failure(status)),
                error = link.wait_closed(stopping) => {
                    Err(closed_failure(&mut child, error, config.shutdown_grace, stopping).await)
                }
            };
            link.close();
            result
        }
        Ok(Err(error)) => {
            Err(closed_failure(&mut child, error, config.shutdown_grace, stopping).await)
        }
        Err(_) => Err(SidecarFailure::StartupTimeout),
    };
    group.terminate();
    let _ = child.start_kill();
    let _ = child.wait().await;
    // 进程组结束后读取管道中剩余的诊断，避免外部继承句柄阻塞清理。
    if tokio::time::timeout(Duration::from_millis(100), &mut stderr_task)
        .await
        .is_err()
    {
        stderr_task.abort();
    }
    result
}

fn exit_failure(status: io::Result<ExitStatus>) -> SidecarFailure {
    if status.ok().and_then(|status| status.code()) == Some(4) {
        SidecarFailure::SessionBusy
    } else {
        SidecarFailure::Exited
    }
}

async fn closed_failure(
    child: &mut Child,
    error: HostLinkError,
    grace: Duration,
    stopping: &CancellationToken,
) -> SidecarFailure {
    if error != HostLinkError::Closed {
        return SidecarFailure::Link(error);
    }
    tokio::select! {
        biased;
        () = stopping.cancelled() => SidecarFailure::Link(HostLinkError::Cancelled),
        result = tokio::time::timeout(grace, child.wait()) => {
            result.map_or(SidecarFailure::Link(error), exit_failure)
        }
    }
}

async fn graceful_stop(child: &mut Child, link: &HostLink, grace: Duration) {
    let deadline = CancellationToken::new();
    let _guard = deadline.clone().drop_guard();
    let _ = tokio::time::timeout(grace, async {
        tokio::select! {
            _ = child.wait() => {}
            _ = link.shutdown(&deadline) => { let _ = child.wait().await; }
        }
    })
    .await;
}

async fn collect_stderr(
    mut stderr: impl AsyncRead + Unpin,
    diagnostics: Arc<Mutex<String>>,
    secrets: Vec<String>,
    cancel: CancellationToken,
) {
    let secrets: Vec<_> = secrets.iter().map(String::as_str).collect();
    let mut bytes = [0; 4096];
    let mut line = Vec::new();
    let mut private_key = false;
    let mut discarding = false;
    loop {
        let count = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            count = stderr.read(&mut bytes) => match count {
                Ok(count) => count,
                Err(_) => return,
            }
        };
        for segment in bytes[..count].split_inclusive(|byte| *byte == b'\n') {
            if discarding {
                if segment.ends_with(b"\n") {
                    discarding = false;
                }
                continue;
            }
            if line.len() + segment.len() > STDERR_TAIL_BYTES {
                line.clear();
                discarding = !segment.ends_with(b"\n");
                continue;
            }
            line.extend_from_slice(segment);
            if line.last() == Some(&b'\n') {
                publish_stderr(
                    &line[..line.len() - 1],
                    &diagnostics,
                    &secrets,
                    &mut private_key,
                );
                line.clear();
            }
        }
        if count == 0 {
            if !discarding && !line.is_empty() {
                publish_stderr(&line, &diagnostics, &secrets, &mut private_key);
            }
            return;
        }
    }
}

fn publish_stderr(
    line: &[u8],
    diagnostics: &Mutex<String>,
    secrets: &[&str],
    private_key: &mut bool,
) {
    let raw = String::from_utf8_lossy(line);
    let stripped = crate::redact::strip_controls(&raw);
    let trimmed = stripped.trim();
    if *private_key {
        let ended = trimmed
            .split_once("-----END ")
            .is_some_and(|(_, tail)| tail.contains("PRIVATE KEY-----"));
        *private_key = !ended;
        return;
    }
    if let Some((_, key)) = trimmed.split_once("-----BEGIN ") {
        *private_key = key.contains("PRIVATE KEY-----") && !key.contains("-----END ");
    }
    let clean = redact(&raw, secrets);
    let mut tail = diagnostics.lock().expect("stderr tail lock");
    tail.push_str(&clean);
    tail.push('\n');
    let excess = tail.len().saturating_sub(STDERR_TAIL_BYTES);
    let excess = tail.ceil_char_boundary(excess);
    tail.drain(..excess);
}

#[cfg(unix)]
struct ProcessGroup(Option<i32>);

#[cfg(unix)]
impl ProcessGroup {
    fn configure(command: &mut Command) {
        command.process_group(0);
    }

    fn attach(child: &Child) -> io::Result<Self> {
        Ok(Self(child.id().and_then(|id| i32::try_from(id).ok())))
    }

    fn terminate(&mut self) {
        if let Some(id) = self.0.take() {
            // 负进程号将信号发送给独立的宿主进程组。
            unsafe { libc::kill(-id, libc::SIGKILL) };
        }
    }
}

#[cfg(windows)]
struct ProcessGroup(std::os::windows::io::OwnedHandle);

#[cfg(windows)]
impl ProcessGroup {
    fn configure(command: &mut Command) {
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }

    fn attach(child: &Child) -> io::Result<Self> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::System::JobObjects::*;

        // 作业句柄由监管器独占，最后一个句柄关闭时清理整个作业。
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = unsafe { OwnedHandle::from_raw_handle(raw.cast()) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let child = child
            .raw_handle()
            .ok_or_else(|| io::Error::other("Missing host process handle"))?;
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle().cast(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                std::mem::size_of_val(&limits) as u32,
            )
        } == 0
            || unsafe { AssignProcessToJobObject(job.as_raw_handle().cast(), child.cast()) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(job))
    }

    fn terminate(&mut self) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        // 作业中的子进程一并退出。
        unsafe { TerminateJobObject(self.0.as_raw_handle().cast(), 1) };
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.terminate();
    }
}
