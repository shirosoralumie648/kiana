use super::*;

/// `mkdtemp(join(base, prefix))`。
///
/// `join` 先归一化（`""`/`"."`/`"a/.."` 都变成 base 本身），`mkdtemp` 再把 6 个随机字符
/// **追加到这个字符串**上，而不是加一个新路径段。TS 用的是 `node:fs/promises` 的异步
/// `mkdtemp`：失败消息里的路径是加过随机字符的候选路径（同步版本才会报字面 `XXXXXX`）。
///
/// 只对 `AlreadyExists` 更换随机后缀重试，最多 100 次；其他错误立即返回。100 次都
/// 冲突时返回 `unknown` 错误，消息里带最后一个候选路径（但该错误不设置 `path` 字段）。
///
/// 注意：这里把候选路径同时填进 `FileError.path`；`docs/wiki/reference/spec/durable-rest.md` §2.23 把 TS 的
/// `createTempDir` 记为 `toFileError(error)`（不带 fallback path，spec 描述其无 path）。
/// 依赖该字段做对齐的调用方需要留意这处可能的差异。
pub(in crate::remote::env::node) fn create_temp_dir_in(
    base: &str,
    prefix: &str,
) -> Result<String, FileError> {
    let template = platform_join(&[base, prefix]);
    let mut candidate = String::new();
    for _ in 0..100 {
        candidate = format!("{template}{}", mkdtemp_suffix());
        match create_private_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(to_file_error_io(&error, "mkdtemp", Some(&candidate))),
        }
    }
    Err(FileError::new(
        FileErrorCode::Unknown,
        format!("Failed to create a unique temporary directory: mkdtemp '{candidate}'"),
    ))
}

/// libuv `mkdtemp` 用于替换模板 `XXXXXX` 的字符表（`[a-zA-Z0-9]`）。
///
/// 随机源取 UUID v4 的前 6 个字节，再按 `byte % 62` 映射到字符表；字符集与 libuv 一致，
/// 但随机源是本实现的 UUID v4，不要求与 libuv 生成的随机字符相同。
fn mkdtemp_suffix() -> String {
    const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    uuid::Uuid::new_v4()
        .as_bytes()
        .iter()
        .take(6)
        .map(|byte| LETTERS[*byte as usize % LETTERS.len()] as char)
        .collect()
}

/// `fs.mkdtemp` 以 0o700 创建目录：否则按 umask（常见 0755/0770）创建，spill 的原始 shell
/// 输出可能被其他本地用户读取。
fn create_private_dir(path: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir(path)
    }
}

/// `rm(path, { recursive, force })` 的等价实现。
///
/// `fs.rm` 对目录（**包括空目录**）在 `recursive: false` 时总是以 `ERR_FS_EISDIR` 失败，
/// `force` 也不改变这一点；错误码 `ERR_FS_EISDIR` 不在 `toFileError` 的映射表里，因此
/// `FileError.code` 是 `unknown`。
pub(super) async fn remove_path(path: &str, recursive: bool, force: bool) -> Result<(), FileError> {
    let metadata = match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) => metadata,
        Err(error) if force && error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(to_file_error_io(&error, "lstat", Some(path))),
    };
    if !recursive {
        if metadata.is_dir() {
            return Err(FileError::new(
                FileErrorCode::Unknown,
                format!("Path is a directory: rm returned EISDIR (is a directory) {path}"),
            )
            .with_path(path));
        }
        return match tokio::fs::remove_file(path).await {
            Ok(()) => Ok(()),
            Err(error) if force && error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(to_file_error_io(&error, "unlink", Some(path))),
        };
    }
    remove_tree(path).await
}

/// `rm(recursive: true)`：后序遍历（先子项、后目录），错误带实际的 syscall 与路径，
/// 与 Node 的 rimraf 一致；遍历中消失的条目视为已删除。
async fn remove_tree(root: &str) -> Result<(), FileError> {
    // 用显式栈而不是递归：目录深度/条目数没有上限，递归有爆栈风险。栈元素是
    // (路径, 是否已展开子项)：目录第一次弹出时先把自己以 expanded=true 压回，再压
    // 子项，保证 `rmdir` 一定在子项删除之后执行。
    let mut stack: Vec<(String, bool)> = vec![(root.to_owned(), false)];
    while let Some((path, expanded)) = stack.pop() {
        if expanded {
            match tokio::fs::remove_dir(&path).await {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(to_file_error_io(&error, "rmdir", Some(&path))),
            }
            continue;
        }
        let metadata = match tokio::fs::symlink_metadata(&path).await {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(to_file_error_io(&error, "lstat", Some(&path))),
        };
        if !metadata.is_dir() {
            match tokio::fs::remove_file(&path).await {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(to_file_error_io(&error, "unlink", Some(&path))),
            }
            continue;
        }
        stack.push((path.clone(), true));
        let mut entries = match tokio::fs::read_dir(&path).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(to_file_error_io(&error, "scandir", Some(&path))),
        };
        loop {
            match entries.next_entry().await {
                Ok(Some(entry)) => {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    stack.push((platform_resolve(&[&path, &name], &process_cwd()), false));
                }
                Ok(None) => break,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(error) => return Err(to_file_error_io(&error, "scandir", Some(&path))),
            }
        }
    }
    Ok(())
}

