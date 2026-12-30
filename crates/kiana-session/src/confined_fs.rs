//! File handles confined beneath a directory, shared by Agent and Work.
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

/// Artifact peek rejected by path, size, or turn scope rules.
#[derive(Debug, Error)]
pub enum PeekError {
    #[error("peek requires a file path confined to the workspace: {0}")]
    UnsafePath(PathBuf),
    #[error("peek requires a regular file: {0}")]
    NotRegularFile(PathBuf),
    #[error("source lines must form a one-based inclusive range")]
    InvalidLineRange,
    #[error("source excerpt contains invalid UTF-8")]
    NonUtf8Source,
    #[error("artifact ID must be nonblank, at most 256 bytes, and free of control characters")]
    InvalidArtifactId,
    #[error("artifact byte limit must be positive")]
    InvalidArtifactLimit,
    #[error("peek limit reached for this turn; delegate further inspection to a Scout")]
    TurnLimitReached,
    #[error(transparent)]
    Io(#[from] io::Error),
}

fn relative_file(path: &Path) -> Result<PathBuf, PeekError> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(part)
                if !part
                    .as_encoded_bytes()
                    .iter()
                    .any(|byte| matches!(byte, 0 | b'\\' | b':')) =>
            {
                normalized.push(part);
            }
            _ => return Err(PeekError::UnsafePath(path.to_owned())),
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(PeekError::UnsafePath(path.to_owned()));
    }
    Ok(normalized)
}

/// A workspace directory handle for opening confined regular files.
#[derive(Debug)]
pub struct WorkspaceRoot(File);

impl WorkspaceRoot {
    pub fn open_file(&self, path: &Path) -> Result<(PathBuf, File), PeekError> {
        let path = relative_file(path)?;
        let file = self.file(&path)?;
        Ok((path, file))
    }

    /// Open a directory below this handle without following path links.
    #[cfg(unix)]
    pub(crate) fn open_directory(&self, path: &Path) -> Result<Self, PeekError> {
        let path = relative_file(path)?;
        let directory = open_unix_file(&self.0, &path)?;
        if !directory.metadata()?.is_dir() {
            return Err(PeekError::UnsafePath(path));
        }
        #[cfg(target_vendor = "apple")]
        if !apple_handle_path(&directory)?.starts_with(apple_handle_path(&self.0)?) {
            return Err(PeekError::UnsafePath(path));
        }
        Ok(Self(directory))
    }

    /// Windows uses handle-path validation after opening to reject reparse escapes.
    #[cfg(windows)]
    pub(crate) fn open_directory(&self, path: &Path) -> Result<Self, PeekError> {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        let path = relative_file(path)?;
        let root_path = windows_handle_path(&self.0)?;
        let mut candidate = root_path.clone();
        for part in &path {
            candidate.push(part);
            if candidate.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(PeekError::UnsafePath(path));
            }
        }
        let directory = windows_open(&candidate)?;
        let metadata = directory.metadata()?;
        if !metadata.is_dir()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || windows_handle_path(&directory)? != candidate
        {
            return Err(PeekError::UnsafePath(path));
        }
        Ok(Self(directory))
    }

    #[cfg(unix)]
    pub fn open(path: &Path) -> Result<Self, PeekError> {
        use std::os::unix::fs::OpenOptionsExt as _;

        let path = fs::canonicalize(path)?;
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?;
        Ok(Self(root))
    }

    #[cfg(unix)]
    fn file(&self, path: &Path) -> Result<File, PeekError> {
        let file = open_unix_file(&self.0, path).map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP | libc::EXDEV | libc::ENOTDIR) => {
                PeekError::UnsafePath(path.to_owned())
            }
            _ => PeekError::Io(error),
        })?;
        if !file.metadata()?.is_file() {
            return Err(PeekError::NotRegularFile(path.to_owned()));
        }
        #[cfg(target_vendor = "apple")]
        if !apple_handle_path(&file)?.starts_with(apple_handle_path(&self.0)?) {
            return Err(PeekError::UnsafePath(path.to_owned()));
        }
        Ok(file)
    }

    #[cfg(windows)]
    pub fn open(path: &Path) -> Result<Self, PeekError> {
        let path = fs::canonicalize(path)?;
        let root = windows_open(&path)?;
        if !root.metadata()?.is_dir() {
            return Err(PeekError::UnsafePath(path));
        }
        Ok(Self(root))
    }

    #[cfg(windows)]
    fn file(&self, path: &Path) -> Result<File, PeekError> {
        use std::os::windows::fs::MetadataExt as _;

        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        let root_path = windows_handle_path(&self.0)?;
        let mut candidate = root_path.clone();
        for part in path {
            candidate.push(part);
            if candidate.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(PeekError::UnsafePath(path.to_owned()));
            }
        }
        let file = windows_open(&candidate)?;
        let metadata = file.metadata()?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || !windows_handle_path(&file)?.starts_with(&windows_handle_path(&self.0)?)
        {
            return Err(PeekError::UnsafePath(path.to_owned()));
        }
        if !metadata.is_file() {
            return Err(PeekError::NotRegularFile(path.to_owned()));
        }
        Ok(file)
    }
}

