use super::*;

/// libuv 的 errno → `(code, description)`。Node 的 fs 错误消息是
/// `"<CODE>: <description>, <syscall> '<path>'"`（双路径 syscall 是
/// `'<path>' -> '<dest>'`；已打开句柄上的 syscall 没有路径）。描述逐字来自 libuv
/// 的 `uv_strerror` 表。
#[cfg(unix)]
pub(super) fn node_errno(error: &std::io::Error) -> Option<(&'static str, &'static str)> {
    let code = error.raw_os_error()?;
    Some(match code {
        libc::EPERM => ("EPERM", "operation not permitted"),
        libc::ENOENT => ("ENOENT", "no such file or directory"),
        libc::ESRCH => ("ESRCH", "no such process"),
        libc::EINTR => ("EINTR", "interrupted system call"),
        libc::EIO => ("EIO", "i/o error"),
        libc::ENXIO => ("ENXIO", "no such device or address"),
        libc::EBADF => ("EBADF", "bad file descriptor"),
        libc::EAGAIN => ("EAGAIN", "resource temporarily unavailable"),
        libc::ENOMEM => ("ENOMEM", "not enough memory"),
        libc::EACCES => ("EACCES", "permission denied"),
        libc::EFAULT => ("EFAULT", "bad address in system call argument"),
        libc::EBUSY => ("EBUSY", "resource busy or locked"),
        libc::EEXIST => ("EEXIST", "file already exists"),
        libc::EXDEV => ("EXDEV", "cross-device link not permitted"),
        libc::ENODEV => ("ENODEV", "no such device"),
        libc::ENOTDIR => ("ENOTDIR", "not a directory"),
        libc::EISDIR => ("EISDIR", "illegal operation on a directory"),
        libc::EINVAL => ("EINVAL", "invalid argument"),
        libc::ENFILE => ("ENFILE", "file table overflow"),
        libc::EMFILE => ("EMFILE", "too many open files"),
        libc::ETXTBSY => ("ETXTBSY", "text file is busy"),
        libc::EFBIG => ("EFBIG", "file too large"),
        libc::ENOSPC => ("ENOSPC", "no space left on device"),
        libc::ESPIPE => ("ESPIPE", "invalid seek"),
        libc::EROFS => ("EROFS", "read-only file system"),
        libc::EMLINK => ("EMLINK", "too many links"),
        libc::EPIPE => ("EPIPE", "broken pipe"),
        libc::ENAMETOOLONG => ("ENAMETOOLONG", "name too long"),
        libc::ENOSYS => ("ENOSYS", "function not implemented"),
        libc::ENOTEMPTY => ("ENOTEMPTY", "directory not empty"),
        libc::ELOOP => ("ELOOP", "too many symbolic links encountered"),
        libc::EOVERFLOW => ("EOVERFLOW", "value too large for defined data type"),
        libc::EILSEQ => ("EILSEQ", "illegal byte sequence"),
        libc::ENOTSUP => ("ENOTSUP", "operation not supported on socket"),
        libc::ECONNABORTED => ("ECONNABORTED", "software caused connection abort"),
        libc::ECONNRESET => ("ECONNRESET", "connection reset by peer"),
        libc::ENOBUFS => ("ENOBUFS", "no buffer space available"),
        libc::EISCONN => ("EISCONN", "socket is already connected"),
        libc::ENOTCONN => ("ENOTCONN", "socket is not connected"),
        libc::ESHUTDOWN => ("ESHUTDOWN", "cannot send after transport endpoint shutdown"),
        libc::ETIMEDOUT => ("ETIMEDOUT", "connection timed out"),
        libc::ECONNREFUSED => ("ECONNREFUSED", "connection refused"),
        libc::EHOSTDOWN => ("EHOSTDOWN", "host is down"),
        libc::EHOSTUNREACH => ("EHOSTUNREACH", "host is unreachable"),
        _ => return None,
    })
}

