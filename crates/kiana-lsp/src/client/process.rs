//! Starts the language server over stdio and tracks subprocess exit and stderr.

#[cfg(not(unix))]
use std::future::{Future, poll_fn};
#[cfg(target_os = "linux")]
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
#[cfg(target_os = "linux")]
use tokio::io::unix::AsyncFd;
use tokio::process::{Child, ChildStderr, Command};
use tokio::sync::{Mutex as AsyncMutex, broadcast, mpsc};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::diagnostics::DiagnosticStore;
use super::documents::DocumentStore;
use super::progress::{ProgressTracker, Registrations};
use super::stderr::StderrTail;
use super::{ClientInner, Connection, ConnectionState, LspClient, environment, file_uri};
use crate::{LspError, LspServerConfig, ProcessDiagnostics};

const PIPE_EXIT_GRACE: Duration = Duration::from_millis(100);
const STDERR_DRAIN_TIMEOUT: Duration = Duration::from_millis(100);

impl LspClient {
    pub(crate) async fn start_with_cancellation(
        config: LspServerConfig,
        project_root: &Path,
        document_root: &Path,
        cancellation: &CancellationToken,
        progress: Arc<ProgressTracker>,
        removed_env: &[String],
    ) -> Result<Self, LspError> {
        if cancellation.is_cancelled() {
            return Err(LspError::Cancelled);
        }
        if config.disabled {
            return Err(LspError::ServerDisabled {
                command: config.command,
            });
        }
        let root = std::path::absolute(project_root)
            .map_err(|error| LspError::io("resolve workspace root", error))?;
        let document_root = std::path::absolute(document_root)
            .map_err(|error| LspError::io("resolve document root", error))?;
        let root_uri = file_uri(&root)?;
        let workspace_folders = json!([{
            "uri": root_uri.as_str(),
            "name": root.file_name().map_or_else(|| root.display().to_string(), |name| {
                name.to_string_lossy().into_owned()
            }),
        }]);
        let connection =
            Connection::spawn(&config, &root, workspace_folders, progress, removed_env)?;
        let mut client = Self {
            inner: Arc::new(ClientInner {
                config,
                root: document_root,
                project_root: root,
                server_capabilities: Value::Null,
                connection,
                documents: DocumentStore::default(),
                shutdown_lock: AsyncMutex::new(()),
            }),
        };
        if let Err(error) = client.initialize(&root_uri, cancellation).await {
            client.inner.connection.stop.cancel();
            let _ = client.wait_for_exit().await;
            return Err(match error {
                LspError::Cancelled | LspError::ProcessExited { .. } => error,
                source => LspError::StartupFailed {
                    command: client.inner.config.command.clone(),
                    source: Box::new(source),
                    diagnostics: client.process_diagnostics(),
                },
            });
        }
        Ok(client)
    }
}

