use super::Outcome;
use super::metadata::info;
use crate::errors::Failure;
use crate::sys;
use serde_json::Value;
use std::fs::File;
use std::io::{self, Read};

/// Open a regular file for positional reads; directories fail with `EISDIR`, other non-regular files with
/// `NOT_REGULAR`, and with `no_follow` a final symbolic link with `SYMLINK`.
///
/// 这是 `openBinaryReader` 的实现：先打开，**再用同一个句柄的 fstat 判定类型**（而不是对路径另行 lstat），
/// 使类型判定与后续读取针对同一个已打开对象。
///
/// - `sys::open_reader` 在 Unix 上带 `O_NONBLOCK`，FIFO 不会把 worker 线程卡在 `open` 上；`no_follow` 时带
///   `O_NOFOLLOW`，最后一段是符号链接会得到 `SYMLINK`（见 sys/unix.rs）。Windows 没有 `O_NOFOLLOW`，平台层
///   先 `symlink_metadata` 预检查再打开，因此这个拒绝不是原子的（见 sys/windows.rs）。
/// - 目录报 `EISDIR`；FIFO、设备、socket 等非常规文件报 `NOT_REGULAR`。客户端把 `NOT_REGULAR` 映射为
///   `invalid` 文件错误（见 kiana-tools::remote 的 `to_file_error`），不会为它切换读取方式。
/// - 返回 `(File, info)`，`info` 来自同一个句柄的元数据，供客户端直接使用。
/// - 错误 syscall：打开阶段是 `open`，取元数据阶段是 `fstat`。
pub fn open_reader(path: &str, no_follow: bool) -> Outcome<(File, Value)> {
    let file = sys::open_reader(path, no_follow)?;
    let metadata = file
        .metadata()
        .map_err(|error| Failure::io(&error, "fstat", path))?;
    // 给客户端的错误文案沿用 Node 的 readFile：目录是 "illegal operation on a directory, read"。
    if metadata.is_dir() {
        return Err(
            Failure::new("EISDIR", "EISDIR: illegal operation on a directory, read").path(path),
        );
    }
    if !metadata.is_file() {
        return Err(Failure::new("NOT_REGULAR", "Not a regular file").path(path));
    }
    let info = info(path, &metadata);
    Ok((file, info))
}

/// Up to `length` bytes at `offset`; fewer only at the end of the file.
///
/// 从 `offset` 开始读最多 `length` 字节；循环到读满或 `read_at` 返回 0（EOF）为止，因此常规文件只在末尾出现
/// 短读。`Interrupted`（EINTR）重试，其他错误按 syscall `read` 报出。
///
/// 使用平台层的定位读（Unix 的 `pread`，Windows 的 `seek_read`），**不改变文件的当前偏移**，所以同一句柄上
/// 的多个定位读不会互相挪动游标。复杂度 O(length)，只分配一个 `length` 字节的缓冲区；调用方已把 `length`
/// 限制在 `MAX_PAYLOAD` 以内（见 main.rs 的 `pread` 分支）。
pub fn pread(file: &File, path: &str, offset: u64, length: usize) -> Outcome<Vec<u8>> {
    let invalid_offset =
        || Failure::new("EINVAL", "pread range exceeds supported file offsets").path(path);
    offset
        .checked_add(length.saturating_sub(1) as u64)
        .filter(|last| i64::try_from(*last).is_ok())
        .ok_or_else(invalid_offset)?;
    let mut buffer = vec![0u8; length];
    let mut filled = 0;
    while filled < length {
        let position = offset
            .checked_add(filled as u64)
            .ok_or_else(invalid_offset)?;
        match sys::read_at(file, &mut buffer[filled..], position) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(Failure::io(&error, "read", path)),
        }
    }
    buffer.truncate(filled);
    Ok(buffer)
}

/// Up to `length` bytes from the current position: one `read` call, as Node's `readFile` makes for files of unknown
/// size (FIFOs, devices).
///
/// 与 `pread` 的区别：这里**只调用一次** `read`，短读不代表 EOF。典型用途是以 `mode: "read"` 打开的非普通
/// 文件（FIFO、字符设备等）：这些对象没有固定大小，一次能读多少取决于当时可用的数据。调用方需要更多数据时
/// 应再次请求，而不是假设一次请求就能读满。
///
/// `Interrupted` 会重试；其他错误按 syscall `read` 报出。调用方传入的 `file` 以 `&File` 接收，但内部仍是
/// `Read for &File` 的实现，读取会推进共享的文件偏移。
pub fn read(mut file: &File, path: &str, length: usize) -> Outcome<Vec<u8>> {
    let mut buffer = vec![0u8; length];
    loop {
        match file.read(&mut buffer) {
            Ok(read) => {
                buffer.truncate(read);
                return Ok(buffer);
            }
            // 信号中断不算失败：重试一次，避免把 EINTR 泄漏给客户端。
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(Failure::io(&error, "read", path)),
        }
    }
}
