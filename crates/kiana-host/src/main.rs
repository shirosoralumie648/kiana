#![deny(clippy::print_stdout)]

fn main() -> std::process::ExitCode {
    // SAFETY: the binary has not started any threads. Resource loading honors this setting.
    unsafe { std::env::set_var("KIANA_OFFLINE", "1") };
    kiana_host::run()
}
