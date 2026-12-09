//! Platform-specific diagnostic codes for model catalog filesystem errors.

use std::io::{self, ErrorKind};

pub(super) fn fs_error_details(error: &io::Error) -> (&'static str, &'static str) {
    platform_fs_error(error).unwrap_or_else(|| match error.kind() {
        ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
        ErrorKind::AlreadyExists => ("EEXIST", "file already exists"),
        ErrorKind::NotADirectory => ("ENOTDIR", "not a directory"),
        ErrorKind::IsADirectory => ("EISDIR", "illegal operation on a directory"),
        ErrorKind::InvalidInput => ("EINVAL", "invalid argument"),
        ErrorKind::StorageFull => ("ENOSPC", "no space left on device"),
        ErrorKind::ReadOnlyFilesystem => ("EROFS", "read-only file system"),
        ErrorKind::CrossesDevices => ("EXDEV", "invalid cross-device link"),
        ErrorKind::InvalidFilename => ("ENAMETOOLONG", "name too long"),
        _ => ("EUNKNOWN", "unknown error"),
    })
}

#[cfg(unix)]
fn platform_fs_error(error: &io::Error) -> Option<(&'static str, &'static str)> {
    match error.raw_os_error()? {
        libc::EPERM => Some(("EPERM", "operation not permitted")),
        // ErrorKind::FilesystemLoop is still unstable.
        libc::ELOOP => Some(("ELOOP", "too many symbolic links encountered")),
        _ => None,
    }
}

#[cfg(not(unix))]
fn platform_fs_error(_: &io::Error) -> Option<(&'static str, &'static str)> {
    None
}
