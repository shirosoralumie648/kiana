//! 面向下游应用离线确定性单测的测试替身（[`MockTransport`] 与 [`ReplayTransport`]）。
//!
//! 两者均通过内存双工流驱动与真实子进程完全一致的协议解析、权限回调、自定义工具回调、
//! 轮次聚合与关停状态机，可在 Linux / macOS / Windows 上零外部依赖毫秒级运行。

mod mock;
mod replay;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_protocol::result::{ProtocolStopReason, ResultObject, ResultSubtype, ResultUsage};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::sync::{oneshot, watch};

use crate::client::KianaSession;
use crate::permission::PermissionCallbacks;
use crate::process::{
    ChildProcess, ControlResult, StderrTail, Transport, read_stdout, supervisor::StdoutFailure,
    write_stdin,
};
use crate::tools::ToolCallbacks;
use crate::{CancellationToken, KianaOptions, SdkError};

pub use mock::{MockTransport, MockTurn};
pub use replay::ReplayTransport;

/// 构造一个包含合法默认字段的成功 [`ResultObject`]，便于测试快速定制字段。
pub fn sample_ok_result(session_id: impl Into<String>, text: impl Into<String>) -> ResultObject {
    ResultObject {
        subtype: ResultSubtype::Success,
        content_blocks: None,
        result: text.into(),
        session_id: session_id.into(),
        num_turns: 1,
        total_cost_usd: 0.0,
        usage: ResultUsage {
            input: 10,
            output: 20,
            cache_read: 0,
            cache_write: 0,
            total_tokens: 30,
            cost: 0.0,
        },
        stop_reason: Some(ProtocolStopReason::Stop),
        permission_denials: Vec::new(),
        structured_output: None,
        budget: None,
        error_code: None,
        error_category: None,
        exit_code: None,
        duration_ms: Some(12),
        query_id: None,
    }
}

pub(crate) struct VirtualIo {
    pub(crate) inbound: DuplexStream,
    pub(crate) outbound: DuplexStream,
    pub(crate) stderr: Arc<Mutex<StderrTail>>,
    pub(crate) shutdown: Option<oneshot::Receiver<(Duration, Duration)>>,
    pub(crate) shutdown_deadline: Option<tokio::time::Instant>,
    pub(crate) force_kill: CancellationToken,
    pub(crate) on_stderr_line: Option<crate::StderrLineCallback>,
}

impl VirtualIo {
    pub(crate) async fn send_line(&mut self, line: &str) -> Result<(), std::io::Error> {
        self.outbound.write_all(line.as_bytes()).await?;
        if !line.ends_with('\n') {
            self.outbound.write_all(b"\n").await?;
        }
        self.outbound.flush().await
    }

    pub(crate) fn push_stderr(&self, text: &str) {
        crate::lock_unpoisoned(&self.stderr).append(text.as_bytes());
        if let Some(callback) = &self.on_stderr_line {
            for line in text.lines() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(line)));
            }
        }
    }
}