/// Translate Win32 filesystem and process errors to the names and messages used by libuv.
#[cfg(windows)]
pub(super) fn node_errno(error: &std::io::Error) -> Option<(&'static str, &'static str)> {
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_BAD_EXE_FORMAT, ERROR_BAD_PATHNAME,
        ERROR_CANT_ACCESS_FILE, ERROR_CANT_RESOLVE_FILENAME, ERROR_CRC, ERROR_DIR_NOT_EMPTY,
        ERROR_DIRECTORY, ERROR_DISK_FULL, ERROR_ELEVATION_REQUIRED, ERROR_FILE_EXISTS,
        ERROR_FILE_NOT_FOUND, ERROR_FILENAME_EXCED_RANGE, ERROR_GEN_FAILURE,
        ERROR_HANDLE_DISK_FULL, ERROR_INVALID_DATA, ERROR_INVALID_DRIVE, ERROR_INVALID_FUNCTION,
        ERROR_INVALID_HANDLE, ERROR_INVALID_NAME, ERROR_INVALID_PARAMETER, ERROR_IO_DEVICE,
        ERROR_LOCK_VIOLATION, ERROR_NO_DATA, ERROR_NOT_SAME_DEVICE, ERROR_NOT_SUPPORTED,
        ERROR_PATH_NOT_FOUND, ERROR_PRIVILEGE_NOT_HELD, ERROR_SHARING_VIOLATION,
        ERROR_TOO_MANY_OPEN_FILES, ERROR_WRITE_PROTECT,
    };

    let Some(code) = error.raw_os_error() else {
        return match error.kind() {
            std::io::ErrorKind::IsADirectory => {
                Some(("EISDIR", "illegal operation on a directory"))
            }
            std::io::ErrorKind::NotADirectory => Some(("ENOTDIR", "not a directory")),
            _ => None,
        };
    };
    Some(match u32::try_from(code).ok()? {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_INVALID_DRIVE | ERROR_BAD_PATHNAME
        | ERROR_INVALID_NAME | ERROR_DIRECTORY => ("ENOENT", "no such file or directory"),
        ERROR_ACCESS_DENIED | ERROR_PRIVILEGE_NOT_HELD => ("EPERM", "operation not permitted"),
        ERROR_ELEVATION_REQUIRED | ERROR_CANT_ACCESS_FILE => ("EACCES", "permission denied"),
        ERROR_INVALID_DATA | ERROR_INVALID_PARAMETER => ("EINVAL", "invalid argument"),
        ERROR_INVALID_FUNCTION => ("EISDIR", "illegal operation on a directory"),
        ERROR_INVALID_HANDLE => ("EBADF", "bad file descriptor"),
        ERROR_CRC | ERROR_GEN_FAILURE | ERROR_IO_DEVICE => ("EIO", "i/o error"),
        ERROR_TOO_MANY_OPEN_FILES => ("EMFILE", "too many open files"),
        ERROR_NO_DATA => ("EAGAIN", "resource temporarily unavailable"),
        ERROR_FILE_EXISTS | ERROR_ALREADY_EXISTS => ("EEXIST", "file already exists"),
        ERROR_DIR_NOT_EMPTY => ("ENOTEMPTY", "directory not empty"),
        ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL => ("ENOSPC", "no space left on device"),
        ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION => ("EBUSY", "resource busy or locked"),
        ERROR_NOT_SAME_DEVICE => ("EXDEV", "cross-device link not permitted"),
        ERROR_WRITE_PROTECT => ("EROFS", "read-only file system"),
        ERROR_FILENAME_EXCED_RANGE => ("ENAMETOOLONG", "name too long"),
        ERROR_CANT_RESOLVE_FILENAME => ("ELOOP", "too many symbolic links encountered"),
        ERROR_NOT_SUPPORTED => ("ENOTSUP", "operation not supported on socket"),
        ERROR_BAD_EXE_FORMAT => ("EFTYPE", "inappropriate file type or format"),
        _ => return None,
    })
}

#[cfg(not(any(unix, windows)))]
pub(super) fn node_errno(_error: &std::io::Error) -> Option<(&'static str, &'static str)> {
    None
}

/// `toFileError` 的错误码映射：只识别 ENOENT/EACCES/EPERM/ENOTDIR/EISDIR/EINVAL，
/// 其余 errno（包括 ENOSYS、ENOTSUP、ELOOP）都落到 `unknown`。
pub(in crate::remote) fn file_error_code_for(error: &std::io::Error) -> FileErrorCode {
    match node_errno(error).map(|(code, _)| code) {
        Some("ENOENT") => FileErrorCode::NotFound,
        Some("EACCES" | "EPERM") => FileErrorCode::PermissionDenied,
        Some("ENOTDIR") => FileErrorCode::NotDirectory,
        Some("EISDIR") => FileErrorCode::IsDirectory,
        Some("EINVAL") => FileErrorCode::Invalid,
        _ => file_error_code_for_kind(error),
    }
}

fn file_error_code_for_kind(error: &std::io::Error) -> FileErrorCode {
    match error.kind() {
        std::io::ErrorKind::NotFound => FileErrorCode::NotFound,
        std::io::ErrorKind::PermissionDenied => FileErrorCode::PermissionDenied,
        std::io::ErrorKind::NotADirectory => FileErrorCode::NotDirectory,
        std::io::ErrorKind::IsADirectory => FileErrorCode::IsDirectory,
        std::io::ErrorKind::InvalidInput => FileErrorCode::Invalid,
        _ => FileErrorCode::Unknown,
    }
}

