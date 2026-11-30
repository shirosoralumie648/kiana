use std::{ffi::OsString, path::PathBuf, process::ExitCode};

use kiana_json::js_object::stringify;
use serde_json::json;

enum Mode {
    Desktop,
    Smoke(Option<PathBuf>),
}

fn parse_args(args: &[OsString]) -> Result<Mode, &'static str> {
    match args {
        [] => Ok(Mode::Desktop),
        [flag] if flag == "--smoke" => Ok(Mode::Smoke(None)),
        [flag, option, bin] if flag == "--smoke" && option == "--host-bin" && !bin.is_empty() => {
            Ok(Mode::Smoke(Some(PathBuf::from(bin))))
        }
        _ => Err("usage: kiana-desktop-shell [--smoke [--host-bin PATH]]"),
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match parse_args(&args) {
        Ok(Mode::Smoke(bin)) => match kiana_desktop_shell::smoke::run(bin.as_deref()) {
            Ok(report) => {
                println!("{}", stringify(&report));
                ExitCode::SUCCESS
            }
            Err(message) => {
                println!("{}", stringify(&json!({"ok": false, "error": message})));
                ExitCode::FAILURE
            }
        },
        Ok(Mode::Desktop) => match launch_desktop() {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("{message}");
                ExitCode::FAILURE
            }
        },
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}

#[cfg(feature = "tauri-runtime")]
fn launch_desktop() -> Result<(), String> {
    use kiana_desktop_shell::commands::{DisconnectedBackend, runtime};
    runtime::run(Box::new(DisconnectedBackend)).map_err(|error| error.to_string())
}

#[cfg(not(feature = "tauri-runtime"))]
fn launch_desktop() -> Result<(), String> {
    Err("GUI requires the tauri-runtime feature".into())
}
