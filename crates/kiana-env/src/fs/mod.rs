//! `fs`：与 Node 语义对齐的文件操作（标准库不同之处见 docs/semantics.md）。
//!
//! TS 源：packages/env/daemon/src/fs.rs（原 daemon 本身就是 Rust；逐字移植）。
//! File operations with Node's semantics where the Rust standard library differs (docs/semantics.md).
//!
//! # 本模块在系统中的位置
//! `main.rs` 的 `dispatch` 把线协议里的文件操作（`lstat`、`write`、`truncate`、`fsync`、`rename`、`mkdir`、
//! `rm`、`mkdtemp`、`open`、`pread`、`fstat`、`readdir` 等）转成本模块的函数；返回的 JSON 与 payload 由
//! frame 层封帧回给客户端。本模块只封装“一次文件系统操作”的语义，不持有连接状态：句柄表、写入排队都在
//! `main.rs` 的 `Server` 中。
//!
//! # 为什么需要它（而不是直接调用 `std::fs`）
//! 客户端（Durable 的 `NodeExecutionEnv`）按 Node/libuv 的行为断言结果：错误码（`ENOENT`、`EEXIST`、
//! `ERR_FS_EISDIR` 等）、错误消息里的 syscall 名、递归 `mkdir` 的边角情况、`mkdtemp` 的后缀等。标准库在
//! 若干处与 Node 不同，因此这里逐个对齐；差异清单见 docs/semantics.md 的
//! “Rules the standard libraries do not follow”。
//!
//! # 主要流程
//! 1. `main.rs` 校验 JSON 字段（路径、偏移、长度等）后调用本模块的函数；
//! 2. 函数把 `io::Error` 经 `Failure::io` 转成 `{ code, message, syscall?, path? }`（错误文案由 errors.rs
//!    统一提供），或把元数据转成 `info` 结构；
//! 3. 成功时通常返回 `serde_json::Value`；`pread` / `read` 返回原始字节 `Vec<u8>`，需要继续读写文件的函数返回
//!    打开好的 `File`，由调用方放进句柄表。
//!
//! # 设计原因与约束
//! - 所有路径都是客户端解析好的绝对路径字符串；本模块不做 `~`、相对路径或 `file://` 展开
//!   （见 docs/semantics.md 的 “Split of work”）。
//! - 函数假定由 `main.rs` 的 worker 线程池调用。同一个 `File` 可能被多个线程使用：定位读（`pread`）不共享
//!   文件偏移；`writeChunk` 的顺序由 `main.rs` 的 `Serial` 保证，本模块不负责串行化。
//! - 错误消息里的 “lstat” 是 Node 的 syscall 名，不一定意味着这里真的调用了 `lstat(2)`；例如 `rm` 的预检查
//!   也用这个名字（见对应函数）。
//!
//! # 阅读顺序
//! `info` → `lstat` / `realpath` → `mkdir_recursive` / `mkdir` / `write` → `truncate` / `fsync` / `rename` /
//! `rm` / `mkdtemp` → `open_reader` / `pread` / `read` / `dir_entry`。

use crate::errors::Failure;

mod copy;
mod directory;
mod metadata;
mod paths;
mod reader;
mod writer;

pub use copy::copy;
pub use metadata::{info, lstat, lstat_batch, realpath};
pub use paths::{mkdir, mkdir_recursive, mkdtemp, rename, rm};
pub use reader::{open_reader, pread, read};
pub use writer::{fsync, truncate, write};

/// 本模块统一的返回类型：成功结果可以是 JSON 值、原始字节（`pread` / `read` 返回 `Vec<u8>`）或已打开的文件，
/// 失败是 Node 风格的 `Failure`。泛型 `T` 由各函数自行决定。
pub type Outcome<T> = Result<T, Failure>;

#[cfg(test)]
mod tests;
