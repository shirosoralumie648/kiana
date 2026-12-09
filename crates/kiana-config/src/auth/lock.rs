//! 跨进程文件锁。持锁期间保留文件句柄，进程退出时由内核释放。
//! 默认使用持久的 `<target>.lockfile`。旧版 `<target>.lock` 目录不参与新协议，
//! 因此无需删除陈旧或非空目录，也不会把新锁文件失效误判成旧锁回收。

use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use kiana_core::sleep::sleep;

pub const SYNC_MAX_ATTEMPTS: usize = 10;
pub const SYNC_RETRY_DELAY_MS: u64 = 20;
const ASYNC_WAIT_MS: u64 = 30_000;
const ASYNC_MAX_DELAY_MS: u64 = 1_000;

#[derive(Debug, Clone)]
pub struct LockOptions {
    /// 指定稳定的锁文件路径。默认路径为 `<target>.lockfile`。
    pub lockfile_path: Option<PathBuf>,
    /// 为默认锁路径解析目标符号链接。启用时目标必须已存在。
    pub realpath: bool,
    /// 异步等待竞争的总时间。
    pub wait_timeout: Duration,
}

impl Default for LockOptions {
    fn default() -> Self {
        Self::sync_default()
    }
}

impl LockOptions {
    pub fn sync_default() -> Self {
        Self {
            lockfile_path: None,
            realpath: false,
            wait_timeout: Duration::ZERO,
        }
    }

    pub fn async_default() -> Self {
        Self::sync_default().with_wait_timeout(Duration::from_millis(ASYNC_WAIT_MS))
    }

    pub fn with_lockfile_path(mut self, lockfile_path: impl Into<PathBuf>) -> Self {
        self.lockfile_path = Some(lockfile_path.into());
        self
    }

    pub fn with_wait_timeout(mut self, wait_timeout: Duration) -> Self {
        self.wait_timeout = wait_timeout;
        self
    }
}

#[derive(Debug)]
pub enum LockError {
    Locked {
        path: PathBuf,
    },
    Compromised {
        path: PathBuf,
    },
    Io {
        path: PathBuf,
        syscall: &'static str,
        source: io::Error,
    },
    Aborted,
}

impl LockError {
    pub fn is_locked(&self) -> bool {
        matches!(self, Self::Locked { .. })
    }

    pub fn io_kind(&self) -> Option<io::ErrorKind> {
        match self {
            Self::Io { source, .. } => Some(source.kind()),
            _ => None,
        }
    }
}

/// libuv `uv_strerror` 的文案（`uv-common.c`），只覆盖文件锁会遇到的 errno。
#[cfg(unix)]
const UNIX_ERRNO_PARTS: &[(i32, &str, &str)] = &[
    (libc::E2BIG, "E2BIG", "argument list too long"),
    (libc::EACCES, "EACCES", "permission denied"),
    (libc::EBUSY, "EBUSY", "resource busy or locked"),
    (libc::EDQUOT, "EDQUOT", "disk quota exceeded"),
    (libc::EEXIST, "EEXIST", "file already exists"),
    (libc::EFAULT, "EFAULT", "bad address"),
    (libc::EIO, "EIO", "i/o error"),
    (libc::EISDIR, "EISDIR", "illegal operation on a directory"),
    (libc::ELOOP, "ELOOP", "too many symbolic links encountered"),
    (libc::EMFILE, "EMFILE", "too many open files"),
    (libc::ENAMETOOLONG, "ENAMETOOLONG", "name too long"),
    (libc::ENFILE, "ENFILE", "file table overflow"),
    (libc::ENOENT, "ENOENT", "no such file or directory"),
    (libc::ENOMEM, "ENOMEM", "not enough memory"),
    (libc::ENOSPC, "ENOSPC", "no space left on device"),
    (libc::ENOTDIR, "ENOTDIR", "not a directory"),
    (libc::ENOTEMPTY, "ENOTEMPTY", "directory not empty"),
    (libc::EPERM, "EPERM", "operation not permitted"),
    (libc::EROFS, "EROFS", "read-only file system"),
    (libc::ESPIPE, "ESPIPE", "invalid seek"),
    (libc::ETXTBSY, "ETXTBSY", "text file busy"),
    (libc::EXDEV, "EXDEV", "cross-device link not permitted"),
];

/// Windows：`io::Error::raw_os_error()` 是 Win32 错误码；映射到 libuv 的 errno 名称与文案。
#[cfg(windows)]
const WINDOWS_ERROR_PARTS: &[(i32, &str, &str)] = &[
    (2, "ENOENT", "no such file or directory"), // ERROR_FILE_NOT_FOUND
    (3, "ENOENT", "no such file or directory"), // ERROR_PATH_NOT_FOUND
    (5, "EACCES", "permission denied"),         // ERROR_ACCESS_DENIED
    (19, "EROFS", "read-only file system"),     // ERROR_WRITE_PROTECT
    (32, "EBUSY", "resource busy or locked"),   // ERROR_SHARING_VIOLATION
    (33, "EBUSY", "resource busy or locked"),   // ERROR_LOCK_VIOLATION
    (112, "ENOSPC", "no space left on device"), // ERROR_DISK_FULL
    (145, "ENOTEMPTY", "directory not empty"),  // ERROR_DIR_NOT_EMPTY
    (183, "EEXIST", "file already exists"),     // ERROR_ALREADY_EXISTS
    (206, "ENAMETOOLONG", "name too long"),     // ERROR_FILENAME_EXCED_RANGE
    (267, "ENOTDIR", "not a directory"),        // ERROR_DIRECTORY
];

