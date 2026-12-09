//! Process entry point for the Kiana local host.

#![deny(clippy::print_stdout)]

fn main() -> std::process::ExitCode {
    kiana_host::run()
}
