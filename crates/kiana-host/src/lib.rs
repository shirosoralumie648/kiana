#![deny(clippy::print_stdout)]

//! The stdio control-plane host.

mod cli;
#[cfg(unix)]
mod dual_client_fixture;
#[cfg(unix)]
mod lifecycle;
pub mod logging;
mod schema;

use std::process::ExitCode;

pub fn run() -> ExitCode {
    let command = match cli::parse(std::env::args_os().skip(1)) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("{error}\n{}", cli::USAGE);
            return ExitCode::from(2);
        }
    };
    match command {
        cli::Command::Help => {
            eprintln!("{}", cli::USAGE);
            ExitCode::SUCCESS
        }
        cli::Command::Version => {
            eprintln!("kiana-host {}", env!("CARGO_PKG_VERSION"));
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

#[cfg(unix)]
fn serve(options: cli::Options) -> ExitCode {
    ExitCode::from(lifecycle::run(options))
}

#[cfg(not(unix))]
fn serve(_: cli::Options) -> ExitCode {
    eprintln!("kiana-host requires Unix stdio and writer leases");
    ExitCode::FAILURE
}

fn report_io(result: std::io::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
