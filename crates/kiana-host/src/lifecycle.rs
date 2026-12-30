//! Host process startup, protocol selection, signal handling, and service shutdown.

use std::cell::RefCell;
use std::fs::{self, File};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kiana_config::logging::LogLevel;
use tokio_util::sync::CancellationToken;

use crate::cli::{Options, Protocol};
use crate::logging::Diagnostics;
use crate::{sessions, sys, wp21};

// Leave time in the five-second shutdown window to close diagnostics and reap children.
const RPC_SHUTDOWN: Duration = Duration::from_millis(4400);
const LOG_FLUSH: Duration = Duration::from_millis(100);

#[expect(
    clippy::disallowed_methods,
    reason = "启动最早期、尚未起线程/运行时，按 R09 环境注册表清除一次性 token 环境并设置 KIANA_OFFLINE"
)]
pub(crate) fn run(options: Options) -> u8 {
    let token = std::env::var(&options.token_env)
        .ok()
        .filter(|value| !value.is_empty());
    // SAFETY: the host binary applies CLI environment changes before starting any threads.
    unsafe {
        std::env::remove_var(&options.token_env);
        if options.offline {
            std::env::set_var("KIANA_OFFLINE", "1");
        }
    }
    let Ok(stderr) = sys::stderr() else {
        return 1;
    };
    let token = match (&options.protocol, token) {
        (Protocol::Http { .. }, None) => {
            Diagnostics::new(stderr, None).write_level(
                LogLevel::Error,
                "HTTP mode requires a token in the configured environment variable",
            );
            return 1;
        }
        (Protocol::Wp21 { .. }, None) => match sys::random_token() {
            Ok(token) => Some(token),
            Err(error) => {
                Diagnostics::new(stderr, None).write_level(
                    LogLevel::Error,
                    &format!("cannot generate host token: {error}"),
                );
                return 1;
            }
        },
        (_, token) => token,
    };
    let diagnostics = Diagnostics::new(stderr, token.as_deref());
    diagnostics.install_panic_hook();
    match run_host(options, token, &diagnostics) {
        Ok(code) => code,
        Err(error) => {
            diagnostics.write_level(LogLevel::Error, &error.to_string());
            1
        }
    }
}

fn run_host(
    options: Options,
    token: Option<String>,
    diagnostics: &Arc<Diagnostics>,
) -> io::Result<u8> {
    let mut group = sys::ProcessGroup::isolate()?;
    let input = if matches!(options.protocol, Protocol::Http { .. }) {
        None
    } else {
        Some(sys::stdin()?)
    };
    let output = sys::stdout()?;
    let console = sys::redirect_console(diagnostics)?;
    kiana_core::output_guard::take_over_stdout();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut signals = {
        let _entered = runtime.enter();
        sys::ShutdownSignals::install()?
    };
    let local = tokio::task::LocalSet::new();
    let result = local.block_on(
        &runtime,
        supervise(options, token, diagnostics, input, output, &mut signals),
    );
    if let Err(error) = &result {
        diagnostics.write_level(LogLevel::Error, &error.to_string());
    }
    drop(local);
    group.reap();
    drop(console);
    runtime.block_on(diagnostics.flush(LOG_FLUSH));
    drop(signals);
    // A blocking read on inherited stdin can remain pending after a signal.
    runtime.shutdown_background();
    Ok(result.unwrap_or(1))
}

