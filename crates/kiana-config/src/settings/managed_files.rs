//! 管理员配置片段的发现和安全读取。

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use super::layers::ConfigLayerSource;

pub(super) fn directories(source: ConfigLayerSource, base: &Path) -> Vec<PathBuf> {
    let names = match source {
        ConfigLayerSource::Managed => ["managed-settings.d", "managed.d"],
        ConfigLayerSource::Enterprise => ["enterprise-settings.d", "enterprise.d"],
        _ => return Vec::new(),
    };
    let parent = base.parent().unwrap_or_else(|| Path::new(""));
    names.into_iter().map(|name| parent.join(name)).collect()
}

pub(super) fn is_candidate(name: &std::ffi::OsStr) -> bool {
    !name.as_encoded_bytes().starts_with(b".")
        && Path::new(name).extension().is_some_and(|ext| ext == "json")
}

pub(super) fn is_safe_directory(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .and_then(|metadata| check_metadata(&metadata, true))
        .is_ok()
}

pub(super) fn read(directory: &Path, mut visit: impl FnMut(&Path, io::Result<String>)) {
    let dir = match open_directory(directory) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => return visit(directory, Err(error)),
    };
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => return visit(directory, Err(error)),
    };
    let mut names = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) if is_candidate(&entry.file_name()) => names.push(entry.file_name()),
            Ok(_) => {}
            Err(error) => visit(directory, Err(error)),
        }
    }
    names.sort_unstable_by(|left, right| left.as_encoded_bytes().cmp(right.as_encoded_bytes()));
    for name in names {
        let path = directory.join(&name);
        visit(&path, read_file(&dir, &path, &name));
    }
}

fn check_metadata(metadata: &Metadata, directory: bool) -> io::Result<()> {
    if is_link(metadata)
        || if directory {
            !metadata.is_dir()
        } else {
            !metadata.is_file()
        }
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            if directory {
                "expected a non-symlink drop-in directory"
            } else {
                "expected a non-symlink regular drop-in file"
            },
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode();
        if mode & 0o002 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "world-writable drop-in path",
            ));
        }
        if mode & 0o444 == 0 || (directory && mode & 0o111 == 0) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "drop-in path has no read or search permission",
            ));
        }
    }
    Ok(())
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // 拒绝所有重解析点，包括目录联接。
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

fn open_directory(path: &Path) -> io::Result<Option<File>> {
    check_metadata(&fs::symlink_metadata(path)?, true)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let directory = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        check_metadata(&directory.metadata()?, true)?;
        Ok(Some(directory))
    }
    #[cfg(not(unix))]
    Ok(None)
}

fn read_file(dir: &Option<File>, path: &Path, name: &std::ffi::OsStr) -> io::Result<String> {
    check_metadata(&fs::symlink_metadata(path)?, false)?;
    #[cfg(unix)]
    let mut file = {
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(name.as_bytes())?;
        // 基于已验证的目录描述符打开，避免目录替换后读到其他位置。
        let fd = unsafe {
            libc::openat(
                dir.as_ref().expect("opened Unix directory").as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            )
        };
        if fd == -1 {
            return Err(io::Error::last_os_error());
        }
        // openat 成功后，文件对象独占描述符。
        unsafe { File::from_raw_fd(fd) }
    };
    #[cfg(not(unix))]
    let mut file = {
        let _ = (dir, name);
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
        }
        options.open(path)?
    };
    check_metadata(&file.metadata()?, false)?;
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
}
