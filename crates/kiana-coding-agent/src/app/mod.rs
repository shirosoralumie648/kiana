//! 管理一次 CLI 调用的生命周期。嵌入方可在同一进程中多次调用 [`main`]。
//!
//! # 启动路径
//!
//! - `GlobalFlags` 先提取子命令前的全局开关。能独立运行的命令从
//!   `dispatch_top_level` 返回，无需创建会话。
//! - `bootstrap::run_main` 处理资源、认证和配置命令，然后为普通请求解析工作树、
//!   设置和会话。ACP 将工厂交给适配层，按工作区创建会话。
//! - 初次创建以及切换、导入或分叉会话都可能调用同一工厂。每次调用按目标目录
//!   重建运行期服务，信任缓存按目录共享。扩展与会话的线程归属由外层 `LocalSet` 保证。
//! - `modes` 先处理运行期元数据和守护进程，再按产品入口和输出协议分派。
//!
//! # 提前返回
//!
//! 内部辅助函数用 `CliExit` 结束当前分支，包括展示帮助、取消选择等成功退出。
//! [`main`] 将它折算为整数。启动方负责冲刷输出并返回进程状态，库函数不会为普通错误
//! 终止宿主进程。stdout 被协议接管时，诊断应通过 `Output` 写往 stderr。

use self::bootstrap::run_main;
use self::subcommands::{GlobalFlags, dispatch_top_level};
use crate::cli::args::parse_args;
use crate::ephemeral::{EphemeralPolicy, EphemeralSessionGuard, ProcessArgs};
use kiana_core::config::OfflineOverride;
use kiana_ext_api::types::InlineExtension;

mod account_auth;
mod acp_runtime;
mod auth_dispatch;
mod background;
mod bootstrap;
mod ephemeral_rpc;
mod ephemeral_terminal;
pub(crate) mod extension_host;
mod http_startup;
mod mcp_permissions;
mod modes;
mod permissions;
mod personal_desk;
mod remote_workspace;
mod resume_selection;
mod runtime_models;
mod runtime_project;
mod runtime_services;
mod session_handoff;
mod session_runtime;
mod session_selection;
mod skill_cli;
mod startup_args;
mod startup_session;
mod stdin;
mod subcommands;
mod support;
pub(crate) mod terminal_auto;
#[cfg(test)]
mod tests;
mod work_tui;

pub use session_runtime::default_interactive_continuity;
pub use session_selection::create_session_manager;
pub(crate) use session_selection::{all_sessions_root, resolve_session_dir};
pub(crate) use support::{MainThreadStallMonitor, is_truthy_env_flag};

fn offline_requested(args: &[String]) -> bool {
    (args.iter().any(|arg| arg == "--offline") && parse_args(args).offline)
        || is_truthy_env_flag(std::env::var("KIANA_OFFLINE").ok().as_deref())
}

/// Enable offline mode for a CLI process and its children when requested by `--offline` or
/// `KIANA_OFFLINE`. `args` excludes the binary name. Returns whether offline mode was requested.
///
/// # Safety
/// Call this from the single-threaded process entry point before starting any threads or creating
/// an async runtime. On platforms where environment mutation is unsafe, no other thread may read
/// or write the process environment during this call.
#[expect(
    clippy::disallowed_methods,
    reason = "启动最早期、尚未起线程/运行时，按 R09 环境注册表一次性设置 KIANA_OFFLINE 与 KIANA_SKIP_VERSION_CHECK"
)]
pub unsafe fn configure_offline_process(args: &[String]) -> bool {
    let (flags, _) = GlobalFlags::parse(args);
    let offline = flags.offline || offline_requested(args);
    if offline {
        // SAFETY: the caller guarantees exclusive access to the process environment.
        unsafe {
            std::env::set_var("KIANA_OFFLINE", "1");
            std::env::set_var("KIANA_SKIP_VERSION_CHECK", "1");
        }
    }
    offline
}

/// 为 [`main`] 提供调用方的扩展工厂，临时会话会跳过扩展加载。
///
/// `None` 与 `Some(MainOptions::default())` 等价：两者都只使用内置扩展。注入的工厂按
/// `extension_factories` 的顺序追加在内置扩展之后，并会被复制进每次 runtime 创建流程，
/// 因此同一个工厂可能在初次创建和后续会话替换中被调用多次。
#[derive(Default)]
pub struct MainOptions {
    /// 外部注入的扩展工厂（追加在内置扩展之后）。
    ///
    /// 列表会在每个 runtime 创建流程中 clone 一份；工厂自身需要能安全地重复调用。
    pub extension_factories: Vec<InlineExtension>,
}