async fn supervise(
    options: Options,
    token: Option<String>,
    diagnostics: &Arc<Diagnostics>,
    input: Option<File>,
    output: File,
    signals: &mut sys::ShutdownSignals,
) -> io::Result<u8> {
    let started = Instant::now();
    let _extension_runtime = match kiana_extensions::ensure_extension_runtime() {
        Ok(guard) => Some(guard),
        Err(error) => {
            diagnostics.write_level(
                LogLevel::Warn,
                &format!("cannot initialize JS extension runtime: {error}"),
            );
            None
        }
    };
    diagnostics.write(&format!(
        "host startup step=extensions elapsed_ms={}",
        started.elapsed().as_millis()
    ));
    let cancel = CancellationToken::new();
    let connection = async {
        if cancel.is_cancelled() {
            return Ok(0);
        }
        match options.protocol {
            Protocol::Wp21 { session } => {
                let open = sessions::open_wp21(
                    &session,
                    options.cwd.as_deref(),
                    options.log.as_deref(),
                    options.no_extensions,
                    diagnostics,
                );
                let ready = tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Ok(0),
                    ready = open => ready?,
                };
                let Some((session_runtime, workspace_trusted)) = ready else {
                    return Ok(4);
                };
                wp21::serve(
                    session_runtime,
                    tokio::fs::File::from_std(input.expect("stdio input")),
                    output,
                    token.expect("stdio control plane always has a token"),
                    workspace_trusted,
                    cancel.clone(),
                    diagnostics,
                )
                .await
            }
            Protocol::Acp => {
                start_log(options.log, diagnostics);
                let cwd = options
                    .cwd
                    .as_deref()
                    .map(workspace_directory)
                    .transpose()?;
                serve_acp(
                    tokio::fs::File::from_std(input.expect("ACP stdin")),
                    tokio::fs::File::from_std(output),
                    &cancel,
                    cwd,
                    options.no_extensions,
                    diagnostics,
                )
                .await
            }
            Protocol::Http {
                listen,
                print_ready,
            } => {
                crate::http::serve(
                    options,
                    listen,
                    print_ready,
                    output,
                    token.expect("HTTP token was validated"),
                    &cancel,
                    diagnostics,
                )
                .await
            }
        }
    };
    serve_until_shutdown(connection, signals.recv(), &cancel, diagnostics).await
}

async fn serve_acp(
    input: tokio::fs::File,
    output: tokio::fs::File,
    cancel: &CancellationToken,
    cwd: Option<PathBuf>,
    no_extensions: bool,
    diagnostics: &Arc<Diagnostics>,
) -> io::Result<u8> {
    sessions::migrate()?;
    let agent_dir = kiana_core::config::get_agent_dir();
    let runtimes = Rc::new(RefCell::new(Vec::new()));
    let result = kiana_server::acp::run_acp_stdio(input, output, cancel.clone(), |requested| {
        let open = sessions::open_acp(
            requested,
            cwd.clone(),
            agent_dir.clone(),
            no_extensions,
            Arc::clone(diagnostics),
        );
        let runtimes = Rc::clone(&runtimes);
        async move {
            let runtime = open.await?;
            let session = runtime.session();
            runtimes.borrow_mut().push(runtime);
            Ok(session)
        }
    })
    .await;
    let runtimes = std::mem::take(&mut *runtimes.borrow_mut());
    // ACP keeps closed sessions resumable until disconnect. The owning runtimes
    // release the SDK cache-warmer slots when the connection ends.
    let cleanup = async {
        for runtime in runtimes {
            runtime.dispose().await;
        }
    };
    if tokio::time::timeout(Duration::from_secs(4), cleanup)
        .await
        .is_err()
    {
        diagnostics.write_level(LogLevel::Warn, "ACP session cleanup timed out");
    }
    result.map(|()| 0).map_err(io::Error::other)
}

async fn serve_until_shutdown(
    connection: impl Future<Output = io::Result<u8>>,
    signal: impl Future<Output = io::Result<u8>>,
    cancel: &CancellationToken,
    diagnostics: &Diagnostics,
) -> io::Result<u8> {
    tokio::pin!(connection);
    let code = tokio::select! {
        biased;
        code = signal => {
            diagnostics.write("host shutdown signal received");
            code
        }
        code = &mut connection => {
            match &code {
                Ok(0) => diagnostics.write("host connection closed"),
                Ok(code) => diagnostics.write_level(
                    LogLevel::Warn,
                    &format!("host connection ended code={code}"),
                ),
                Err(_) => {}
            }
            return code;
        }
    };
    cancel.cancel();
    if tokio::time::timeout(RPC_SHUTDOWN, connection)
        .await
        .is_err()
    {
        diagnostics.write_level(LogLevel::Warn, "protocol shutdown timed out");
    }
    code
}

pub(crate) fn workspace_directory(cwd: &Path) -> io::Result<PathBuf> {
    let cwd = fs::canonicalize(cwd)?;
    if !cwd.is_dir() {
        return Err(io::Error::other("working directory must be a directory"));
    }
    Ok(kiana_core::workspace_path::for_session(cwd))
}

pub(crate) fn start_log(path: Option<PathBuf>, diagnostics: &Arc<Diagnostics>) {
    if let Some(path) = path
        && let Err(error) = diagnostics.start_file_log(path)
    {
        diagnostics.write_level(LogLevel::Warn, &format!("cannot use host log: {error}"));
    }
}
