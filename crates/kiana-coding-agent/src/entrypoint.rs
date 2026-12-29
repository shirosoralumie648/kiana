//! Shared process startup for the ordinary executable and the developer RPC
//! target. The installer creates aliases of the first one in production.

use std::future::Future;
use std::process::ExitCode;

use kiana_coding_agent::Output;
use kiana_coding_agent::cli::args::{print_full_help, print_help};
use kiana_core::config::VERSION;

#[expect(
    clippy::disallowed_methods,
    reason = "启动最早期、尚未起线程/运行时，按 R09 环境注册表设置一次性进程环境；Linux 的 /proc/self/comm 是 procfs 伪文件，不能用临时文件加 rename 原子替换"
)]
pub(super) fn run(args: impl Iterator<Item = std::ffi::OsString>, rpc: bool) -> ExitCode {
    let mut args: Vec<String> = args
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    if !rpc {
        let index = usize::from(args.first().is_some_and(|s| s == "--offline"));
        if args.get(index).is_some_and(|s| s == "terminal") {
            args.remove(index);
            return match kiana_server::daemon::terminal_session::run(&args) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    Output::process().write_line_stderr(&format!("Kiana · 常驻终端 · {e}"));
                    ExitCode::FAILURE
                }
            };
        }
    }
    // Plain CLI metadata requires no application state or runtime.
    match args.as_slice() {
        [arg] if matches!(arg.as_str(), "--version" | "-v") => {
            Output::process().write_line_stdout(VERSION);
            return ExitCode::SUCCESS;
        }
        [arg] if arg == "--help=full" => {
            print_full_help();
            return ExitCode::SUCCESS;
        }
        [arg] if matches!(arg.as_str(), "--help" | "-h") => {
            print_help(None);
            return ExitCode::SUCCESS;
        }
        _ => {}
    }

    if rpc {
        #[cfg(target_os = "linux")]
        let _ = std::fs::write(
            "/proc/self/comm",
            format!("{}-rpc", kiana_core::config::APP_NAME),
        );
        kiana_coding_agent::cli::setup::install_fatal_startup_panic_hook();
        args.splice(0..0, ["--mode".into(), "rpc".into()]);
    } else {
        kiana_coding_agent::setup_cli();
    }
    // SAFETY: this entry point has not started any worker threads yet.
    unsafe {
        std::env::set_var("KIANA_CODING_AGENT", "true");
        std::env::set_var("AI_AGENT", "kiana");
        // A one-shot invocation shares the 15s connection budget with
        // startup, reporting and teardown. Reserve two seconds for these
        // phases. An explicit connection timeout always wins.
        if !rpc
            && args
                .iter()
                .take_while(|a| a.as_str() != "--")
                .any(|a| matches!(a.as_str(), "-p" | "--print"))
            && std::env::var_os("KIANA_HTTP_CONNECT_TIMEOUT_MS").is_none()
        {
            std::env::set_var("KIANA_HTTP_CONNECT_TIMEOUT_MS", "13000");
        }
        kiana_coding_agent::configure_offline_process(&args);
        kiana_coding_agent::ephemeral::EphemeralPolicy::configure_process(&args);
    }

    // LocalSet keeps the non-Send session and JS engine on their owning thread.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("failed to build tokio runtime");
    let local = tokio::task::LocalSet::new();
    let code = local.block_on(&runtime, application(args));

    drop(local);
    // A protocol client can leave stdin open after cancelling the session.
    runtime.shutdown_background();
    ExitCode::from(code as u8)
}

fn application(args: Vec<String>) -> impl Future<Output = i32> {
    // Pin the application before it passes by value through LocalSet and
    // Runtime::block_on. The latter only auto-boxes after receiving the future.
    let main = Box::pin(kiana_coding_agent::main(args, None));
    async move {
        let code = main.await;
        Output::process().flush().await;
        code
    }
}