/// 把底层 `io::Error` 转成 Node/libuv 的 `(code, message)`，用于
/// `EACCES: permission denied, mkdir '/path'` 形式的 `Display`。
///
/// 匹配顺序：先按 `raw_os_error()` 查平台 errno 表（Unix 用 libc 常量，Windows 用 Win32
/// 错误码），命中时文案逐字取自 libuv；否则退回 `ErrorKind` 的粗略映射（未识别的 kind
/// 得到 `UNKNOWN`），并把 `Display` 文本尾部的 ` (os error N)` 去掉、首字母改为小写。
/// 返回的 `message` 不含 syscall 与路径，由调用方拼接。
pub(crate) fn node_io_error_parts(error: &io::Error) -> (&'static str, String) {
    #[cfg(unix)]
    if let Some(raw) = error.raw_os_error()
        && let Some((_, code, message)) = UNIX_ERRNO_PARTS.iter().find(|(errno, ..)| *errno == raw)
    {
        return (code, (*message).to_string());
    }
    #[cfg(windows)]
    if let Some(raw) = error.raw_os_error()
        && let Some((_, code, message)) =
            WINDOWS_ERROR_PARTS.iter().find(|(errno, ..)| *errno == raw)
    {
        return (code, (*message).to_string());
    }

    let code = match error.kind() {
        io::ErrorKind::NotFound => "ENOENT",
        io::ErrorKind::PermissionDenied => "EACCES",
        io::ErrorKind::AlreadyExists => "EEXIST",
        io::ErrorKind::TimedOut => "ETIMEDOUT",
        _ => "UNKNOWN",
    };
    let display = error.to_string();
    let message = display
        .rsplit_once(" (os error ")
        .map_or(display.as_str(), |(message, _)| message);
    (code, lowercase_first(message))
}

/// libuv 文案以小写字母开头（`permission denied`），Rust/strerror 以大写开头。
fn lowercase_first(message: &str) -> String {
    let mut message = message.to_string();
    if let Some(first) = message.chars().next() {
        let lowered = first.to_lowercase().to_string();
        message.replace_range(..first.len_utf8(), &lowered);
    }
    message
}

impl fmt::Display for LockError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockError::Locked { .. } => formatter.write_str("Lock file is already being held"),
            LockError::Compromised { .. } => {
                formatter.write_str("Auth storage lock was compromised")
            }
            LockError::Io {
                path,
                syscall,
                source,
            } => {
                let (code, message) = node_io_error_parts(source);
                write!(
                    formatter,
                    "{code}: {message}, {syscall} '{}'",
                    path.display()
                )
            }
            LockError::Aborted => formatter.write_str("The operation was aborted"),
        }
    }
}

impl std::error::Error for LockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LockError::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// 新的持有者必须打开同一个文件，因此释放时只关闭句柄。
#[derive(Debug)]
pub struct LockGuard {
    path: PathBuf,
    file: File,
}

impl LockGuard {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn release(self) {}

    pub(super) fn compromised_error(&self) -> Option<LockError> {
        (!path_matches_handle(&self.path, &self.file).unwrap_or(false)).then(|| {
            LockError::Compromised {
                path: self.path.clone(),
            }
        })
    }
}

#[derive(Debug)]
pub struct AsyncLockGuard(LockGuard);

impl AsyncLockGuard {
    pub fn path(&self) -> &Path {
        self.0.path()
    }

    pub async fn release(self) {}

    /// 检查锁路径仍指向当前句柄持有的文件。内核锁随句柄持有，无需心跳。
    pub fn compromised_error(&self) -> Option<LockError> {
        self.0.compromised_error()
    }
}

#[cfg(unix)]
fn path_matches_handle(path: &Path, file: &File) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    let current = fs::symlink_metadata(path)?;
    let held = file.metadata()?;
    Ok(current.is_file() && (current.dev(), current.ino()) == (held.dev(), held.ino()))
}

#[cfg(windows)]
fn path_matches_handle(path: &Path, file: &File) -> io::Result<bool> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, GetFileInformationByHandle,
    };

    fn information(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: A live handle and writable output record are valid for this call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info)
    }

    let current = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let current = information(&current)?;
    let held = information(file)?;
    Ok(current.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
        && current.dwVolumeSerialNumber == held.dwVolumeSerialNumber
        && current.nFileIndexHigh == held.nFileIndexHigh
        && current.nFileIndexLow == held.nFileIndexLow)
}

