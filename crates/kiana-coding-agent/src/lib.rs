//! Kiana 命令行装配层，供 `kiana`、`kiana-rpc` 和嵌入式调用方启动会话。
//!
//! # 从哪里读起
//!
//! 1. 两个二进制先处理单独的帮助和版本请求。完整启动在创建线程前应用进程策略，
//!    再用单线程 Tokio 运行时和 `LocalSet` 驱动会话。扩展宿主和会话不要求 `Send`。
//! 2. [`main`] 先分派能独立返回的子命令。普通请求进入 `app/bootstrap.rs`，
//!    按工作树选择设置和会话，再交给运行时工厂装配项目资源、模型与工具。
//! 3. `app/modes/application.rs` 分两步处理请求。先选 Agent、PM 首页或已聚焦的 Work，
//!    再按输入输出协议交给终端、RPC 或无头服务。常规交互由 `agent_tui` 和个人工作台绘制，
//!    会话和工具执行都留在 Kiana 进程中。临时终端有自己的输入循环。
//!
//! # 进程边界
//!
//! 子命令提前结束和参数错误都可能经 [`CliExit`] 返回，退出码 0 也合法。
//! 嵌入方应等 [`Output`] 冲刷完毕再关闭运行时。二进制对普通返回值使用 `ExitCode`，
//! 启动期致命异常另由 panic hook 处理。
//!
//! 只需直接构造会话时，从 [`sdk_exports`] 阅读再导出类型。跨进程客户端见
//! `kiana-sdk`。进程调用链与各层维护责任见 `docs/wiki/04-runtime-flow.md`。

mod agent_tui;
pub mod app;
mod backup;
pub mod bun;
pub mod cli;
pub mod cloud_cli;
mod cloud_error;
mod codex_ui;
mod config_listing;
pub mod connect_cli;
pub mod credential_store_factory;
pub mod cron;
pub mod device_auth_cli;
pub mod doctor;
pub mod ephemeral;
mod executor;
mod flow_cli;
pub mod git_tools;
pub mod ide;
pub mod ide_cli;
mod import_cli;
pub mod install_context;
pub mod install_telemetry;
pub mod internal_docs;
pub mod memory_cli;
pub mod migrations;
pub mod ops_status;
pub mod package_manager_cli;
mod phone_remote;
mod pm_remote;
mod product;
pub mod protocol_cli;
pub mod sdk_exports;
pub mod self_update;
pub mod sessions_cli;
pub mod stats_cli;
pub mod sync_cli;
mod terminal_ui;
mod update_check;
pub mod web;
mod work_cli;
mod worktree_cli;

pub use app::{MainOptions, configure_offline_process, main};
pub use kiana_extensions::{HostExtensionRuntime, ensure_extension_runtime};
// 进程入口与库调用方共享输出和退出约定。
pub use cli::setup::{CliExit, Output, Style, setup_cli};
// 上面的显式再导出（`main`/`MainOptions` 等）优先于这里的 glob，二者不会冲突。
pub use crate::sdk_exports::*;

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;

    use sha2::{Digest, Sha256};

    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(hex, "{byte:02x}").expect("writing to a string succeeds");
    }
    hex
}