impl Connection {
    #[expect(
        clippy::disallowed_methods,
        reason = "kiana-lsp 不依赖 kiana-core，LSP 进程需保留环境清理与 stdio 管道语义；enqueue/send_exit 在同步回调与状态锁内调用无法 await，有界 try_send 满时丢帧会破坏 JSON-RPC 顺序与 waiter；write_frames 单任务按序写入子进程 stdin，队列由请求 deadline 约束，剩余风险是语言服务器停止读取 stdin 时帧会在内存排队，已列入遗留项"
    )]
    fn spawn(
        config: &LspServerConfig,
        root: &Path,
        workspace_folders: Value,
        progress: Arc<ProgressTracker>,
        removed_env: &[String],
    ) -> Result<Arc<Self>, LspError> {
        let mut command = Command::new(&config.command);
        environment::configure(&mut command, &config.env, removed_env);
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(target_os = "linux")]
        {
            let parent_pid = std::process::id() as libc::pid_t;
            // SAFETY: prctl/getppid are async-signal-safe in the forked child.
            unsafe {
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() != parent_pid {
                        return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                    }
                    Ok(())
                });
            }
        }
        let mut child = command
            .args(&config.args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound && root.is_dir() {
                    return LspError::ServerNotFound {
                        command: config.command.clone(),
                    };
                }
                LspError::StartupFailed {
                    command: config.command.clone(),
                    source: Box::new(LspError::io("spawn server", error)),
                    diagnostics: ProcessDiagnostics::default(),
                }
            })?;
        let stdin = child.stdin.take().expect("piped server stdin");
        let stdout = child.stdout.take().expect("piped server stdout");
        let stderr = child.stderr.take().expect("piped server stderr");
        let (writer, frames) = mpsc::unbounded_channel();
        let connection = Arc::new(Self {
            command: config.command.clone(),
            process: Process::new(child),
            workspace_folders,
            settings: config.settings.clone(),
            next_id: AtomicU64::new(1),
            writer,
            state: Mutex::new(ConnectionState::default()),
            closed: CancellationToken::new(),
            stop: CancellationToken::new(),
            broken_pipe: CancellationToken::new(),
            last_request_timeout: Mutex::new(None),
            notifications: broadcast::channel(64).0,
            diagnostics: DiagnosticStore::default(),
            progress,
            registrations: Registrations::default(),
            last_activity: Mutex::new(Instant::now()),
        });
        tokio::spawn(super::read_frames(stdout, Arc::clone(&connection)));
        tokio::spawn(super::write_frames(stdin, Arc::clone(&connection), frames));
        tokio::spawn(watch_process(Arc::clone(&connection), stderr));
        Ok(connection)
    }
}

pub(super) struct Process {
    child: Mutex<Child>,
    stderr_tail: Mutex<StderrTail>,
    result: Mutex<Option<Result<ExitStatus, LspError>>>,
    finished: CancellationToken,
}

impl Process {
    fn new(child: Child) -> Self {
        Self {
            child: Mutex::new(child),
            stderr_tail: Mutex::new(StderrTail::default()),
            result: Mutex::new(None),
            finished: CancellationToken::new(),
        }
    }

    pub(super) fn pid(&self) -> Option<u32> {
        crate::lock_unpoisoned(&self.child).id()
    }

    pub(super) async fn outcome(&self) -> Result<ExitStatus, LspError> {
        self.finished.cancelled().await;
        crate::lock_unpoisoned(&self.result)
            .clone()
            .expect("monitor records the result before notifying")
    }

    pub(super) fn diagnostics(&self) -> ProcessDiagnostics {
        ProcessDiagnostics {
            exit_status: crate::lock_unpoisoned(&self.result)
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .copied(),
            stderr_tail: crate::lock_unpoisoned(&self.stderr_tail).text(),
        }
    }

    async fn capture_stderr(&self, mut stderr: ChildStderr) {
        let mut buffer = [0; 4096];
        while let Ok(n @ 1..) = stderr.read(&mut buffer).await {
            crate::lock_unpoisoned(&self.stderr_tail).push(&buffer[..n]);
        }
    }

