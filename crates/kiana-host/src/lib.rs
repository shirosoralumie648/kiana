#![deny(clippy::print_stdout)]
#![deny(missing_docs)]

//! 为桌面、IDE 与命令行客户端提供本地会话主机。
//!
//! # 这个 crate 解决什么问题
//! 将会话服务接到本地 HTTP 或标准输入输出，并集中处理初始化、信号和关停。桌面可以把
//! 主机作为随应用启动的子进程使用，IDE 则可通过标准输入输出接入 ACP。
//!
//! # 在系统中的位置
//! 二进制入口初始化 stderr 日志后调用 [`run`]。`kiana-session` 组装和持有会话，
//! `kiana-server` 提供协议服务。`http`、`ide` 与 `wp21` 对接各客户端。
//!
//! # 核心概念与类型
//! `cli` 的 `Command` 区分服务、帮助、版本、协议描述和调试 fixture，`Options` 携带
//! 传输选项、工作区及令牌环境变量名。`sessions` 负责创建或附着会话。
//!
//! # 一次典型调用
//! [`run`] 读取进程参数。服务命令进入 `lifecycle`，建立诊断和进程隔离，在单线程
//! Tokio 运行时的 `LocalSet` 上启动所选传输，收到退出信号或传输返回后清理子进程。
//!
//! # 边界与失败模式
//! 参数错误返回退出码 2。HTTP 启动需要从指定环境变量取得令牌，启动错误经 stderr
//! 诊断并返回失败。服务模式下 stdout 留给所选传输写协议输出。
//!
//! # 阅读顺序
//! 从 [`run`] 和 `cli` 看模式选择，沿 `lifecycle`、`sessions`、`runtime` 跟到选定传输。

mod cli;
#[cfg(unix)]
mod dual_client_fixture;
mod http;
mod ide;
mod lifecycle;
pub mod logging;
mod pm;
mod runtime;
mod schema;
mod sessions;
mod sys;
mod wp21;
pub mod xlsx_form_guard;

use std::fmt;
use std::io::{self, Write as _};
use std::process::ExitCode;

/// Parses the process arguments and runs the requested host mode.
///
/// Invalid arguments return exit code 2.
pub fn run() -> ExitCode {
    run_with_args(std::env::args_os().skip(1))
}

/// Run the same host when the caller already consumed its executable name
/// and optional subcommand. Paths must remain lossless on every platform.
pub fn run_with_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> ExitCode {
    let mut args = args.into_iter().peekable();
    if args.peek().is_some_and(|s| s == "pm") {
        return pm::start(args.skip(1));
    }
    let command = match cli::parse(args) {
        Ok(command) => command,
        Err(error) => {
            write_cli_stderr(format_args!("{error}\n{}", cli::usage()));
            return ExitCode::from(2);
        }
    };
    match command {
        cli::Command::Help => {
            write_cli_stderr(format_args!("{}", cli::usage()));
            ExitCode::SUCCESS
        }
        cli::Command::Version => {
            write_cli_stderr(format_args!("kiana-host {}", env!("CARGO_PKG_VERSION")));
            ExitCode::SUCCESS
        }
        cli::Command::PrintSchema => report_io(schema::print()),
        cli::Command::DualClientFixture(_path) => {
            #[cfg(unix)]
            {
                report_io(dual_client_fixture::run(&_path))
            }
            #[cfg(not(unix))]
            {
                report_io(Err(std::io::Error::other(
                    "dual-client fixture requires Unix",
                )))
            }
        }
        cli::Command::Serve(options) => serve(options),
    }
}

fn serve(options: cli::Options) -> ExitCode {
    ExitCode::from(lifecycle::run(options))
}

fn report_io(result: io::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            write_cli_stderr(format_args!("{error}"));
            ExitCode::FAILURE
        }
    }
}

fn write_cli_stderr(args: fmt::Arguments<'_>) {
    if let Err(error) = writeln!(io::stderr().lock(), "{args}")
        && error.kind() != io::ErrorKind::BrokenPipe
    {
        panic!("failed printing to stderr: {error}");
    }
}
