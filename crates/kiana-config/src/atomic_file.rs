//! 配置文件的原子替换与目录锁。读改写调用方应先持有文件锁，再读取当前内容并写回。

use std::fs;
use std::io::{self, Write};
use std::path::Path;

// 沿用 proper-lockfile 的 `<文件>.lock` 目录、显式锁路径及重试约定。
pub use crate::auth::lock::{
    LockError, LockGuard, acquire_lock_sync_with_retry, acquire_lock_sync_with_retry_at,
};

/// 原子替换后文件在 Unix 上的权限策略。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AtomicWriteMode {
    /// 新旧文件均使用 `0600`。
    Private,
    /// 保留已有权限，新建文件使用 `0644`。
    ProjectShared,
    /// 保留已有权限，新建文件使用 `0600`。
    PreserveOrPrivate,
}

/// 在已存在的父目录中写入并同步临时文件，再原子替换目标并同步父目录。
///
/// 拒绝符号链接目标、非常规目标文件及符号链接父目录。调用方应选择可信的目录层级。
/// 临时文件随错误返回清理，其他进程留下的临时文件不受影响。
/// 父目录同步失败时返回错误，此时新内容已经可见。
pub fn write_atomic(path: &Path, bytes: &[u8], mode: AtomicWriteMode) -> io::Result<()> {
    replace_atomic(path, bytes, mode, || Ok(()), |_, error| error)?
}

pub(crate) enum WritePhase {
    Open,
    Write,
}

/// 外层错误表示尚未替换，内层结果表示替换后的父目录同步状态。
pub(crate) fn replace_atomic<E>(
    path: &Path,
    bytes: &[u8],
    mode: AtomicWriteMode,
    before_rename: impl FnOnce() -> Result<(), E>,
    map_error: impl Fn(WritePhase, io::Error) -> E,
) -> Result<io::Result<()>, E> {
    let open_error = |error| map_error(WritePhase::Open, error);
    let write_error = |error| map_error(WritePhase::Write, error);
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    #[cfg(unix)]
    let parent_handle = {
        use std::os::unix::fs::OpenOptionsExt;

        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(parent)
            .map_err(open_error)?
    };
    #[cfg(not(unix))]
    if fs::symlink_metadata(parent)
        .map_err(open_error)?
        .is_symlink()
    {
        return Err(open_error(disallowed_target()));
    }
    let permissions = target_permissions(path).map_err(open_error)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".tmp.")
        .tempfile_in(parent)
        .map_err(open_error)?;
    // 写入时沿用临时文件的私密权限，发布前再应用最终权限并同步元数据。
    temp.write_all(bytes).map_err(write_error)?;
    apply_permissions(temp.as_file(), mode, permissions).map_err(open_error)?;
    temp.as_file().sync_all().map_err(write_error)?;
    before_rename()?;
    target_permissions(path).map_err(write_error)?;
    // rename 替换目录项。即便目标在最后一次检查后变成链接，也不会写入链接指向的文件。
    publish(temp, path).map_err(write_error)?;

    #[cfg(unix)]
    return Ok(parent_handle.sync_all());
    #[cfg(not(unix))]
    Ok(Ok(()))
}

fn target_permissions(path: &Path) -> io::Result<Option<fs::Permissions>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(metadata.permissions())),
        Ok(_) => Err(disallowed_target()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn disallowed_target() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "atomic write requires a regular file and a non-symlink parent directory",
    )
}

fn apply_permissions(
    file: &fs::File,
    mode: AtomicWriteMode,
    existing: Option<fs::Permissions>,
) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let permissions = match mode {
            AtomicWriteMode::Private => fs::Permissions::from_mode(0o600),
            AtomicWriteMode::ProjectShared => {
                existing.unwrap_or_else(|| fs::Permissions::from_mode(0o644))
            }
            AtomicWriteMode::PreserveOrPrivate => {
                existing.unwrap_or_else(|| fs::Permissions::from_mode(0o600))
            }
        };
        file.set_permissions(permissions)
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        if let Some(permissions) = existing {
            file.set_permissions(permissions)?;
        }
        Ok(())
    }
}

#[cfg(not(windows))]
fn publish(temp: tempfile::NamedTempFile, path: &Path) -> io::Result<()> {
    temp.persist(path).map(drop).map_err(|error| error.error)
}

#[cfg(windows)]
fn publish(temp: tempfile::NamedTempFile, path: &Path) -> io::Result<()> {
    // 标准库的 rename 支持仍有读者持有旧文件句柄时的原子替换。
    let (file, name) = temp.keep().map_err(|error| error.error)?;
    drop(file);
    let mut temp_path = tempfile::TempPath::try_from_path(name)?;
    fs::rename(&temp_path, path)?;
    temp_path.disable_cleanup(true);
    Ok(())
}
