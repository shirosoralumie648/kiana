//! Process entry point for `kiana`.
//!
//! Handles the standalone help and version flags. For a full run it configures
//! the process, starts the current-thread runtime, and dispatches through
//! `kiana_coding_agent::main`. The library chooses the interface and assembles the
//! session. This entry point keeps thread-local services on the owning thread
//! and flushes output before returning the process status.

use std::process::ExitCode;

use kiana_coding_agent::Output;
use kiana_coding_agent::cli::args::print_help;
use kiana_core::config::VERSION;

fn main() -> ExitCode {
    kiana_core::tracing_init::init_stderr_tracing();
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();

    // Plain CLI metadata requires no application state or runtime.
    match args.as_slice() {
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

    kiana_coding_agent::setup_cli();
    // SAFETY: this entry point has not started any worker threads yet.
    unsafe {
        std::env::set_var("KIANA_CODING_AGENT", "true");
        std::env::set_var("AI_AGENT", "kiana");
        kiana_coding_agent::configure_offline_process(&args);
        kiana_coding_agent::ephemeral::EphemeralPolicy::configure_process(&args);
    }

    // LocalSet keeps the non-Send session and JS engine on their owning thread.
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
    // A protocol client can leave stdin open after cancelling the session.
    runtime.shutdown_background();
    ExitCode::from(code as u8)
}
