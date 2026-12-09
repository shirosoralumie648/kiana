use super::{Outcome, mkdir_recursive};
use crate::errors::Failure;
use crate::sys;
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

/// `writeFile`/`appendFile`: create missing parents like Node's recursive `mkdir`, then write. Returns the open file
/// for further chunks.
///
/// `append` 为 true 时用 `a`（追加、不存在则创建），否则用 `w`（创建并截断）；`parents` 为 true 时先按 Node 的
/// 递归 `mkdir` 规则补出父目录，为 false 时缺失父目录会在 `open` 阶段报 `ENOENT`。
///
/// 返回值是仍打开着的 `File`：`main.rs` 在 `keep: true` 时把它放进句柄表，后续 `writeChunk` 直接往这个句柄
/// 追加，避免重复打开路径。错误按发生阶段标为 `mkdir` / `open` / `write`，客户端据此区分失败原因。
pub fn write(path: &str, append: bool, parents: bool, content: &[u8]) -> Outcome<File> {
    // 只处理非空父路径（如相对路径 "a.txt" 没有目录部分）；根路径 "/" 不是空串，会进入 mkdir_recursive 并
    // 被“已存在的目录”分支接受。
    if let Some(parent) = Path::new(path)
        .parent()
        .filter(|_| parents)
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        mkdir_recursive(parent)
            .map_err(|error| Failure::io(&error, "mkdir", &parent.to_string_lossy()))?;
    }
    let mode = if append {
        sys::OpenMode::Append
    } else {
        sys::OpenMode::Write
    };
    let mut file = sys::open(path, mode).map_err(|error| Failure::io(&error, "open", path))?;
    file.write_all(content)
        .map_err(|error| Failure::io(&error, "write", path))?;
    Ok(file)
}

/// 以 `r+` 语义打开一个已存在的文件：可读可写，但不创建、不截断。
///
/// `truncate` 与 `fsync` 都必须“文件不存在就报 `ENOENT`”，所以不能用 `w`（会创建）；Node/libuv 对这两个
/// 操作也是先按 `r+` 打开，见 `sys::OpenMode::ReadWrite`。
pub(super) fn open_existing_for_write(path: &str) -> Outcome<File> {
    sys::open(path, sys::OpenMode::ReadWrite).map_err(|error| Failure::io(&error, "open", path))
}

/// `truncate`：把已存在文件截断或扩展到 `size` 字节；**不会创建**文件。
///
/// 打开失败按 syscall `open` 报错；`set_len` 失败按 libuv 的 `ftruncate` 报错（Node 的消息使用
/// `ftruncate` 而不是 `truncate`）。成功返回 `{}`。
pub fn truncate(path: &str, size: u64) -> Outcome<Value> {
    let file = open_existing_for_write(path)?;
    file.set_len(size)
        .map_err(|error| Failure::io(&error, "ftruncate", path))?;
    Ok(json!({}))
}

/// `fsync`：把已存在文件的脏页刷到存储；**不会创建**文件。
///
/// 先检查目标是不是目录：POSIX 不允许以写方式打开目录，直接打开会得到平台相关的错误；这里提前返回 Node 的
/// `EISDIR`，让 Windows 也报同一个 code。该错误带 `path` 但不带 `syscall`（下方测试锁定），因为它在发起
/// 系统调用之前就产生了。
/// 随后以 `r+` 打开并调用 `sync_all`：打开失败报 `open`，同步失败报 `fsync`。
pub fn fsync(path: &str) -> Outcome<Value> {
    // POSIX refuses to open a directory for writing; check first so Windows reports the same.
    if fs::metadata(path).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(Failure::new(
            "EISDIR",
            format!("EISDIR: illegal operation on a directory, open '{path}'"),
        )
        .path(path));
    }
    let file = open_existing_for_write(path)?;
    file.sync_all()
        .map_err(|error| Failure::io(&error, "fsync", path))?;
    Ok(json!({}))
}
