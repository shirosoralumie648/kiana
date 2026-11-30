use std::{ffi::OsString, path::PathBuf, process::ExitCode};

use kiana_desktop_shell::live_backend::HostLaunchOptions;
use kiana_json::js_object::stringify;
use serde_json::json;

enum Mode {
    Desktop(HostLaunchOptions),
    Smoke(Option<PathBuf>),
}

const USAGE: &str = "usage: kiana-desktop-shell [--host-bin PATH] [--session PATH] [--workspace PATH] [--locale LOCALE]\n       kiana-desktop-shell --smoke [--host-bin PATH]";

fn parse_args(args: &[OsString]) -> Result<Mode, &'static str> {
    let mut index = 0;
    let mut smoke = false;
    let mut options = HostLaunchOptions::default();
    while index < args.len() {
        match args[index].to_str() {
            Some("--smoke") => {
                if smoke {
                    return Err(USAGE);
                }
                smoke = true;
                index += 1;
            }
            Some("--host-bin") => {
                let value = next_value(args, &mut index)?;
                if options.host_bin.is_some() {
                    return Err(USAGE);
                }
                options.host_bin = Some(PathBuf::from(value));
            }
            Some("--session") => {
                let value = next_value(args, &mut index)?;
                if options.session.is_some() {
                    return Err(USAGE);
                }
                options.session = Some(PathBuf::from(value));
            }
            Some("--workspace") => {
                let value = next_value(args, &mut index)?;
                if options.workspace.is_some() {
                    return Err(USAGE);
                }
                options.workspace = Some(PathBuf::from(value));
            }
            Some("--locale") => {
                let value = next_value(args, &mut index)?;
                if options.locale.is_some() {
                    return Err(USAGE);
                }
                let locale = value.into_string().map_err(|_| USAGE)?;
                options.locale = Some(locale);
            }
            _ => return Err(USAGE),
        }
    }
    if smoke {
        if options.session.is_some() || options.workspace.is_some() || options.locale.is_some() {
            return Err(USAGE);
        }
        return Ok(Mode::Smoke(options.host_bin));
    }
    Ok(Mode::Desktop(options))
}

fn next_value(args: &[OsString], index: &mut usize) -> Result<OsString, &'static str> {
    let value = args.get(*index + 1).ok_or(USAGE)?;
    if value.is_empty() || value.to_str().is_some_and(|text| text.starts_with("--")) {
        return Err(USAGE);
    }
    *index += 2;
    Ok(value.clone())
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
        Ok(Mode::Desktop(options)) => match launch_desktop(options) {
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
fn launch_desktop(options: HostLaunchOptions) -> Result<(), String> {
    use kiana_desktop_shell::{commands::runtime, live_backend::LiveHostBackend};
    let backend = LiveHostBackend::start(options)?;
    runtime::run(Box::new(backend)).map_err(|error| error.to_string())
}

#[cfg(not(feature = "tauri-runtime"))]
fn launch_desktop(_options: HostLaunchOptions) -> Result<(), String> {
    Err("GUI requires the tauri-runtime feature".into())
}
