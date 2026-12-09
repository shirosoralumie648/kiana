#![deny(clippy::print_stdout)]

//! The stdio control-plane and local HTTP host.
//!
//! The desktop starts the local HTTP host as a sidecar. IDE and command-line
//! clients can also use the host's stdio control and ACP modes. The process
//! selects a transport from its command-line arguments, builds services for the
//! selected workspace, and supervises the session until shutdown.
//!
//! [`run`] dispatches commands parsed by `cli`. The `lifecycle` and `runtime`
//! modules own transport startup and shutdown. `http` serves desktop clients,
//! `ide` handles IDE integration, and `wp21` serves the control-plane protocol.
//! The `sessions` module supplies session construction and attachment.
//!
//! Startup failures go to diagnostics on stderr. Each transport owns its
//! protocol output, and session behavior lives in the session and server crates.

mod cli;
#[cfg(unix)]
mod dual_client_fixture;
mod http;
mod ide;
mod lifecycle;
pub mod logging;
mod runtime;
mod schema;
mod sessions;
mod sys;
mod wp21;

use std::fmt;
use std::io::{self, Write as _};
use std::process::ExitCode;

/// Parses the process arguments and runs the requested host mode.
///
/// Invalid arguments return exit code 2.
pub fn run() -> ExitCode {
    let command = match cli::parse(std::env::args_os().skip(1)) {
        Ok(command) => command,
        Err(error) => {
            write_cli_stderr(format_args!("{error}\n{}", cli::usage()));
            return ExitCode::from(2);
        }
    };
    match command {
        cli::Command::Help => {
            write_cli_stderr(format_args!("{}", cli::usage()));
            ExitCode::SUCCESS
        }
        cli::Command::Version => {
            write_cli_stderr(format_args!("kiana-host {}", env!("CARGO_PKG_VERSION")));
            ExitCode::SUCCESS
        }
        cli::Command::PrintSchema => report_io(schema::print()),
        cli::Command::DualClientFixture(path) => {
            #[cfg(unix)]
            {
                report_io(dual_client_fixture::run(&path))
            }
            #[cfg(not(unix))]
            {
                report_io(Err(std::io::Error::other(
                    "dual-client fixture requires Unix",
                )))
            }
        }
        cli::Command::Serve(options) => serve(options),
    }
}

fn serve(options: cli::Options) -> ExitCode {
    ExitCode::from(lifecycle::run(options))
}

fn report_io(result: io::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            write_cli_stderr(format_args!("{error}"));
            ExitCode::FAILURE
        }
    }
}

fn write_cli_stderr(args: fmt::Arguments<'_>) {
    if let Err(error) = writeln!(io::stderr().lock(), "{args}")
        && error.kind() != io::ErrorKind::BrokenPipe
    {
        panic!("failed printing to stderr: {error}");
    }
}
