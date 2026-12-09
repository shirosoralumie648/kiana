//! Process entry point for the Kiana local host.

#![deny(clippy::print_stdout)]

fn main() -> std::process::ExitCode {
    kiana_core::tracing_init::init_stderr_tracing();
    kiana_host::run()
}
