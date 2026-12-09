//! Set the daemon build version used by `--version` and `hello.version`.
//!
//! Source builds report the workspace package version. Release builds can
//! supply `KIANA_ENV_VERSION` to identify a separately packaged daemon.

fn main() {
    println!("cargo:rerun-if-env-changed=KIANA_ENV_VERSION");
    let version = std::env::var("KIANA_ENV_VERSION")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
    println!("cargo:rustc-env=KIANA_ENV_VERSION={version}");
}
