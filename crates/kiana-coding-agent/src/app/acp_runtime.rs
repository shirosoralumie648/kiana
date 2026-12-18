//! ACP 会话按编辑器请求的工作区创建。协议输出单独转发，避免混入普通 CLI 提示。

use crate::cli::setup::Output;
use kiana_config::settings::diagnostics::DiagnosticKind;
use kiana_core::output_guard;
use kiana_server::acp::run_acp_stdio;
use kiana_session::agent_session::AgentSession;
use kiana_session::agent_session_runtime::{
    AgentSessionRuntime, CreateAgentSessionRuntimeFactory, CreateAgentSessionRuntimeOptions,
    create_agent_session_runtime,
};
use kiana_session_core::session_manager::SessionManager;
use std::cell::RefCell;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio_util::sync::CancellationToken;

pub(super) async fn run_acp_mode(
    factory: CreateAgentSessionRuntimeFactory,
    agent_dir: &str,
    output: &Output,
) -> i32 {
    let _host = super::extension_host::host_handle();
    let runtimes = Rc::new(RefCell::new(Vec::new()));
    let sessions = Rc::clone(&runtimes);
    let agent_dir = agent_dir.to_owned();
    let cancel = CancellationToken::new();
    let (protocol_output, forward_output) = tokio::io::duplex(64 * 1024);
    let connection = run_acp_stdio(
        tokio::io::stdin(),
        protocol_output,
        cancel.clone(),
        move |cwd| {
            create_workspace_session(cwd, factory.clone(), agent_dir.clone(), sessions.clone())
        },
    );
    let serve = async {
        tokio::pin!(connection);
        tokio::select! {
            result = &mut connection => result.map(|()| 0),
            signal = tokio::signal::ctrl_c() => {
                cancel.cancel();
                let code = if let Err(error) = signal {
                    output.write_line_stderr(&format!("Error: ACP signal handler failed: {error}"));
                    1
                } else {
                    130
                };
                connection.await.map(|()| code)
            }
        }
    };
    let forward = async {
        let result = forward_protocol_output(forward_output).await;
        if result.is_err() {
            cancel.cancel();
        }
        result
    };
    let (result, forwarding) = tokio::join!(serve, forward);
    let completed = std::mem::take(&mut *runtimes.borrow_mut());
    for runtime in completed {
        runtime.dispose().await;
    }
    let delivered = match forwarding {
        Ok(()) => output_guard::try_flush_raw_stdout().await,
        Err(error) => Err(error),
    };
    output_guard::restore_stdout();
    if let Err(error) = delivered {
        output.write_line_stderr(&format!("Error: ACP output failed: {error}"));
        return 1;
    }
    result.unwrap_or_else(|error| {
        output.write_line_stderr(&format!("Error: ACP connection failed: {error}"));
        1
    })
}

async fn create_workspace_session(
    cwd: PathBuf,
    factory: CreateAgentSessionRuntimeFactory,
    agent_dir: String,
    runtimes: Rc<RefCell<Vec<AgentSessionRuntime>>>,
) -> Result<AgentSession, String> {
    if !cwd.is_absolute() {
        return Err("ACP working directory must be absolute".into());
    }
    let cwd = tokio::fs::canonicalize(cwd)
        .await
        .map_err(|error| format!("Cannot resolve ACP working directory: {error}"))?;
    if !cwd.is_dir() {
        return Err("ACP working directory must be a directory".into());
    }
    let cwd = cwd
        .into_os_string()
        .into_string()
        .map_err(|_| "ACP working directory must be valid UTF-8")?;
    let session_manager =
        SessionManager::in_memory(&cwd, None, None).map_err(|error| error.to_string())?;
    let _host = super::extension_host::require_host()?;
    // The CLI runtime factory resolves trust and permissions against this workspace.
    let runtime = create_agent_session_runtime(
        factory,
        CreateAgentSessionRuntimeOptions {
            cwd,
            agent_dir,
            session_manager,
            session_start_event: None,
        },
    )
    .await
    .map_err(|error| error.to_string())?;
    if let Some(error) = runtime
        .diagnostics()
        .into_iter()
        .find(|diagnostic| diagnostic.kind == DiagnosticKind::Error)
    {
        runtime.dispose().await;
        return Err(error.message);
    }
    let session = runtime.session();
    runtimes.borrow_mut().push(runtime);
    Ok(session)
}

async fn forward_protocol_output(input: impl AsyncRead + Unpin) -> io::Result<()> {
    let mut input = BufReader::new(input);
    let mut line = String::new();
    while input.read_line(&mut line).await? != 0 {
        output_guard::try_write_raw_stdout(&line)?;
        output_guard::try_flush_raw_stdout().await?;
        line.clear();
    }
    Ok(())
}
