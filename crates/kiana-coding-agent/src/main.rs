//! Route the installed aliases before any CLI, terminal or async runtime
//! setup. Host owns its own lifecycle, including its stdout protocol.

mod entrypoint;

use std::ffi::OsStr;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    kiana_core::tracing_init::init_stderr_tracing();
    let mut args = std::env::args_os();
    // current_exe() follows symbolic links, losing the requested frontend.
    let executable = args.next().unwrap_or_default();
    let name = Path::new(&executable).file_stem().unwrap_or_default();
    if name.eq_ignore_ascii_case("kiana-host") {
        return kiana_host::run_with_args(args);
    }
    if name.eq_ignore_ascii_case("kiana-rpc") {
        return entrypoint::run(args, true);
    }

    // These commands also work when extracting a release without its installer.
    let mut args = args.peekable();
    match args.peek().map(OsStr::new).and_then(OsStr::to_str) {
        Some("host") => kiana_host::run_with_args(args.skip(1)),
        Some("rpc") => entrypoint::run(args.skip(1), true),
        _ => entrypoint::run(args, false),
    }
}
