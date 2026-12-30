//! 原子替换文件：同目录临时文件 → 写入 → 落盘 → 原子替换 → 同步父目录。
//!
//! 读改写调用方应先持有文件锁，再读取当前内容并写回。这里拒绝符号链接目标、
//! 非常规目标文件和符号链接父目录；临时文件随错误返回清理，其他进程留下的
//! 临时文件不受影响。

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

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

/// 更细的权限策略：恢复、回滚和撤销需要指定新建或精确权限。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WritePolicy {
    /// 沿用 [`AtomicWriteMode`] 的三种策略。
    Mode(AtomicWriteMode),
    /// 保留已有目标的权限；新目标使用给定权限位（Unix，如 `0o755`）。
    PreserveOr(u32),
    /// 无论目标是否存在都使用给定权限位（Unix，按 `& 0o7777` 应用）。
    Exact(u32),
}

/// 原子替换失败的阶段，供调用方把错误映射回自己的协议或错误文案。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WritePhase {
    /// 打开父目录、检查目标或创建临时文件时失败，目标尚未改动。
    Open,
    /// 写入、同步、再次检查目标或替换时失败。
    Write,
}

/// 在已存在的父目录中写入并同步临时文件，再原子替换目标并同步父目录。
///
/// 拒绝符号链接目标、非常规目标文件及符号链接父目录。调用方应选择可信的目录层级。
/// 临时文件随错误返回清理，其他进程留下的临时文件不受影响。
/// 父目录同步失败时返回错误，此时新内容已经可见。
pub fn write_atomic(path: &Path, bytes: &[u8], mode: AtomicWriteMode) -> io::Result<()> {
    write_atomic_with(path, bytes, WritePolicy::Mode(mode), |file| file.sync_all())
}

/// 同 [`write_atomic`]，但可指定权限策略与落盘方式。
///
/// `sync_file` 在替换目标之前对临时文件调用；生产调用传 `|file| file.sync_all()`，
/// 测试可注入失败来确认失败时原目标保持不变且不留下临时文件。
pub fn write_atomic_with(
    path: &Path,
    bytes: &[u8],
    policy: WritePolicy,
    sync_file: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
    replace_atomic_with(path, bytes, policy, || Ok(()), |_, error| error, sync_file)?
}

/// 外层错误表示尚未替换，内层结果表示替换后的父目录同步状态。
pub fn replace_atomic<E>(
    path: &Path,
    bytes: &[u8],
    mode: AtomicWriteMode,
    before_rename: impl FnOnce() -> Result<(), E>,
    map_error: impl Fn(WritePhase, io::Error) -> E,
) -> Result<io::Result<()>, E> {
    replace_atomic_with(
        path,
        bytes,
        WritePolicy::Mode(mode),
        before_rename,
        map_error,
        |file| file.sync_all(),
    )
}

/// 同 [`replace_atomic`]，可指定权限策略与落盘方式。
pub fn replace_atomic_with<E>(
    path: &Path,
    bytes: &[u8],
    policy: WritePolicy,
    before_rename: impl FnOnce() -> Result<(), E>,
    map_error: impl Fn(WritePhase, io::Error) -> E,
    sync_file: impl FnOnce(&File) -> io::Result<()>,
) -> Result<io::Result<()>, E> {
    let open_error = |error| map_error(WritePhase::Open, error);
    let write_error = |error| map_error(WritePhase::Write, error);
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    open_parent(parent).map_err(open_error)?;
    let existing = target_permissions(path).map_err(open_error)?;
    let mut temp = PendingTemp::create(parent).map_err(open_error)?;
    // 写入时沿用临时文件的私密权限，发布前再应用最终权限并同步元数据。
    {
        let file = temp
            .file
            .as_mut()
            .expect("pending temp file is open while writing");
        file.write_all(bytes).map_err(write_error)?;
        apply_permissions(file, policy, existing).map_err(open_error)?;
        sync_file(file).map_err(write_error)?;
    }
    before_rename()?;
    target_permissions(path).map_err(write_error)?;
    // 关闭临时文件后再替换，兼容不能重命名打开文件的平台。
    let _ = temp.file.take();
    publish(&temp.path, path).map_err(write_error)?;
    temp.published = true;

    #[cfg(target_arch = "wasm32")]
    return Ok(Ok(()));
    #[cfg(not(target_arch = "wasm32"))]
    return Ok(crate::storage::file_durability::sync_directory(parent));
}

/// Make directory entry changes durable for callers coordinating a safe move.
#[cfg(not(target_arch = "wasm32"))]
pub fn sync_directory(path: &Path) -> io::Result<()> {
    crate::storage::file_durability::sync_directory(path)
}

/// 在尚未发布时自动清理临时文件的句柄。
struct PendingTemp {
    path: PathBuf,
    file: Option<File>,
    published: bool,
}

impl PendingTemp {
    fn create(parent: &Path) -> io::Result<Self> {
        for _ in 0..8 {
            let path = parent.join(format!(
                ".tmp.{}.{}",
                std::process::id(),
                uuid::Uuid::new_v4()
            ));
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file: Some(file),
                        published: false,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not create a unique temporary file for atomic write",
        ))
    }
}

impl Drop for PendingTemp {
    fn drop(&mut self) {
        if !self.published {
            // 先关闭句柄再删除，兼容打开中的文件不能删除的平台。
            let _ = self.file.take();
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn open_parent(parent: &Path) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;

    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(parent)
        .map(drop)
}

#[cfg(any(not(unix), target_arch = "wasm32"))]
fn open_parent(parent: &Path) -> io::Result<()> {
    if fs::symlink_metadata(parent)?.is_symlink() {
        return Err(disallowed_target());
    }
    Ok(())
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
    file: &File,
    policy: WritePolicy,
    existing: Option<fs::Permissions>,
) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let permissions = match policy {
            WritePolicy::Mode(AtomicWriteMode::Private) => fs::Permissions::from_mode(0o600),
            WritePolicy::Mode(AtomicWriteMode::ProjectShared) => {
                existing.unwrap_or_else(|| fs::Permissions::from_mode(0o644))
            }
            WritePolicy::Mode(AtomicWriteMode::PreserveOrPrivate) => {
                existing.unwrap_or_else(|| fs::Permissions::from_mode(0o600))
            }
            WritePolicy::PreserveOr(mode) => {
                existing.unwrap_or_else(|| fs::Permissions::from_mode(mode & 0o7777))
            }
            WritePolicy::Exact(mode) => fs::Permissions::from_mode(mode & 0o7777),
        };
        file.set_permissions(permissions)
    }
    #[cfg(not(unix))]
    {
        let _ = policy;
        if let Some(permissions) = existing {
            file.set_permissions(permissions)?;
        }
        Ok(())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn publish(from: &Path, to: &Path) -> io::Result<()> {
    crate::storage::file_durability::replace_file(from, to)
}

#[cfg(target_arch = "wasm32")]
fn publish(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}