/// Node 的 fs 错误消息（`<CODE>: <description>, <syscall> '<path>'`）。
///
/// 未知 errno 回退到 `io::Error` 的 Display（Node 对 libuv 未知的 errno 用
/// `"Unknown system error -N"`；两者都只出现在极端的 I/O 失败下）。
pub(in crate::remote) fn node_io_message(
    error: &std::io::Error,
    syscall: &str,
    path: Option<&str>,
    dest: Option<&str>,
) -> String {
    let Some((code, description)) = node_errno(error) else {
        return error.to_string();
    };
    match (path, dest) {
        (Some(path), Some(dest)) => {
            format!("{code}: {description}, {syscall} '{path}' -> '{dest}'")
        }
        (Some(path), None) => format!("{code}: {description}, {syscall} '{path}'"),
        (None, _) => format!("{code}: {description}, {syscall}"),
    }
}

/// 把 `io::Error` 复制成可克隆的 `cause`：只保留 `ErrorKind` 与 Display 文本，
/// `raw_os_error()` 不会保留（错误消息已由调用方按 Node 格式生成）。
pub(super) fn io_error_cause(error: &std::io::Error) -> Arc<dyn std::error::Error + Send + Sync> {
    Arc::new(std::io::Error::new(error.kind(), error.to_string()))
}

/// `child_process.spawn` 失败时的消息。
///
/// Node 只把 EACCES/EAGAIN/EMFILE/ENFILE/ENOENT 作为异步 `error` 事件发出，消息是
/// `spawn <file> <CODE>`；其余错误（例如 cwd 不是目录时的 `ENOTDIR`）在 `spawn` 调用里同步
/// 抛出 `new ErrnoException(err, 'spawn')`，消息是 `spawn <CODE>`，**没有文件名**。
pub(super) fn spawn_error_message(program: &str, error: &std::io::Error) -> String {
    let Some((code, _)) = node_errno(error) else {
        return error.to_string();
    };
    if matches!(code, "EACCES" | "EAGAIN" | "EMFILE" | "ENFILE" | "ENOENT") {
        format!("spawn {program} {code}")
    } else {
        format!("spawn {code}")
    }
}

/// `toFileError(error, fallbackPath)`：消息带 syscall 与路径，`path` 字段取该路径。
pub(in crate::remote) fn to_file_error_io(
    error: &std::io::Error,
    syscall: &str,
    path: Option<&str>,
) -> FileError {
    file_error_from_io(error, syscall, path, None, path)
}

/// 双路径 syscall（`rename`）：消息里两个路径都出现，`path` 字段是源路径（Node 的
/// `nodeError.path`）。
pub(in crate::remote) fn to_file_error_io_between(
    error: &std::io::Error,
    syscall: &str,
    source: &str,
    destination: &str,
) -> FileError {
    file_error_from_io(
        error,
        syscall,
        Some(source),
        Some(destination),
        Some(source),
    )
}

/// 已打开句柄上的 syscall（`read`/`write`/`fstat`/`fsync`/`ftruncate`）：Node 的错误消息
/// 没有路径，`toFileError` 用调用方给的 fallback 路径填 `path`。
pub(in crate::remote) fn to_file_error_io_fd(
    error: &std::io::Error,
    syscall: &str,
    fallback_path: Option<&str>,
) -> FileError {
    file_error_from_io(error, syscall, None, None, fallback_path)
}

pub(super) fn file_error_from_io(
    error: &std::io::Error,
    syscall: &str,
    message_path: Option<&str>,
    dest: Option<&str>,
    path: Option<&str>,
) -> FileError {
    let mut file_error = FileError::new(
        file_error_code_for(error),
        node_io_message(error, syscall, message_path, dest),
    )
    .with_cause(io_error_cause(error));
    if let Some(path) = path {
        file_error = file_error.with_path(path);
    }
    file_error
}

pub(super) fn aborted_error(path: Option<&str>) -> FileError {
    let file_error = FileError::new(FileErrorCode::Aborted, "aborted");
    match path {
        Some(path) => file_error.with_path(path),
        None => file_error,
    }
}

/// `abortResult(signal, path)`：已中止 → `Err(FileError("aborted", "aborted", path))`。
pub(super) fn abort_result<T>(
    signal: &Option<AbortSignal>,
    path: Option<&str>,
) -> Option<Result<T, FileError>> {
    if signal.as_ref().is_some_and(AbortSignal::is_aborted) {
        Some(Err(aborted_error(path)))
    } else {
        None
    }
}

pub(super) fn closed_result<T>(what: &str, path: &str) -> Result<T, FileError> {
    Err(FileError::new(FileErrorCode::Invalid, format!("{what} is closed")).with_path(path))
}

