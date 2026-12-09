//! Process entry point for `kiana-rpc`, which selects stdio RPC by default.
//!
//! Handles standalone help and version flags, configures the process, and calls
//! `kiana_coding_agent::main` on a current-thread runtime. The library supplies
//! the RPC dispatcher and session services. This wrapper flushes process output
//! before returning, and tracing writes to stderr to preserve stdout framing.

use std::process::ExitCode;

use kiana_coding_agent::Output;
use kiana_coding_agent::cli::args::print_help;
use kiana_core::config::{APP_NAME, VERSION};

fn main() -> ExitCode {
    kiana_core::tracing_init::init_stderr_tracing();
    let mut args = vec!["--mode".to_owned(), "rpc".to_owned()];
    args.extend(
        std::env::args_os()
            .skip(1)
            .map(|argument| argument.to_string_lossy().into_owned()),
    );
    match &args[2..] {
        [arg] if matches!(arg.as_str(), "--version" | "-v") => {
            println!("{VERSION}");
            return ExitCode::SUCCESS;
        }
        [arg] if matches!(arg.as_str(), "--help" | "-h") => {
            print_help(None);
            return ExitCode::SUCCESS;
        }
        _ => {}
    }

    set_process_title(&format!("{APP_NAME}-rpc"));
    kiana_coding_agent::cli::setup::install_fatal_startup_panic_hook();
    // SAFETY: this entry point has not started any worker threads yet.
    unsafe {
        std::env::set_var("KIANA_CODING_AGENT", "true");
        std::env::set_var("AI_AGENT", "kiana");
        kiana_coding_agent::configure_offline_process(&args);
        kiana_coding_agent::ephemeral::EphemeralPolicy::configure_process(&args);
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("failed to build tokio runtime");
    let local = tokio::task::LocalSet::new();
    let code = local.block_on(&runtime, async move {
        let code = kiana_coding_agent::main(args, None).await;
        Output::process().flush().await;
        code
    });

    drop(local);
    runtime.shutdown_background();
    ExitCode::from(code as u8)
}

#[cfg(target_os = "linux")]
fn set_process_title(title: &str) {
    let _ = std::fs::write("/proc/self/comm", title);
}

#[cfg(not(target_os = "linux"))]
fn set_process_title(_title: &str) {}
