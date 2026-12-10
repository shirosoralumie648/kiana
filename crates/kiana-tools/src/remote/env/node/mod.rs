//! Local implementation of the filesystem and shell contracts.

mod filesystem;
mod io;
mod paths;
mod readers;
mod shell;

use std::collections::HashSet;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::remote::context::{AbortSignal, Context};
use async_trait::async_trait;
use indexmap::IndexMap;
use kiana_json::format_js_number;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::remote::env::decode::StreamDecoder;
use crate::remote::env::line_scan::LineScanner;
use crate::remote::env::node_watch::NodeFileWatcher;
pub use crate::remote::env::node_watch::NodeWatchOptions; // TS: `export type { NodeWatchOptions }`
use crate::remote::env::path::{posix, win32};
use crate::remote::env::{
    BinaryReader, CreateDirOptions, CreateTempFileOptions, DirPage, DirReader, ExecutionError,
    ExecutionErrorCode, FileContent, FileError, FileErrorCode, FileInfo, FileKind, FileSystem,
    FileWatcher, LineRange, LineScan, OpenBinaryReaderOptions, ReadTextLinesOptions, RemoveOptions,
    Shell, ShellCommand, ShellExecOptions, ShellExecResult, ShellOutputInfo, ShellOutputStream,
    TextLine, TextLineReader, WatchCallback, WatchTarget,
};

const MAX_TIMEOUT_MS: f64 = 2_147_483_647.0;
const MAX_TIMEOUT_SECONDS: f64 = MAX_TIMEOUT_MS / 1000.0;
/// 子进程退出后再等多久让 stdout/stderr 排空（TS 的 `EXIT_STDIO_GRACE_MS`）。
///
/// 主循环的结束条件要求退出状态已到**且**两个输出流都已 EOF，因此收到退出状态后
/// 仍会继续收数据；这里给这段排空窗口一个上限：到期仍未 EOF 就 abort 读取任务、
/// 放弃剩余输出，避免管道迟迟不关闭时 `exec` 永远等下去。
const EXIT_STDIO_GRACE_MS: u64 = 100;
/// 单个 `BinaryReader.read` 的最大块，避免巨大的 `length` 一次分配过多。
const BINARY_READ_CHUNK: usize = 1024 * 1024;
/// `TextLineReader` / `scanLines` 的读取块（源码里是局部 64 KiB，**不是** 1 MiB）。
const TEXT_CHUNK: usize = 64 * 1024;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
/// Node 的 `windowsHide: true`（libuv `UV_PROCESS_WINDOWS_HIDE_CONSOLE` → `CREATE_NO_WINDOW`）。
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Node 的 `detached: true`（libuv `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`）。
#[cfg(windows)]
const DETACHED_PROCESS: u32 = 0x0000_0008;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

use io::{
    abort_result, cancellable_io, closed_result, file_info_from_metadata, io_error_cause,
    panic_message, path_exists, resolve_timeout_ms, spawn_error_message, symlink_refused,
    to_file_error_io_between, to_file_error_io_fd,
};
pub(in crate::remote) use io::{file_error_code_for, node_io_message, to_file_error_io};
use paths::{
    platform_basename, platform_dirname, platform_join, platform_resolve, process_cwd,
    resolve_path, temp_dir,
};
use readers::{NodeBinaryReader, NodeDirReader, NodeTextLineReader};
use shell::kill_process_tree;

/// `new NodeExecutionEnv(options)` 的选项。
///
/// 所有字段都可省略（`Default`）；`From<String>` / `From<&str>` 等价于
/// [`NodeEnvOptions::new`]。`cwd` 可以是相对路径——`resolve_path` 会以
/// `process.cwd()` 为基准解析，而不是把相对 `cwd` 再前置一次。
///
/// ```ignore
/// NodeExecutionEnv::new(NodeEnvOptions { cwd, ..Default::default() })
/// NodeExecutionEnv::new(NodeEnvOptions::new(cwd))
/// NodeExecutionEnv::new(cwd)
/// ```
#[derive(Debug, Clone, Default)]
pub struct NodeEnvOptions {
    /// 当前工作目录。
    pub cwd: String,
    /// 显式的 bash 路径。
    pub shell_path: Option<String>,
    /// 构造时固定的环境变量（在 `process.env` 之上、每次调用的 `options.env` 之下）。
    ///
    /// 这一层只在继承被打开（`inheritEnv != Some(false)`）时生效；调用方显式关闭继承
    /// 时，它与 `process.env` 一起被丢弃，只剩每次调用给的 `env`。
    pub shell_env: Option<IndexMap<String, String>>,
    /// 文件监视选项。
    pub watch: Option<NodeWatchOptions>,
}