#[cfg(unix)]
fn open_unix_file(root: &File, path: &Path) -> io::Result<File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd as _, FromRawFd as _};

    let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;
    #[cfg(target_os = "linux")]
    {
        let name = CString::new(path.as_os_str().as_encoded_bytes())?;
        // SAFETY: All fields of `open_how` are integer bitfields.
        let mut how: libc::open_how = unsafe { std::mem::zeroed() };
        how.flags = flags as u64;
        how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS;
        // SAFETY: The directory, NUL-terminated path, and options are live for the call.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                root.as_raw_fd(),
                name.as_ptr(),
                &how as *const libc::open_how,
                std::mem::size_of_val(&how),
            )
        };
        if fd >= 0 {
            // SAFETY: Successful openat2 returns a newly owned file descriptor.
            return Ok(unsafe { File::from_raw_fd(fd as _) });
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ENOSYS) {
            return Err(error);
        }
    }

    // Older Linux kernels and other Unix systems use directory-relative,
    // no-follow opens throughout, with no unchecked absolute path lookup.
    let mut directory = root.try_clone()?;
    let mut parts = path.iter().peekable();
    while let Some(part) = parts.next() {
        let name = CString::new(part.as_encoded_bytes())?;
        let mut component_flags = flags;
        if parts.peek().is_some() {
            component_flags |= libc::O_DIRECTORY;
        }
        // SAFETY: The directory and NUL-terminated component are live for the call.
        let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), component_flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Successful openat returns a newly owned file descriptor.
        directory = unsafe { File::from_raw_fd(fd) };
    }
    Ok(directory)
}

#[cfg(target_vendor = "apple")]
fn apple_handle_path(file: &File) -> io::Result<PathBuf> {
    use std::ffi::{CStr, OsStr};
    use std::os::fd::AsRawFd as _;
    use std::os::unix::ffi::OsStrExt as _;

    let mut path = [0; libc::PATH_MAX as usize];
    // SAFETY: The buffer is writable for PATH_MAX bytes, as required by F_GETPATH.
    let result = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    let path = CStr::from_bytes_until_nul(&path).map_err(io::Error::other)?;
    Ok(PathBuf::from(OsStr::from_bytes(path.to_bytes())))
}

#[cfg(windows)]
fn windows_open(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt as _;

    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

#[cfg(windows)]
fn windows_handle_path(file: &File) -> io::Result<PathBuf> {
    use std::ffi::{OsString, c_void};
    use std::os::windows::{ffi::OsStringExt as _, io::AsRawHandle as _};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            handle: *mut c_void,
            path: *mut u16,
            len: u32,
            flags: u32,
        ) -> u32;
    }

    let mut path = vec![0; 32_768];
    // SAFETY: The file supplies a live handle and `path` is writable for the given length.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            path.as_mut_ptr(),
            path.len() as u32,
            0,
        )
    } as usize;
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    if len >= path.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "peek path too long",
        ));
    }
    Ok(PathBuf::from(OsString::from_wide(&path[..len])))
}
