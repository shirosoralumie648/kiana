//! `main.ts`（1001 行）：启动编排、会话选择、模式分发、迁移调用。
//!
//! TS 源：`packages/coding-agent/src/main.ts`。规范：`spec/ca-cli.md` §2.4。
//!
//! # 退出策略
//!
//! TS 的 `main()` 在多处直接 `process.exit(code)` 或设置 `process.exitCode`。Rust 侧把
//! 这些路径统一成 [`CliExit`](crate::cli::setup::CliExit) 返回值：内部辅助函数返回 `Result<_, CliExit>`，
//! [`main`] 把结果折算成 `i32` 退出码；只有两个二进制入口（`src/main.rs` 与
//! `src/bin/kiana-rpc.rs`）真正调用 `std::process::exit`。这样 `create_session_manager`
//! 等辅助函数可以在测试进程内直接调用并断言退出码。
//!
//! # 输出纪律
//!
//! 所有用户可见字节都经 [`Output`](crate::cli::setup::Output)（`console.log` → [`Output::write_line_stdout`](crate::cli::setup::Output::write_line_stdout)，
//! `console.error` → [`Output::write_line_stderr`](crate::cli::setup::Output::write_line_stderr)）。stdout 被接管后普通输出会自动转写
//! stderr，与 TS 替换 `process.stdout.write` 的行为一致。
//!
//! # 一次启动的执行流程
//!
//! [`main`] 保留 TS `main()` 的线性流程，`run_main` 内的编号注释对应
//! `spec/ca-cli.md` §2.4.7 的步骤。整体可以分成五段：
//!
//! 1. **早期短路**：`auth`、包管理、单键配置与 `mcp` 命令都在解析普通参数之前直接返回，
//!    因此这些路径不会创建会话，也不会被后续参数校验影响。资源配置入口中，`packages`
//!    为正式名，`config` 为弃用别名。
//! 2. **参数与模式**：`parse_args` 的诊断先打印（存在 error 即退出），随后处理
//!    `--version` / `--export`，再按 `--mode`、`--print` 以及 stdin/stdout 是否为 TTY
//!    决定 `AppMode`（交互 / 打印 / JSON / RPC）。
//! 3. **启动准备**：迁移、启动设置与诊断、首次设置、主题覆盖、sessionDir 解析、会话
//!    选择（[`create_session_manager`]）。
//! 4. **运行期构建**：`create_runtime` 工厂负责项目信任、资源加载、model scope 与会话
//!    参数；它由 `create_agent_session_runtime` 调用，并会在后续会话替换
//!    （`switch_session` / `new_session` / `fork` / `import_from_jsonl`）时被再次调用。
//! 5. **分发**：`--help` / `--list-models` 先返回；其余读取管道 stdin、初始化主题，最后
//!    进入 RPC / Interactive / Print|Json 之一。
//!
//! # 设计原因与约束
//!
//! - **退出码是返回值而不是 `process::exit`**：`run_main` 统一用 [`CliResult`](crate::cli::setup::CliResult) 传播
//!   [`CliExit`](crate::cli::setup::CliExit)，这样 `create_session_manager` 等辅助函数能在测试进程内调用并断言退出码
//!   （见 `tests/session_id_readonly.rs`）；本模块自身不调用 `std::process::exit`，进程
//!   终止由两个二进制入口负责。
//! - **运行期上下文放进 `create_runtime` 闭包**：该工厂在初次创建与会话替换时都会被调用，
//!   因此每次调用都按值 clone `Args`/`Output`/路径列表，而信任缓存、trust store 与启动
//!   设置管理器通过 `Arc`/内部共享在多次调用之间保持一致（见 `CreateRuntimeCaptures`）。
//! - **`Output` 贯穿全程**：所有用户可见文本走同一通道，print/RPC 接管 stdout 后普通文本
//!   自动改道 stderr，协议字节独占 fd 1。
//!
//! # 注意事项
//!
//! - 二进制入口在线程启动前调用 [`configure_offline_process`] 设置离线环境变量。
//!   库入口 [`main`] 使用运行期离线开关，直接嵌入也能使用 `--offline`。
//! - `main` 必须在单线程 `tokio::task::LocalSet` 上运行：会话与扩展运行时是 `!Send` 的，
//!   两个二进制入口都如此。工厂闭包上的 `Arc` 只是冻结的工厂类型要求，不代表可跨线程。
//! - 本模块只做编排；会话、模型、资源加载的语义分别由 `kiana-session`、
//!   `kiana-config`、`kiana-resources` 实现。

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
mod remote_workspace;
mod runtime_models;
mod runtime_project;
mod runtime_services;
mod session_runtime;
mod session_selection;
mod startup_args;
mod startup_session;
mod stdin;
mod subcommands;
mod support;
#[cfg(test)]
mod tests;

pub use session_runtime::default_interactive_continuity;
pub use session_selection::create_session_manager;
pub(crate) use session_selection::{all_sessions_root, resolve_session_dir};
pub(crate) use support::is_truthy_env_flag;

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

/// [`main`] 的选项（TS `MainOptions`）。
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
/// 返回值是进程退出码（TS 的 `process.exitCode` 或 `process.exit` 的等价物）。
///
/// # 参数与返回值
///
/// `args` 不含程序名（对应 TS 的 `process.argv.slice(2)`）；`options` 只能追加扩展工厂。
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
pub async fn main(args: Vec<String>, options: Option<MainOptions>) -> i32 {
    let args = ProcessArgs(args);
    let (mut flags, command_args) = GlobalFlags::parse(&args);
    flags.offline |= offline_requested(&args);
    flags.ephemeral |= EphemeralPolicy::requested(&args);
    let _offline = flags.offline.then(OfflineOverride::enable);
    if let Some(code) = dispatch_top_level(command_args, flags).await {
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
    // 退出码是排障最常用的一条元数据。
    if !flags.ephemeral {
        kiana_config::logging::log(
            kiana_config::logging::LogLevel::Info,
            "kiana::app",
            &format!("exit code={code}"),
        );
    }
    code
}