/// `openFile(resolved, flags)` 的 POSIX/Windows 分支。
///
/// POSIX 用同步的 `std::fs::OpenOptions` 打开再转成 `tokio::fs::File`：这样能直接传
/// `O_NONBLOCK`/`O_NOFOLLOW`；`O_NONBLOCK` 保证打开 FIFO 不会等待写端。Windows 没有
/// 这两个标志，`no_follow` 退化为打开前的 `lstat` 检查。
pub(super) async fn open_binary_file(
    path: &str,
    no_follow: bool,
) -> Result<tokio::fs::File, FileError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // `O_NONBLOCK` 让打开 FIFO 不等待写端；`O_NOFOLLOW` 拒绝最后一段是符号链接。
        let mut flags = libc::O_RDONLY | libc::O_NONBLOCK;
        if no_follow {
            flags |= libc::O_NOFOLLOW;
        }
        let opened = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(flags)
            .open(path);
        match opened {
            Ok(file) => Ok(tokio::fs::File::from_std(file)),
            Err(error) => {
                // TS 用 `error.code === "ELOOP" || error.code === "EMLINK"` 判定；libuv 的 code
                // 来自平台 errno，因此必须比较本平台的常量（Linux 40/31，macOS/BSD 62/31）。
                if no_follow
                    && matches!(error.raw_os_error(), Some(code) if code == libc::ELOOP || code == libc::EMLINK)
                {
                    let cause: Arc<dyn std::error::Error + Send + Sync> =
                        Arc::new(std::io::Error::new(error.kind(), error.to_string()));
                    return Err(symlink_refused(path, Some(cause)));
                }
                Err(to_file_error_io(&error, "open", Some(path)))
            }
        }
    }
    #[cfg(not(unix))]
    {
        // Windows 没有 O_NOFOLLOW：打开前检查最后一段（源码注释明言非竞态安全）。
        if no_follow {
            match tokio::fs::symlink_metadata(path).await {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(symlink_refused(path, None));
                }
                Ok(_) => {}
                Err(error) => return Err(to_file_error_io(&error, "lstat", Some(path))),
            }
        }
        match node_open_options().read(true).open(path).await {
            Ok(file) => Ok(file),
            Err(error) => Err(to_file_error_io(&error, "open", Some(path))),
        }
    }
}

pub(super) async fn open_for_read(path: &str) -> std::io::Result<tokio::fs::File> {
    node_open_options().read(true).open(path).await
}

pub(super) async fn open_for_write(path: &str) -> io::Result<tokio::fs::File> {
    let result = node_open_options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .await;
    if cfg!(windows)
        && result.is_err()
        && tokio::fs::metadata(path)
            .await
            .is_ok_and(|meta| meta.is_dir())
    {
        return Err(io::ErrorKind::IsADirectory.into());
    }
    result
}

pub(super) async fn mkdir_recursive(path: &str) -> io::Result<()> {
    let result = tokio::fs::create_dir_all(path).await;
    if cfg!(windows)
        && result
            .as_ref()
            .is_err_and(|error| error.kind() == io::ErrorKind::AlreadyExists)
        && tokio::fs::metadata(path).await.is_err_and(|error| {
            matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            )
        })
    {
        // Recursive creation can surface the existing ancestor's error.
        return Err(io::ErrorKind::NotADirectory.into());
    }
    result
}

pub(super) async fn read_directory(path: &str) -> std::io::Result<tokio::fs::ReadDir> {
    if cfg!(windows)
        && tokio::fs::metadata(path)
            .await
            .is_ok_and(|metadata| !metadata.is_dir())
    {
        return Err(std::io::ErrorKind::NotADirectory.into());
    }
    tokio::fs::read_dir(path).await
}

pub(super) async fn node_canonical_path(path: &str) -> io::Result<String> {
    let canonical = tokio::fs::canonicalize(path).await?;
    let path = canonical.to_string_lossy();
    #[cfg(windows)]
    {
        // Node's realpath returns a Win32 drive or UNC path.
        if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
            return Ok(format!(r"\\{rest}"));
        }
        if let Some(rest) = path.strip_prefix(r"\\?\") {
            return Ok(rest.to_owned());
        }
    }
    Ok(path.into_owned())
}

pub(super) fn node_open_options() -> tokio::fs::OpenOptions {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

        // libuv includes this flag so callers can inspect directories after opening them.
        let mut options = tokio::fs::OpenOptions::new();
        options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        options
    }
    #[cfg(not(windows))]
    tokio::fs::OpenOptions::new()
}

use std::io;
#[cfg(windows)]
use std::{fs, path::Path};

#[cfg(not(windows))]
pub(super) async fn rename(from: &str, to: &str) -> io::Result<()> {
    tokio::fs::rename(from, to).await
}

#[cfg(windows)]
pub(super) async fn rename(from: &str, to: &str) -> io::Result<()> {
    let from = std::path::PathBuf::from(from);
    let to = std::path::PathBuf::from(to);
    tokio::task::spawn_blocking(move || replace_file(&from, &to))
        .await
        .map_err(io::Error::other)?
}

#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }

    fn rename_path(path: &Path) -> io::Result<Vec<u16>> {
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let path = fs::canonicalize(
            path.parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )?
        .join(name);
        let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        wide.push(0);
        Ok(wide)
    }

    const MOVEFILE_REPLACE_EXISTING: u32 = 1;
    const MOVEFILE_WRITE_THROUGH: u32 = 8;
    let from = rename_path(from)?;
    let to = rename_path(to)?;
    // SAFETY: both paths are NUL-terminated and remain alive for the Win32 call.
    if unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