/// `fs.readFile`/`fs.writeFile` 的 `signal`：进行中的 I/O 被取消时，Node 的 `readFile`/
/// `writeFile` 以 `AbortError`（"The operation was aborted"）拒绝，`toFileError` 把它变成
/// `FileError("aborted", …)` 并用调用方的 fallback 路径填 `path`。
///
/// `select!` 用 `biased`，取消分支先被轮询：若取消与 I/O 完成同时就绪，返回的是
/// `aborted`，不会把刚完成的结果交出去。
pub(super) async fn cancellable_io<T>(
    future: impl std::future::Future<Output = Result<T, FileError>>,
    signal: &Option<AbortSignal>,
    path: &str,
) -> Result<T, FileError> {
    match signal {
        Some(signal) => {
            tokio::select! {
                biased;
                _ = signal.token().cancelled() => Err(FileError::new(
                    FileErrorCode::Aborted,
                    "The operation was aborted",
                )
                .with_path(path)),
                result = future => result,
            }
        }
        None => future.await,
    }
}

/// `resolveTimeoutMs`：秒 → 毫秒，`timeout * 1000` 不做取整（`0.0015` → `1.5` ms）。
///
/// 非有限值、`<= 0`、超过 `MAX_TIMEOUT_MS` 三种情况都返回 `timeout` 错误码（不是
/// `unknown`）；错误文案是当前稳定契约，改动需同步测试（测试只断言其中的 "Invalid timeout"）。
pub(super) fn resolve_timeout_ms(timeout: Option<f64>) -> Result<Option<f64>, ExecutionError> {
    let Some(timeout) = timeout else {
        return Ok(None);
    };
    if !timeout.is_finite() || timeout <= 0.0 {
        return Err(ExecutionError::new(
            ExecutionErrorCode::Timeout,
            "Invalid timeout: must be a finite number of seconds",
        ));
    }
    let timeout_ms = timeout * 1000.0;
    if timeout_ms > MAX_TIMEOUT_MS {
        return Err(ExecutionError::new(
            ExecutionErrorCode::Timeout,
            format!(
                "Invalid timeout: maximum is {} seconds",
                format_js_number(MAX_TIMEOUT_SECONDS)
            ),
        ));
    }
    Ok(Some(timeout_ms))
}

/// `fileKindFromStats`。
pub(super) fn file_kind_from_metadata(metadata: &std::fs::Metadata) -> Option<FileKind> {
    let file_type = metadata.file_type();
    if file_type.is_file() {
        Some(FileKind::File)
    } else if file_type.is_dir() {
        Some(FileKind::Directory)
    } else if file_type.is_symlink() {
        Some(FileKind::Symlink)
    } else {
        None
    }
}

/// `stats.mtimeMs`：保留小数毫秒；时间早于 `UNIX_EPOCH` 时返回负数（与 JS Date 的值
/// 一致），`modified()` 本身取不到时返回 0。
fn mtime_millis(metadata: &std::fs::Metadata) -> f64 {
    match metadata.modified() {
        Ok(modified) => match modified.duration_since(UNIX_EPOCH) {
            Ok(duration) => {
                duration.as_secs() as f64 * 1000.0 + duration.subsec_nanos() as f64 / 1_000_000.0
            }
            Err(error) => {
                -(error.duration().as_secs() as f64 * 1000.0
                    + error.duration().subsec_nanos() as f64 / 1_000_000.0)
            }
        },
        Err(_) => 0.0,
    }
}

/// `fileInfoFromStats`：不支持的条目类型（FIFO、socket 等）返回 `invalid`。
///
/// 调用方对它的处理不同：`NodeDirReader::next` / `list_dir` 跳过该条，而直接调用
/// `fileInfo` 的环境方法会把错误原样返回。
pub(super) fn file_info_from_metadata(
    path: &str,
    metadata: &std::fs::Metadata,
) -> Result<FileInfo, FileError> {
    let Some(kind) = file_kind_from_metadata(metadata) else {
        return Err(
            FileError::new(FileErrorCode::Invalid, "Unsupported file type").with_path(path),
        );
    };
    Ok(FileInfo {
        name: platform_basename(path),
        path: path.to_owned(),
        kind,
        size: metadata.len(),
        mtime_ms: mtime_millis(metadata),
    })
}

pub(super) fn symlink_refused(
    path: &str,
    cause: Option<Arc<dyn std::error::Error + Send + Sync>>,
) -> FileError {
    let error = FileError::new(FileErrorCode::Invalid, "Refusing to follow a symbolic link")
        .with_path(path);
    match cause {
        Some(cause) => error.with_cause(cause),
        None => error,
    }
}

/// 路径存在性检查；`metadata` 会跟随符号链接，因此断链返回 `false`。
pub(super) async fn path_exists(path: &str) -> bool {
    tokio::fs::metadata(path).await.is_ok()
}
pub(super) fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
        })
        .unwrap_or_else(|| "callback failed".to_owned())
}
