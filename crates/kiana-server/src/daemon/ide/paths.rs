//! Resolves filesystem requests within a workspace and rejects Git metadata paths.

#[cfg(target_os = "linux")]
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::IdeError;

pub(super) fn relative_path(path: &str) -> Result<PathBuf, IdeError> {
    if path.contains('\0') {
        return Err(IdeError::invalid("A workspace path contains a NUL byte"));
    }
    if path.contains(['\\', ':']) {
        return Err(IdeError::outside());
    }
    let mut relative = PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::CurDir => {}
            Component::Normal(name) if !is_git_metadata(name) => relative.push(name),
            _ => return Err(IdeError::outside()),
        }
    }
    Ok(relative)
}

pub(super) fn is_git_metadata(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    #[cfg(windows)]
    let name = name.trim_end_matches([' ', '.']);
    name.eq_ignore_ascii_case(".git")
}

pub(super) fn resolve(
    root: &Path,
    relative: &Path,
    missing_leaf: bool,
) -> Result<PathBuf, IdeError> {
    // Recheck the registered root before resolving a request. A replacement alias must
    // never silently change the root authorized when the Space was opened.
    if root.canonicalize()? != root {
        return Err(IdeError::outside());
    }
    let mut target = root.to_path_buf();
    let mut components = relative.components().peekable();
    while let Some(Component::Normal(name)) = components.next() {
        target.push(name);
        let is_link = match target.symlink_metadata() {
            Ok(metadata) => metadata.is_symlink(),
            Err(error)
                if missing_leaf
                    && components.peek().is_none()
                    && error.kind() == io::ErrorKind::NotFound =>
            {
                break;
            }
            Err(error) => return Err(error.into()),
        };
        if is_link || cfg!(windows) {
            // Dangling links cannot establish containment and are rejected as well.
            target = target.canonicalize().map_err(|_| IdeError::outside())?;
            let suffix = target.strip_prefix(root).map_err(|_| IdeError::outside())?;
            if suffix.iter().any(is_git_metadata) {
                return Err(IdeError::outside());
            }
        }
    }
    Ok(target)
}

/// Validates the existing prefix of an agent's proposed file path.
pub(super) fn validate_planned_path(root: &Path, relative: &Path) -> Result<(), IdeError> {
    let mut prefix = PathBuf::new();
    for name in relative {
        prefix.push(name);
        match resolve(root, &prefix, true) {
            Ok(path) if !path.exists() => return Ok(()),
            Ok(_) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub(super) fn resolve_entry(
    root: &Path,
    relative: &Path,
    missing_leaf: bool,
) -> Result<PathBuf, IdeError> {
    // Resolve the entire path first, including any leaf symlink. A file operation
    // acts on that directory entry, while editing intentionally follows safe links.
    let resolved = resolve(root, relative, missing_leaf)?;
    let Some((parent, name)) = relative.parent().zip(relative.file_name()) else {
        return Err(IdeError::outside());
    };
    let entry = resolve(root, parent, false)?.join(name);
    if entry == resolved || entry.symlink_metadata()?.is_symlink() {
        Ok(entry)
    } else {
        Err(IdeError::outside())
    }
}

pub(super) fn wire_path(path: &Path) -> String {
    path.iter()
        .map(|component| component.to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Directory paths used by filesystem calls. Linux anchors operations to an
/// open directory rather than resolving a checked path a second time.
pub(super) struct Directory {
    path: PathBuf,
    #[cfg(target_os = "linux")]
    _handle: fs::File,
}

impl Directory {
    pub(super) fn pin(path: &Path) -> Result<Self, IdeError> {
        #[cfg(target_os = "linux")]
        {
            use std::ffi::CString;
            use std::os::fd::{AsRawFd, FromRawFd};
            use std::os::unix::ffi::OsStrExt;
            use std::os::unix::fs::OpenOptionsExt;

            let flags = libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            let mut directory = fs::OpenOptions::new()
                .read(true)
                .custom_flags(flags | libc::O_PATH)
                .open("/")?;
            for component in path.components() {
                match component {
                    Component::RootDir => continue,
                    Component::Normal(name) => {
                        let name =
                            CString::new(name.as_bytes()).map_err(|_| IdeError::outside())?;
                        // SAFETY: directory owns the input descriptor, and name is a live C string.
                        let fd = unsafe {
                            libc::openat(directory.as_raw_fd(), name.as_ptr(), flags | libc::O_PATH)
                        };
                        if fd < 0 {
                            let error = io::Error::last_os_error();
                            return Err(match error.raw_os_error() {
                                Some(libc::ELOOP | libc::ENOTDIR) => IdeError::outside(),
                                _ => error.into(),
                            });
                        }
                        // SAFETY: a successful openat returns a new owned descriptor.
                        directory = unsafe { fs::File::from_raw_fd(fd) };
                    }
                    _ => return Err(IdeError::outside()),
                }
            }
            let anchor = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
            if anchor.read_link()? != path {
                return Err(IdeError::outside());
            }
            Ok(Self {
                path: anchor,
                _handle: directory,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            if path.canonicalize()? != path {
                return Err(IdeError::outside());
            }
            Ok(Self {
                path: path.to_owned(),
            })
        }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn entry(path: &Path) -> Result<(Self, PathBuf), IdeError> {
        let (parent, name) = path
            .parent()
            .zip(path.file_name())
            .ok_or_else(IdeError::outside)?;
        let directory = Self::pin(parent)?;
        let entry = directory.path.join(name);
        Ok((directory, entry))
    }
}
