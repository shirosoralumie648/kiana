//! Unix file identity and directory-relative handles for guarded workspace edits.

use std::ffi::{CString, OsStr};
use std::fs::{File, Metadata};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
use std::path::{Component, Path};

const NO_FOLLOW: libc::c_int = libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;
const DIRECTORY: libc::c_int = libc::O_RDONLY | NO_FOLLOW | libc::O_DIRECTORY;

pub(super) type Identity = (u64, u64);

pub(super) fn file_identity(metadata: &Metadata) -> Identity {
    (metadata.dev(), metadata.ino())
}

pub(super) fn check_regular_file(metadata: &Metadata) -> io::Result<()> {
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.mode() & 0o6000 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected a regular file without hard links or elevated mode bits",
        ));
    }
    Ok(())
}

pub(super) struct Handle(File);

impl Handle {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let mut directory = Self(open(libc::AT_FDCWD, OsStr::new("/"), DIRECTORY, 0)?);
        for component in path.components() {
            match component {
                Component::RootDir => {}
                Component::Normal(name) => directory = directory.child(name)?,
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "expected an absolute canonical workspace path",
                    ));
                }
            }
        }
        Ok(directory)
    }

    pub(super) fn child(&self, name: &OsStr) -> io::Result<Self> {
        open(self.0.as_raw_fd(), name, DIRECTORY, 0).map(Self)
    }

    pub(super) fn open_file(&self, name: &OsStr) -> io::Result<File> {
        open(self.0.as_raw_fd(), name, libc::O_RDONLY | NO_FOLLOW, 0)
    }

    pub(super) fn create_file(&self, name: &OsStr) -> io::Result<File> {
        open(
            self.0.as_raw_fd(),
            name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | NO_FOLLOW,
            0o600,
        )
    }

    pub(super) fn replace(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let parent = self.0.as_raw_fd();
        let from = CString::new(from.as_bytes())?;
        let to = CString::new(to.as_bytes())?;
        // SAFETY: the directory and both names remain valid for renameat.
        let result = unsafe { libc::renameat(parent, from.as_ptr(), parent, to.as_ptr()) };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub(super) fn remove(&self, name: &OsStr) {
        if let Ok(name) = CString::new(name.as_bytes()) {
            // SAFETY: the directory and the name remain valid for unlinkat.
            unsafe { libc::unlinkat(self.0.as_raw_fd(), name.as_ptr(), 0) };
        }
    }

    pub(super) fn file_identity(&self, _name: &OsStr, metadata: &Metadata) -> io::Result<Identity> {
        Ok(file_identity(metadata))
    }

    pub(super) fn same_directory(&self, other: &Self) -> io::Result<bool> {
        let own = file_identity(&self.0.metadata()?);
        let other = file_identity(&other.0.metadata()?);
        Ok(own == other)
    }
}

fn open(
    parent: libc::c_int,
    name: &OsStr,
    flags: libc::c_int,
    mode: libc::c_uint,
) -> io::Result<File> {
    let name = CString::new(name.as_bytes())?;
    // SAFETY: the directory and name remain valid for openat. The mode uses an
    // integer type wide enough for the C variadic argument on Unix.
    let fd = unsafe { libc::openat(parent, name.as_ptr(), flags, mode) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a newly owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}