impl NodeEnvOptions {
    /// 只给出 cwd 的选项。
    pub fn new(cwd: impl Into<String>) -> Self {
        NodeEnvOptions {
            cwd: cwd.into(),
            ..Default::default()
        }
    }
}

impl From<String> for NodeEnvOptions {
    fn from(cwd: String) -> Self {
        NodeEnvOptions::new(cwd)
    }
}

impl From<&str> for NodeEnvOptions {
    fn from(cwd: &str) -> Self {
        NodeEnvOptions::new(cwd)
    }
}

/// `NodeExecutionEnv`：本地文件系统与 shell。
///
/// 一个实例代表一块文件命名空间加一组固定的 shell 配置：
/// - `cwd` 是初始工作目录；`cwd_override` 支持 trait 的 `set_cwd`（内部可变性，旧值
///   通过 `Box::leak` 保活）。
/// - `shell_path` / `shell_env` 来自构造选项，决定字符串命令用哪个 shell、固定注入
///   哪些环境变量。
/// - `watch_options` 原样转交给 `NodeFileWatcher`。
/// - `active_child_pids` 记录正在运行的直接子进程：`exec` spawn 成功后加入、收尾时
///   移除，[`NodeExecutionEnv::cleanup`] 据此终止整条命令。
///
/// 实例本身不持有后台任务的句柄：`exec` spawn 的读取任务在收尾时 abort，等待任务在
/// 送出退出状态后自然结束，stdin 写入任务是写完自行结束的 detached 任务，没有需要
/// join 的句柄。但丢弃实例**不会**自动杀死已经在跑的子进程；需要终止时显式调用
/// `cleanup`。
pub struct NodeExecutionEnv {
    cwd: String,
    cwd_override: Mutex<Option<&'static str>>,
    shell_path: Option<String>,
    shell_env: Option<IndexMap<String, String>>,
    watch_options: NodeWatchOptions,
    active_child_pids: Mutex<HashSet<u32>>,
    #[cfg(test)]
    spill_temp_file: Option<Arc<dyn Fn() -> Result<String, FileError> + Send + Sync>>,
}

impl std::fmt::Debug for NodeExecutionEnv {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NodeExecutionEnv")
            .field("cwd", &self.cwd())
            .finish_non_exhaustive()
    }
}

impl NodeExecutionEnv {
    /// `new NodeExecutionEnv({ cwd, shellPath?, shellEnv?, watch? })`。
    ///
    /// 参数用 `impl Into<NodeEnvOptions>`，所以可以直接传 [`NodeEnvOptions`]、`String`
    /// 或 `&str`（后两者只设置 `cwd`）。
    pub fn new(options: impl Into<NodeEnvOptions>) -> Self {
        let options = options.into();
        NodeExecutionEnv {
            cwd: options.cwd,
            cwd_override: Mutex::new(None),
            shell_path: options.shell_path,
            shell_env: options.shell_env,
            watch_options: options.watch.unwrap_or_default(),
            active_child_pids: Mutex::new(HashSet::new()),
            #[cfg(test)]
            spill_temp_file: None,
        }
    }

    /// `id`：每个本地环境看到同一份文件；常量值固定为 `node:local`。
    pub const ID: &'static str = "node:local";

    /// 杀死该环境仍在运行的所有命令（`FileSystem::cleanup` 与 `Shell::cleanup` 的共同实现）。
    ///
    /// 实现只做两件事：对 `active_child_pids` 的**当前快照**逐个调用
    /// `kill_process_tree`（Unix 先杀整个进程组，失败再回退单 pid；Windows 走
    /// `taskkill /F /T`），然后清空集合。它既不等待进程退出，也不等待正在进行的
    /// `exec` 收尾；被杀命令的 `exec` 在 Unix 上会拿到信号退出状态，在 Windows 上拿到
    /// `taskkill` 之后的普通退出码（`exit_status_code` 只取 `status.code()`），都按正常的
    /// `ShellExecResult` 返回（`tests/env_node.rs` 的
    /// `cleanup_terminates_active_shell_processes` 断言 `Ok`），而不是 `aborted` 错误。
    ///
    /// The registry lock serializes termination with reaping and PID removal.
    pub async fn cleanup(&self, _context: &dyn Context) {
        for pid in lock(&self.active_child_pids).drain() {
            kill_process_tree(Some(pid));
        }
    }
}

#[cfg(test)]
mod tests;
