//! 检查定时任务目录和文件的类型、归属与访问权限。平台相关规则集中在此处。

#[cfg(unix)]
use std::fs::File;
use std::fs::{self, Metadata, OpenOptions};
use std::io;
use std::path::{Component, Path, PathBuf};

use super::store::{CronError, CronStoreError};

pub(super) fn ensure_private_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)?;
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?;
        let metadata = directory.metadata()?;
        validate_trusted_permissions(&metadata)?;
        if metadata.permissions().mode() & 0o7777 != 0o700 {
            directory.set_permissions(fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "cannot verify private Cron directory permissions on this platform",
        ))
    }
}

/// 创建并返回某个任务的可写状态目录：`<state_root>/<job_id>`。
///
/// 目录必须私有（0o700）、不属于符号链接，并校验 `job_id` 是单个普通路径段。
pub(super) fn ensure_job_state_directory(state_root: &Path, job_id: &str) -> io::Result<PathBuf> {
    let mut components = Path::new(job_id).components();
    let valid_id = matches!(components.next(), Some(Component::Normal(_)))
        && components.next().is_none()
        && !job_id.contains('\\')
        && !job_id.contains('\0');
    if !valid_id {
        return Err(permission_error("invalid cron job id for state directory"));
    }
    ensure_private_directory(state_root)?;
    let directory = state_root.join(job_id);
    ensure_private_directory(&directory)?;
    fs::canonicalize(&directory)
}

pub(super) fn validate_directory(metadata: &Metadata) -> io::Result<()> {
    if is_link(metadata) || !metadata.is_dir() {
        return Err(permission_error(
            "expected a directory without symbolic links",
        ));
    }
    validate_owner(metadata)
}

pub(super) fn validate_file(metadata: &Metadata) -> io::Result<()> {
    if is_link(metadata) || !metadata.is_file() {
        return Err(permission_error(
            "expected a regular file without symbolic links",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if metadata.nlink() != 1 {
            return Err(permission_error("file must have exactly one link"));
        }
    }
    validate_owner(metadata)
}

#[cfg(unix)]
fn validate_owner(metadata: &Metadata) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    // SAFETY: geteuid reads this process's effective identity.
    let owner = unsafe { libc::geteuid() };
    if metadata.uid() != owner {
        return Err(permission_error("path must be owned by the current user"));
    }
    Ok(())
}

#[cfg(not(unix))]
fn validate_owner(_metadata: &Metadata) -> io::Result<()> {
    Ok(())
}

pub(super) fn validate_trusted_permissions(metadata: &Metadata) -> io::Result<()> {
    validate_owner(metadata)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if metadata.mode() & 0o022 != 0 {
            return Err(permission_error("path must deny group and other writes"));
        }
    }
    Ok(())
}

#[cfg(windows)]
fn is_link(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    // Includes directory junctions and other reparse points.
    metadata.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_link(metadata: &Metadata) -> bool {
    metadata.is_symlink()
}

pub(super) fn permission_error(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

pub(super) fn read_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;

        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    options
}

/// Open an entry beneath an already verified directory, with no final link following.
#[cfg(unix)]
pub(super) fn open_child(
    directory: &File,
    name: &std::ffi::OsStr,
    is_dir: bool,
) -> io::Result<File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;

    let name = CString::new(name.as_bytes())?;
    let flags = libc::O_RDONLY
        | libc::O_NOFOLLOW
        | libc::O_CLOEXEC
        | libc::O_NONBLOCK
        | if is_dir { libc::O_DIRECTORY } else { 0 };
    // SAFETY: the parent descriptor and NUL-terminated name remain valid for openat.
    let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned an owned file descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// 解析受管脚本路径，拒绝绝对路径、父目录和符号链接。
pub fn resolve_script_path(managed_dir: &Path, script: &str) -> Result<PathBuf, CronError> {
    let script = script.trim();
    let escape = || CronError::ScriptEscape(script.to_string());
    let candidate = Path::new(script);
    let components = candidate.components().collect::<Vec<_>>();
    if script.is_empty()
        || components
            .iter()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(escape());
    }

    let directory = fs::symlink_metadata(managed_dir)
        .map_err(|error| CronStoreError::io(managed_dir, error))?;
    validate_directory(&directory)
        .and_then(|()| validate_trusted_permissions(&directory))
        .map_err(|_| escape())?;
    let mut resolved =
        fs::canonicalize(managed_dir).map_err(|error| CronStoreError::io(managed_dir, error))?;
    let count = components.len();
    for (index, part) in components.into_iter().enumerate() {
        resolved.push(part.as_os_str());
        let metadata = match fs::symlink_metadata(&resolved) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(CronStoreError::io(&resolved, error).into()),
        };
        if index + 1 == count {
            validate_file(&metadata)
        } else {
            validate_directory(&metadata)
        }
        .and_then(|()| validate_trusted_permissions(&metadata))
        .map_err(|_| escape())?;
    }
    Ok(resolved)
}

#[cfg(test)]
pub(super) fn write_test_script(path: &Path, content: &str) -> io::Result<()> {
    use std::io::Write;

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.mode(0o600);
    }
    options.open(path)?.write_all(content.as_bytes())
}
