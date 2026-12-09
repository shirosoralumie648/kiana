//! Process entry point for the Kiana local host.
//!
//! Installs stderr tracing and delegates to [`kiana_host::run`] for argument
//! parsing, transport selection, and the returned process status. The host
//! library owns service initialization and shutdown, and the selected transport
//! owns protocol output.

#![deny(clippy::print_stdout)]

fn main() -> std::process::ExitCode {
    kiana_core::tracing_init::init_stderr_tracing();
    kiana_host::run()
}
