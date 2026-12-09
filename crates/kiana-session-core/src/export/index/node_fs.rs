//! 导出读写的 Node 文件系统错误文案。

/// Node fs 错误发生在哪个系统调用上（决定 `error.message` 的后缀）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FsSyscall {
    /// `open(path, ...)`：`"<code>: <description>, open '<path>'"`。
    Open,
    /// `write(fd, ...)`：`"<code>: <description>, write"`（没有路径）。
    Write,
    /// `read(fd, ...)`：`"<code>: <description>, read"`（没有路径）。
    Read,
}

/// Node `fs` 错误文案：`"<CODE>: <description>, <syscall> ['<path>']"`。
///
/// Node 的 fs 错误是 errno 名 + libuv 的 `uv_strerror` 描述 + 出错的系统调用（open 带
/// 引号路径）；TS 的 CLI 会把 `error.message` 原样打印成 `Error: ENOENT: …`。Rust 的
/// [`std::io::Error`] Display 只有 `"No such file or directory (os error 2)"`，因此在
/// fs 边界按 Node 的形态重建；用 [`std::io::Error::new`] 保留 `kind()`，无法映射时
/// 回退原错误。
pub(super) fn node_fs_error(
    path: &str,
    error: std::io::Error,
    syscall: FsSyscall,
) -> std::io::Error {
    let Some((code, description)) = node_error_code_and_description(&error) else {
        return error;
    };
    let message = match syscall {
        FsSyscall::Open => format!("{code}: {description}, open '{path}'"),
        FsSyscall::Write => format!("{code}: {description}, write"),
        FsSyscall::Read => format!("{code}: {description}, read"),
    };
    std::io::Error::new(error.kind(), message)
}

/// Node `fs.writeFileSync(path, data, "utf8")`。
///
/// 分两步以复刻 Node 的错误文案：`open(2)` 失败带 `open '<path>'`，`write(2)` 失败
/// 只写 `write`（例如 `/dev/full` 的 `ENOSPC: no space left on device, write`）。
/// Node 的 `writeFileSync` 也先 open 再 write（close 错误忽略）。
///
/// 以 create + truncate 打开，整份覆盖：旧文件更长时不会残留尾部字节。
pub(super) fn node_write_file_sync(path: &str, contents: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .map_err(|error| node_fs_error(path, error, FsSyscall::Open))?;
    file.write_all(contents.as_bytes())
        .map_err(|error| node_fs_error(path, error, FsSyscall::Write))
}

/// `SessionManager::open` 暴露的读侧 fs 错误按 Node 文案重建。
///
/// TS 的实现是 `openSync` + `readSync`：打开失败是 `open '<path>'`，对目录 `readSync`
/// 失败是 `EISDIR: illegal operation on a directory, read`（without path）。Rust 的
/// `io::Error` 只保留 errno，因此 EISDIR 归到 read，其余归到 open。
pub(super) fn node_session_read_error(path: &str, error: std::io::Error) -> std::io::Error {
    let syscall = if error.kind() == std::io::ErrorKind::IsADirectory {
        FsSyscall::Read
    } else {
        FsSyscall::Open
    };
    node_fs_error(path, error, syscall)
}

/// errno → libuv `uv_strerror()` 的 `(code, description)`。
fn node_error_code_and_description(error: &std::io::Error) -> Option<(&'static str, &'static str)> {
    if let Some(mapped) = node_open_errno(error.raw_os_error()) {
        return Some(mapped);
    }
    // 非 Linux（或无法拿到 errno）时按可移植的 `ErrorKind` 兜底。
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::NotFound => Some(("ENOENT", "no such file or directory")),
        ErrorKind::PermissionDenied => Some(("EACCES", "permission denied")),
        ErrorKind::IsADirectory => Some(("EISDIR", "illegal operation on a directory")),
        ErrorKind::NotADirectory => Some(("ENOTDIR", "not a directory")),
        ErrorKind::AlreadyExists => Some(("EEXIST", "file already exists")),
        ErrorKind::StorageFull => Some(("ENOSPC", "no space left on device")),
        ErrorKind::ReadOnlyFilesystem => Some(("EROFS", "read-only file system")),
        ErrorKind::FileTooLarge => Some(("EFBIG", "file too large")),
        ErrorKind::TooManyLinks => Some(("EMLINK", "too many links")),
        ErrorKind::ResourceBusy => Some(("EBUSY", "resource busy or locked")),
        ErrorKind::CrossesDevices => Some(("EXDEV", "cross-device link not permitted")),
        _ => None,
    }
}