#[cfg(not(any(unix, windows)))]
fn path_matches_handle(path: &Path, _file: &File) -> io::Result<bool> {
    Ok(fs::symlink_metadata(path)?.is_file())
}

fn io_error(path: &Path, syscall: &'static str, source: io::Error) -> LockError {
    LockError::Io {
        path: path.to_path_buf(),
        syscall,
        source,
    }
}

fn open_lock_file(target: &Path, options: &LockOptions) -> Result<LockGuard, LockError> {
    let path = if let Some(path) = &options.lockfile_path {
        std::path::absolute(path).map_err(|error| io_error(path, "uv_cwd", error))?
    } else {
        let target = if options.realpath {
            fs::canonicalize(target).map_err(|error| io_error(target, "lstat", error))?
        } else {
            std::path::absolute(target).map_err(|error| io_error(target, "uv_cwd", error))?
        };
        let mut path = target.into_os_string();
        path.push(".lockfile");
        PathBuf::from(path)
    };

    let mut open = OpenOptions::new();
    open.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        open.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
    }

    let file = open
        .open(&path)
        .map_err(|error| io_error(&path, "open", error))?;
    let metadata = file
        .metadata()
        .map_err(|error| io_error(&path, "fstat", error))?;
    if !metadata.is_file() {
        let error = io::Error::new(
            io::ErrorKind::InvalidInput,
            "lock file must be a regular file",
        );
        return Err(io_error(&path, "open", error));
    }
    Ok(LockGuard { path, file })
}

fn try_acquire(guard: &LockGuard) -> Result<(), LockError> {
    loop {
        match guard.file.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::WouldBlock) => {
                return Err(LockError::Locked {
                    path: guard.path.clone(),
                });
            }
            Err(TryLockError::Error(error)) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(TryLockError::Error(error)) => return Err(io_error(&guard.path, "lock", error)),
        }
    }
}

pub fn try_lock_sync(target: &Path, options: &LockOptions) -> Result<LockGuard, LockError> {
    let guard = open_lock_file(target, options)?;
    try_acquire(&guard)?;
    Ok(guard)
}

pub fn lock_sync(target: &Path, options: &LockOptions) -> Result<LockGuard, LockError> {
    let guard = open_lock_file(target, options)?;
    for _ in 1..SYNC_MAX_ATTEMPTS {
        match try_acquire(&guard) {
            Ok(()) => return Ok(guard),
            Err(error) if !error.is_locked() => return Err(error),
            Err(_) => std::thread::sleep(Duration::from_millis(SYNC_RETRY_DELAY_MS)),
        }
    }
    try_acquire(&guard)?;
    Ok(guard)
}

pub fn acquire_lock_sync_with_retry(target: &Path) -> Result<LockGuard, LockError> {
    lock_sync(target, &LockOptions::sync_default())
}

pub fn acquire_lock_sync_with_retry_at(
    target: &Path,
    lockfile_path: &Path,
) -> Result<LockGuard, LockError> {
    lock_sync(
        target,
        &LockOptions::sync_default().with_lockfile_path(lockfile_path),
    )
}

pub async fn try_lock_async(
    target: &Path,
    options: &LockOptions,
) -> Result<AsyncLockGuard, LockError> {
    lock_async(
        target,
        &options.clone().with_wait_timeout(Duration::ZERO),
        None,
    )
    .await
}

pub async fn lock_async(
    target: &Path,
    options: &LockOptions,
    signal: Option<&CancellationToken>,
) -> Result<AsyncLockGuard, LockError> {
    if signal.is_some_and(CancellationToken::is_cancelled) {
        return Err(LockError::Aborted);
    }
    let started = Instant::now();
    let owned_target = target.to_path_buf();
    let owned_options = options.clone();
    let open = tokio::task::spawn_blocking(move || open_lock_file(&owned_target, &owned_options));
    let result = match signal {
        Some(token) => tokio::select! {
            biased;
            _ = token.cancelled() => return Err(LockError::Aborted),
            result = open => result,
        },
        None => open.await,
    };
    let guard = result.map_err(|error| io_error(target, "open", io::Error::other(error)))??;

    let mut delay_ms = 10;
    loop {
        if signal.is_some_and(CancellationToken::is_cancelled) {
            return Err(LockError::Aborted);
        }
        match try_acquire(&guard) {
            Ok(()) if signal.is_some_and(CancellationToken::is_cancelled) => {
                return Err(LockError::Aborted);
            }
            Ok(()) => return Ok(AsyncLockGuard(guard)),
            Err(error) => {
                let remaining = options.wait_timeout.saturating_sub(started.elapsed());
                if !error.is_locked() || remaining.is_zero() {
                    return Err(error);
                }
                if sleep(remaining.min(Duration::from_millis(delay_ms)), signal)
                    .await
                    .is_err()
                {
                    return Err(LockError::Aborted);
                }
                delay_ms = (delay_ms * 2).min(ASYNC_MAX_DELAY_MS);
            }
        }
    }
}