    pub(super) fn start_kill(&self) -> std::io::Result<()> {
        let mut child = crate::lock_unpoisoned(&self.child);
        #[cfg(unix)]
        if let Some(pid) = child
            .id()
            .and_then(|pid| i32::try_from(pid).ok())
            .filter(|pid| *pid > 1)
        {
            // SAFETY: the unreaped child leads the group created at spawn.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
        child.start_kill()
    }

    pub(super) fn try_wait(&self) -> std::io::Result<Option<ExitStatus>> {
        let mut child = crate::lock_unpoisoned(&self.child);
        #[cfg(unix)]
        if let Some(pid) = child
            .id()
            .and_then(|p| i32::try_from(p).ok())
            .filter(|pid| *pid > 1)
        {
            // SAFETY: an all-zero siginfo_t is valid and supplies the no-status sentinel.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            loop {
                // SAFETY: info is writable and WNOWAIT leaves the specific child unreaped.
                let rc = unsafe {
                    libc::waitid(
                        libc::P_PID,
                        pid as libc::id_t,
                        &mut info,
                        libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                    )
                };
                if rc == 0 {
                    break;
                }
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
            // SAFETY: waitid succeeded, leaving either child status or the zeroed sentinel.
            if unsafe { info.si_pid() } == 0 {
                return Ok(None);
            }
            // SAFETY: the unreaped child still reserves the group ID created at spawn.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
        child.try_wait()
    }

    #[cfg(unix)]
    async fn wait(&self) -> std::io::Result<ExitStatus> {
        // A pidfd observes exit without consuming the status needed for process-group cleanup.
        #[cfg(target_os = "linux")]
        {
            let fd = crate::lock_unpoisoned(&self.child).id().and_then(exit_fd);
            if let Some(fd) = fd
                && fd.readable().await.is_ok()
                && let Some(status) = self.try_wait()?
            {
                return Ok(status);
            }
        }
        self.wait_for_child_signal().await
    }

    #[cfg(unix)]
    async fn wait_for_child_signal(&self) -> std::io::Result<ExitStatus> {
        let mut exits = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::child()).ok();
        loop {
            if let Some(status) = self.try_wait()? {
                return Ok(status);
            }
            // Recheck periodically when a runtime fails to wake its SIGCHLD listeners.
            tokio::select! {
                _ = async {
                    if let Some(exits) = &mut exits {
                        exits.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {}
                () = tokio::time::sleep(std::time::Duration::from_millis(25)) => {}
            }
        }
    }

    #[cfg(not(unix))]
    async fn wait(&self) -> std::io::Result<ExitStatus> {
        // Child::wait is cancel-safe. Borrow only during poll so try_wait remains available.
        poll_fn(|cx| {
            let mut child = crate::lock_unpoisoned(&self.child);
            std::pin::pin!(child.wait()).poll(cx)
        })
        .await
    }

    async fn kill_and_wait(&self) -> std::io::Result<ExitStatus> {
        self.start_kill()?;
        self.wait().await
    }
}

#[cfg(target_os = "linux")]
fn exit_fd(pid: u32) -> Option<AsyncFd<OwnedFd>> {
    // SAFETY: pidfd_open accepts an integer PID and flags, and returns a newly owned fd.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, libc::pid_t::try_from(pid).ok()?, 0) };
    if fd < 0 {
        return None;
    }
    // SAFETY: a successful pidfd_open returned this valid descriptor to us.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as std::os::fd::RawFd) };
    // SAFETY: OwnedFd retains the same open file description until it is dropped.
    unsafe { AsyncFd::register_with_interest(fd, tokio::io::Interest::READABLE) }.ok()
}

async fn watch_process(connection: Arc<Connection>, stderr: ChildStderr) {
    let stderr_connection = Arc::clone(&connection);
    let mut stderr_task = tokio::spawn(async move {
        stderr_connection.process.capture_stderr(stderr).await;
    });
    let process = &connection.process;
    let pipe_exit_grace = async {
        connection.broken_pipe.cancelled().await;
        tokio::time::sleep(PIPE_EXIT_GRACE).await;
    };
    let result = tokio::select! {
        biased;
        result = process.wait() => result,
        () = connection.stop.cancelled() => process.kill_and_wait().await,
        () = connection.closed.cancelled() => process.kill_and_wait().await,
        () = pipe_exit_grace => process.kill_and_wait().await,
    }
    .map_err(|error| LspError::io("reap server process", error));
    // Drain the last bytes after the child exits. A descendant may still hold the pipe open.
    if tokio::time::timeout(STDERR_DRAIN_TIMEOUT, &mut stderr_task)
        .await
        .is_err()
    {
        stderr_task.abort();
        let _ = stderr_task.await;
    }
    let wait_error = result.as_ref().err().cloned();
    *crate::lock_unpoisoned(&process.result) = Some(result);
    connection.close(wait_error.unwrap_or_else(|| connection.process_exited()));
    process.finished.cancel();
}