/// Linux errno → libuv `uv_strerror()` 文案（open/write/read 共用同一张表）。
#[cfg(target_os = "linux")]
fn node_open_errno(errno: Option<i32>) -> Option<(&'static str, &'static str)> {
    Some(match errno? {
        1 => ("EPERM", "operation not permitted"),
        2 => ("ENOENT", "no such file or directory"),
        5 => ("EIO", "i/o error"),
        13 => ("EACCES", "permission denied"),
        16 => ("EBUSY", "resource busy or locked"),
        17 => ("EEXIST", "file already exists"),
        18 => ("EXDEV", "cross-device link not permitted"),
        20 => ("ENOTDIR", "not a directory"),
        21 => ("EISDIR", "illegal operation on a directory"),
        22 => ("EINVAL", "invalid argument"),
        23 => ("ENFILE", "file table overflow"),
        24 => ("EMFILE", "too many open files"),
        26 => ("ETXTBSY", "text file is busy"),
        27 => ("EFBIG", "file too large"),
        28 => ("ENOSPC", "no space left on device"),
        30 => ("EROFS", "read-only file system"),
        31 => ("EMLINK", "too many links"),
        32 => ("EPIPE", "broken pipe"),
        36 => ("ENAMETOOLONG", "name too long"),
        40 => ("ELOOP", "too many symbolic links encountered"),
        122 => ("EDQUOT", "disk quota exceeded"),
        _ => return None,
    })
}

#[cfg(not(target_os = "linux"))]
fn node_open_errno(_errno: Option<i32>) -> Option<(&'static str, &'static str)> {
    None
}

/// Write an offline export without truncating an input reached through an alias.
pub(super) fn write_offline_export(
    source: &std::fs::File,
    path: &str,
    contents: &str,
) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, Write as _};

    let open_error = |error| node_fs_error(path, error, FsSyscall::Open);
    let write_error = |error| node_fs_error(path, error, FsSyscall::Write);
    let mut output = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(open_error)?;
    // Compare the opened files before modifying either one. Path comparisons alone miss hard links.
    if same_file(source, &output).map_err(open_error)? {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            format!("Export output refers to the input session file: {path}"),
        ));
    }
    if output.metadata().map_err(open_error)?.is_file() {
        output.set_len(0).map_err(write_error)?;
    }
    output.write_all(contents.as_bytes()).map_err(write_error)
}

#[cfg(unix)]
fn same_file(left: &std::fs::File, right: &std::fs::File) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;

    let left = left.metadata()?;
    let right = right.metadata()?;
    Ok(left.dev() == right.dev() && left.ino() == right.ino())
}

#[cfg(windows)]
fn same_file(left: &std::fs::File, right: &std::fs::File) -> std::io::Result<bool> {
    use std::os::windows::io::AsRawHandle as _;

    #[derive(Default)]
    #[repr(C)]
    struct FileInformation {
        attributes: u32,
        creation_time: [u32; 2],
        last_access_time: [u32; 2],
        last_write_time: [u32; 2],
        volume_serial: u32,
        size_high: u32,
        size_low: u32,
        link_count: u32,
        index_high: u32,
        index_low: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(
            file: std::os::windows::io::RawHandle,
            information: *mut FileInformation,
        ) -> i32;
    }
    let identity = |file: &std::fs::File| {
        let mut information = FileInformation::default();
        // SAFETY: the two arguments are a live file handle and writable storage for the result.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok((
            information.volume_serial,
            information.index_high,
            information.index_low,
        ))
    };
    Ok(identity(left)? == identity(right)?)
}

#[cfg(not(any(unix, windows)))]
fn same_file(left: &std::fs::File, right: &std::fs::File) -> std::io::Result<bool> {
    // Without file identity, conservatively reject outputs with matching metadata.
    let left = left.metadata()?;
    let right = right.metadata()?;
    Ok(left.len() == right.len() && left.modified()? == right.modified()?)
}
