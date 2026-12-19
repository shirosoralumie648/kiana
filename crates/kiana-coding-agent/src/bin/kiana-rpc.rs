//! `kiana-rpc` 进程入口，默认选择标准输入输出上的 RPC 模式。
//!
//! # 这个 crate 解决什么问题
//! 客户端可直接启动此二进制获得 RPC 会话。入口复用 CLI 的应用初始化和会话组装。
//!
//! # 在系统中的位置
//! RPC 客户端启动此进程。入口为 `kiana_coding_agent::main` 准备参数，应用层把会话
//! 交给 `kiana-server` 的 RPC 分发器。日志经 stderr 输出，保留 stdout 的协议行边界。
//!
//! # 核心概念与类型
//! 入口在参数前放入 `--mode rpc`。Tokio 单线程运行时与 `LocalSet` 驱动会话，
//! [`Output`] 冲刷进程输出，`ExitCode` 报告终局。
//!
//! # 一次典型调用
//! 先处理单独的帮助或版本参数。完整运行时设置进程标题和启动策略，再调用应用分派，
//! 等待输出冲刷后关闭运行时并返回退出码。
//!
//! # 边界与失败模式
//! Linux 写入 `/proc/self/comm` 失败时会继续启动，其他平台略过该步骤。运行时构建失败
//! 会 panic，应用返回的退出值会转换成 `u8`。后台关闭允许在客户端仍打开 stdin 时退出。
//!
//! # 阅读顺序
//! 从 `main` 跟到 `kiana_coding_agent::main`，再看应用模式分派和 `kiana-server` 的 `rpc_mode`。

use std::process::ExitCode;

use kiana_coding_agent::Output;
use kiana_coding_agent::cli::args::{print_full_help, print_help};
use kiana_core::config::{APP_NAME, VERSION};

fn main() -> ExitCode {
    kiana_core::tracing_init::init_stderr_tracing();
    let mut args = vec!["--mode".to_owned(), "rpc".to_owned()];
    args.extend(
        std::env::args_os()
            .skip(1)
            .map(|argument| argument.to_string_lossy().into_owned()),
    );
    match &args[2..] {
        [arg] if matches!(arg.as_str(), "--version" | "-v") => {
            println!("{VERSION}");
            return ExitCode::SUCCESS;
        }
        [arg] if arg == "--help=full" => {
            print_full_help();
            return ExitCode::SUCCESS;
        }
        [arg] if matches!(arg.as_str(), "--help" | "-h") => {
            print_help(None);
            return ExitCode::SUCCESS;
        }
        _ => {}
    }

    set_process_title(&format!("{APP_NAME}-rpc"));
    kiana_coding_agent::cli::setup::install_fatal_startup_panic_hook();
    // SAFETY: this entry point has not started any worker threads yet.
    unsafe {
        std::env::set_var("KIANA_CODING_AGENT", "true");
        std::env::set_var("AI_AGENT", "kiana");
        kiana_coding_agent::configure_offline_process(&args);
        kiana_coding_agent::ephemeral::EphemeralPolicy::configure_process(&args);
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("failed to build tokio runtime");
    let local = tokio::task::LocalSet::new();
    let code = local.block_on(&runtime, async move {
        let code = kiana_coding_agent::main(args, None).await;
        Output::process().flush().await;
        code
    });

    drop(local);
    runtime.shutdown_background();
    ExitCode::from(code as u8)
}

#[cfg(target_os = "linux")]
fn set_process_title(title: &str) {
    let _ = std::fs::write("/proc/self/comm", title);
}

#[cfg(not(target_os = "linux"))]
fn set_process_title(_title: &str) {}