/// `main(args, options)`：启动编排。
///
/// # 参数与返回值
///
/// `args` 从首个用户参数开始。`options` 只能追加扩展工厂。
/// 返回 0/1/2 等退出码，具体值由子命令与运行模式决定。本函数**不**调用
/// `std::process::exit`，也不返回 `Result`：错误路径由本模块或辅助函数打印文案后折算成
/// 非零退出码（例如失败的子命令、参数校验、会话打开错误都打印 `Error: ...`）。
///
/// # 副作用
///
/// - offline 模式（`--offline` 或真值 `KIANA_OFFLINE`）在本次调用期间禁用进程内联网启动操作。
///   并发启动操作也会看到该开关。二进制入口另用 [`configure_offline_process`] 配置子进程继承的环境；
/// - 非交互模式会接管 stdout（普通文本改道 stderr）；Print/Json 的正常分发分支在返回前
///   恢复，`--help`/`--list-models` 等提前返回的路径不会恢复接管状态；
/// - 会启动 tokio 任务（多处 15 秒超时、RPC 的 catalog 后台刷新），因此必须运行在
///   tokio 运行时上。
///
/// # 调用约束
///
/// 会话与扩展运行时是 `!Send` 的，两个二进制入口都在单线程
/// `tokio::task::LocalSet` 上调用本函数；嵌入方必须保持同样的线程模型。二进制入口在
/// 退出前还会 `await` 一次 `Output::process().flush()`；若嵌入方自行结束进程，应保持
/// 同样的冲刷纪律（见 `kiana_core::output_guard` 的模块文档：raw stdout 队列不冲刷
/// 就可能丢失未写出的字节）。
pub async fn main(mut args: Vec<String>, options: Option<MainOptions>) -> i32 {
    use crate::work_cli::auto::worker;
    let (_, tail) = GlobalFlags::parse(&args);
    if tail.first().is_some_and(|arg| arg == worker::ARG) {
        let offset = args.len() - tail.len();
        let output = crate::cli::setup::Output::process();
        let guard = match worker::Worker::enter(&tail[1..]) {
            Ok(Some(guard)) => guard,
            Ok(None) => {
                output
                    .write_line_stderr("Another worker or its recovery owns this work auto take.");
                return crate::work_cli::auto::WORK_HOME_BUSY;
            }
            Err(error) => {
                output.write_line_stderr(&error);
                return 1;
            }
        };
        let dir = std::path::PathBuf::from(&tail[1]);
        args.drain(offset..offset + 3);
        return guard.run(&dir, main_entry(args, options)).await;
    }
    main_entry(args, options).await
}

async fn main_entry(args: Vec<String>, options: Option<MainOptions>) -> i32 {
    let mut args = ProcessArgs(args);
    if let Err(message) = personal_desk::normalize(&mut args.0) {
        crate::cli::setup::Output::process().write_line_stderr(message);
        return 2;
    }
    let (mut flags, command_args) = GlobalFlags::parse(&args);
    flags.offline |= offline_requested(&args);
    flags.ephemeral |= EphemeralPolicy::requested(&args);
    let _offline = flags.offline.then(OfflineOverride::enable);
    let collect = !flags.no_config
        && !flags.ephemeral
        && !flags.offline
        && !args.iter().any(|s| s == "--no-config");
    crate::product::allow_crash_recording(collect);
    // Keep independent subcommands out of the interactive and print startup state.
    if let Some(code) = Box::pin(dispatch_top_level(command_args, flags)).await {
        return code;
    }
    let command_offset = args.len() - command_args.len();
    let run = Box::pin(run_main(args, command_offset, flags, options));
    let result = if flags.ephemeral {
        EphemeralSessionGuard::default().run(run).await
    } else {
        run.await
    };
    let code = match result {
        Ok(code) => code,
        Err(exit) => exit.code,
    };
    if collect {
        crate::product::flush().await;
    }
    // 退出码是排障最常用的一条元数据。
    if !flags.ephemeral {
        kiana_core::tracing::info!(target: "kiana::app", "exit code={code}");
    }
    code
}
