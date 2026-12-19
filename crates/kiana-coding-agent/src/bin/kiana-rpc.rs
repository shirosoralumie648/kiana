//! Keep the developer Cargo target and its direct integration tests. Release
//! builds install the kiana-rpc alias of the multicall executable instead.

#[path = "../entrypoint.rs"]
mod entrypoint;

fn main() -> std::process::ExitCode {
    kiana_core::tracing_init::init_stderr_tracing();
    entrypoint::run(std::env::args_os().skip(1), true)
}
