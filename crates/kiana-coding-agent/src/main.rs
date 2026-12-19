//! `kiana` 命令行的进程入口。
//!
//! # 这个 crate 解决什么问题
//! 统一初始化进程环境、运行时和输出，使应用层可以在同一个入口选择交互或无界面运行。
//!
//! # 在系统中的位置
//! Shell 启动此进程。`kiana_coding_agent::main` 负责选择应用模式和创建会话，
//! [`Output`] 负责进程输出的冲刷。
//!
//! # 核心概念与类型
//! 参数从 `OsString` 转为 `Vec<String>`。单线程 Tokio 运行时和 `LocalSet` 让会话与
//! JS 扩展服务留在所属线程。最终以 `ExitCode` 向启动方报告执行结果。
//!
//! # 一次典型调用
//! 初始化 stderr tracing 并读取参数。单独的帮助、版本参数直接返回。完整启动先设置
//! CLI 与进程策略，再进入 `LocalSet` 执行应用，等待输出冲刷后关闭运行时。
//!
//! # 边界与失败模式
//! CLI 仅在启动运行时前修改进程环境。运行时构建失败会 panic，应用退出值转为 `u8`。
//! 协议客户端取消后可能仍持有 stdin，运行时使用后台关闭来避免等待阻塞读操作。
//!
//! # 阅读顺序
//! 先看 `main` 的启动顺序，再跟到 `kiana_coding_agent::main` 和库内的 `app/modes.rs`。

use std::process::ExitCode;

use kiana_coding_agent::Output;
use kiana_coding_agent::cli::args::{print_full_help, print_help};
use kiana_core::config::VERSION;

fn main() -> ExitCode {
    kiana_core::tracing_init::init_stderr_tracing();
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();

    // Plain CLI metadata requires no application state or runtime.
    match args.as_slice() {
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

    kiana_coding_agent::setup_cli();
    // SAFETY: this entry point has not started any worker threads yet.
    unsafe {
        std::env::set_var("KIANA_CODING_AGENT", "true");
        std::env::set_var("AI_AGENT", "kiana");
        kiana_coding_agent::configure_offline_process(&args);
        kiana_coding_agent::ephemeral::EphemeralPolicy::configure_process(&args);
    }

    // LocalSet keeps the non-Send session and JS engine on their owning thread.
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
    // A protocol client can leave stdin open after cancelling the session.
    runtime.shutdown_background();
    ExitCode::from(code as u8)
}
