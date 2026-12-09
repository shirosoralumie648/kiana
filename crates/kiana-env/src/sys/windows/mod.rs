//! `sys/windows/`：Windows 平台层，逐条跟随 libuv（`src/win/error.c`、`src/win/process.c`、`src/win/fs.c`）
//! 与 Node 的 `child_process`。
//!
//! TS 源：packages/env/daemon/src/sys/windows.rs（原 daemon 本身就是 Rust；逐字移植）。
//! 覆盖：`GetLastError` 错误名表、`CreateFileW` 模式映射、`quote_argument`、`child_environment`、
//! `search_path`、Job Object、`=C:` 盘符工作目录、`GetFileInformationByHandle`。
//! Windows, following libuv (`src/win/error.c`, `src/win/process.c`, `src/win/fs.c`) and Node's `child_process`.
//!
//! # 为什么单独成模块
//! Windows 的系统调用与 POSIX 差异很大（路径分隔符、错误码、`CreateFileW` 的打开模式、
//! 没有 `fork`/`exec`、没有进程组信号），而守护进程仍要对齐 Node/libuv 在 Windows 上的
//! 行为。本模块是 `cfg(windows)` 下唯一的平台实现，其他平台不会编译它，因此其中的单元
//! 测试也只在 Windows 目标上运行。
//!
//! # 进程生命周期
//! 1. `configure` 把每个参数经 `quote_argument` 转义后用 `raw_arg` 拼进命令行，并按 libuv 的
//!    规则生成排序、去重、补齐必需变量后的环境块。
//! 2. exec 在恢复子进程执行前将其加入独立 Job，PTY 在创建时绑定独立 Job。Job 设置
//!    `KILL_ON_JOB_CLOSE`，最后一个 Job 句柄关闭时，系统会结束其中所有进程。
//! 3. `read_pipe` 用阻塞 `read` 读管道；收尾时 `interrupt_reader` 用 `CancelSynchronousIo`
//!    打断阻塞读，让读线程能看到 `stop` 并关闭管道。
//! 4. 取消或断线通过 Job 句柄结束进程树。
//!
//! # 注意事项
//! - `open_reader` 的符号链接检查是先查后开，不是原子的，只能拒绝检查时已是链接的路径；
//! - 路径统一以 UTF-16 传给 Win32，`wide` 拒绝内嵌 NUL 字节；
//! - 所有 `unsafe` 块都注明了句柄所有权、缓冲区长度与调用期间的生命周期前提，改动时不得
//!   删除这些前提说明。

mod command;
mod environment;
mod errors;
mod filesystem;
mod process;

pub use command::{
    default_shell, login_bash_config, login_shell, login_shell_config, quote_argument,
    resolve_program, shell_config,
};
pub(crate) use environment::environment_block;
pub use environment::{drive_cwds, home, tmpdir};
pub use errors::os_error_name;
pub use filesystem::{
    PATH_SEPARATOR, identity, mkdtemp, mtime, open, open_reader, path_identity, raw_name, read_at,
    read_dir, realpath, remove_file, rename,
};
pub use process::{
    Job, Pipe, configure, exit_code, join_pipe_thread, read_pipe, spawn, write_stdin,
};

#[cfg(test)]
mod tests;