pub(crate) async fn connect_virtual<F, Fut>(
    options: KianaOptions,
    expect_startup_header: bool,
    driver: F,
) -> Result<KianaSession, SdkError>
where
    F: FnOnce(VirtualIo) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Option<i32>> + Send + 'static,
{
    options.validate()?;
    let graceful = options.graceful_shutdown_timeout;
    let termination = options.termination_timeout;
    let startup_timeout = options.startup_timeout;
    let initialize = options.initialize.clone();
    let registered_tools = options
        .custom_tools
        .iter()
        .map(|tool| tool.definition.clone())
        .collect();

    let (client_stdin, server_inbound) = tokio::io::duplex(64 * 1024);
    let (server_outbound, client_stdout) = tokio::io::duplex(64 * 1024);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let (exit_tx, exit_rx) = watch::channel(None);
    let force_kill = CancellationToken::new();
    let stalled = CancellationToken::new();
    let reaped = CancellationToken::new();
    let stop_readers = CancellationToken::new();
    let stderr_tail = Arc::new(Mutex::new(StderrTail::new()));
    let (transport, writer, startup_rx) = Transport::new_pair(graceful, stalled);

    let on_stderr_line = options.on_stderr_line.clone();
    let permission_handler = options.permission_handler;
    let custom_tools = options.custom_tools;
    let driver_stderr = stderr_tail.clone();

    spawn_virtual_tasks(
        client_stdin,
        client_stdout,
        writer,
        transport.clone(),
        PermissionCallbacks::new(permission_handler),
        ToolCallbacks::new(custom_tools),
        stderr_tail.clone(),
        reaped,
        force_kill.clone(),
        stop_readers,
        exit_tx,
        async move {
            driver(VirtualIo {
                inbound: server_inbound,
                outbound: server_outbound,
                stderr: driver_stderr,
                shutdown: Some(shutdown_rx),
                shutdown_deadline: None,
                force_kill,
                on_stderr_line,
            })
            .await
        },
    );

    let process = ChildProcess::from_virtual(shutdown_tx, exit_rx, stderr_tail);
    KianaSession::finish_connect(
        process,
        transport,
        startup_rx,
        initialize,
        expect_startup_header,
        startup_timeout,
        graceful,
        termination,
        registered_tools,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
fn spawn_virtual_tasks<W, R, Fut>(
    stdin: W,
    stdout: R,
    writer: tokio::sync::mpsc::UnboundedReceiver<crate::process::Outgoing>,
    transport: Transport,
    permissions: PermissionCallbacks,
    tools: ToolCallbacks,
    stderr_tail: Arc<Mutex<StderrTail>>,
    reaped: CancellationToken,
    force_kill: CancellationToken,
    stop_readers: CancellationToken,
    exit_tx: watch::Sender<Option<ControlResult>>,
    driver: Fut,
) where
    W: AsyncWrite + Unpin + Send + 'static,
    R: AsyncRead + Unpin + Send + 'static,
    Fut: std::future::Future<Output = Option<i32>> + Send + 'static,
{
    tokio::spawn(write_stdin(
        stdin,
        writer,
        transport.routes.clone(),
        reaped.clone(),
        force_kill.clone(),
    ));
    let stdout_task = tokio::spawn(read_stdout(
        stdout,
        transport.clone(),
        permissions,
        tools,
        stop_readers,
    ));
    tokio::spawn(async move {
        let exit_code = driver.await;
        reaped.cancel();
        let stdout_result = stdout_task.await.unwrap_or_else(|error| {
            Err(StdoutFailure::Fatal(SdkError::Protocol(format!(
                "Virtual stdout task failed: {error}"
            ))))
        });
        let (outcome, pending) = {
            let mut routes = crate::lock_unpoisoned(&transport.routes);
            let outcome = virtual_outcome(exit_code, stdout_result, &stderr_tail, &routes);
            let pending = routes.finish(
                outcome
                    .as_ref()
                    .err()
                    .map_or(SdkError::Closed, SdkError::duplicate),
            );
            (outcome, pending)
        };
        exit_tx.send_replace(Some(outcome));
        if let Some(pending) = pending {
            pending.deliver().await;
        }
    });
}

fn virtual_outcome(
    exit_code: Option<i32>,
    stdout: crate::process::supervisor::StdoutResult,
    stderr_tail: &Mutex<StderrTail>,
    routes: &crate::process::Routes,
) -> ControlResult {
    if let Some(error) = &routes.terminal {
        return Err(error.duplicate());
    }
    let tail_error = match stdout {
        Ok(()) => None,
        Err(StdoutFailure::Tail(error)) => Some(error),
        Err(StdoutFailure::Fatal(error)) => return Err(error),
    };
    let expected_failed_turn =
        exit_code == Some(1) && routes.end_session_acknowledged && routes.last_result_failed;
    if exit_code != Some(0) && !expected_failed_turn {
        let stderr = crate::lock_unpoisoned(stderr_tail).snapshot();
        return Err(SdkError::from_exit(exit_code, stderr));
    }
    tail_error.map_or(Ok(()), Err)
}
