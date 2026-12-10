//! 桌面进程入口，启动原生界面或运行配置和主机冒烟检查。
//!
//! # 这个 crate 解决什么问题
//! 客户端启动和无窗口检查共享同一个二进制，打包后可以用相同入口定位和检查主机。
//!
//! # 在系统中的位置
//! 用户从桌面系统或终端启动此进程，界面走 `kiana_desktop_shell` 的 Tauri 运行时。
//! `--smoke` 交给 `kiana_desktop_shell::smoke` 校验内置配置，并可探测指定主机二进制。
//!
//! # 核心概念与类型
//! `Mode::Desktop` 持有 `HostLaunchOptions`，接受主机路径和工作区覆盖。`Mode::Smoke`
//! 只接收可选主机路径，结果以 JSON 和 `ExitCode` 交给调用方。
//!
//! # 一次典型调用
//! `main` 初始化 stderr tracing 并解析原生参数。界面模式启动后端子进程并进入 Tauri
//! 事件循环。冒烟模式运行检查，将结果写入 stdout 后退出。
//!
//! # 边界与失败模式
//! 重复、缺值或不受支持的参数导致退出码 2。界面模式缺少 `tauri-runtime` 特性或
//! 初始化失败时返回失败。冒烟失败同样返回失败，并输出带错误的 JSON。
//!
//! # 阅读顺序
//! 先读 `parse_args` 和 `main`，再按模式看 `launch_desktop` 或 `kiana_desktop_shell::smoke`。

use std::{ffi::OsString, path::PathBuf, process::ExitCode};

use kiana_desktop_shell::live_backend::HostLaunchOptions;
use kiana_json::js_object::stringify;
use serde_json::json;

enum Mode {
    Desktop(HostLaunchOptions),
    Smoke(Option<PathBuf>),
}

const USAGE: &str = "usage: kiana-desktop-shell [--host-bin PATH] [--workspace PATH]\n       kiana-desktop-shell --smoke [--host-bin PATH]";

fn parse_args(args: &[OsString]) -> Result<Mode, &'static str> {
    let mut index = 0;
    let mut smoke = false;
    let mut options = HostLaunchOptions::default();
    while index < args.len() {
        match args[index].to_str() {
            #[cfg(target_os = "macos")]
            Some(arg) if arg.starts_with("-psn_") => index += 1,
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
            Some("--workspace") => {
                let value = next_value(args, &mut index)?;
                if options.workspace.is_some() {
                    return Err(USAGE);
                }
                options.workspace = Some(PathBuf::from(value));
            }
            _ => return Err(USAGE),
        }
    }
    if smoke {
        if options.workspace.is_some() {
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
    kiana_desktop_core::init_stderr_tracing();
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
    let backend = LiveHostBackend::start_with_daemon(options)?;
    runtime::run(Box::new(backend)).map_err(|error| error.to_string())
}

#[cfg(not(feature = "tauri-runtime"))]
fn launch_desktop(_options: HostLaunchOptions) -> Result<(), String> {
    Err("GUI requires the tauri-runtime feature".into())
}

#[cfg(target_os = "macos")]
#[test]
fn accepts_launch_services_process_serial_number() {
    assert!(matches!(
        parse_args(&["-psn_0_1234".into()]),
        Ok(Mode::Desktop(_))
    ));
}
