//! Keep a Unix directory handle through a guarded publish so path replacement
//! cannot redirect rename, link, or verification to a different directory.

#[cfg(not(unix))]
use std::fs;
use std::fs::File;
use std::io;
use std::path::Path;

#[cfg(unix)]
mod unix {
    use super::*;
    use std::ffi::{CString, OsStr};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Component;

    pub(super) struct Entry {
        dir: File,
        name: CString,
    }

    impl Entry {
        pub(super) fn open(path: &Path) -> io::Result<Self> {
            let parent = path
                .parent()
                .filter(|path| path.is_absolute())
                .ok_or_else(bad_path)?;
            let name = c_string(path.file_name().ok_or_else(bad_path)?)?;
            let mut dir = File::open("/")?;
            for component in parent.components().skip(1) {
                let Component::Normal(part) = component else {
                    return Err(bad_path());
                };
                dir = open_at(&dir, &c_string(part)?, libc::O_DIRECTORY)?;
            }
            Ok(Self { dir, name })
        }

        pub(super) fn read(&self) -> io::Result<File> {
            open_at(&self.dir, &self.name, libc::O_NONBLOCK)
        }

        pub(super) fn move_to(&self, target: &Self) -> io::Result<()> {
            // SAFETY: both directories are live handles and both names are C strings.
            syscall(unsafe {
                libc::renameat(
                    self.dir.as_raw_fd(),
                    self.name.as_ptr(),
                    target.dir.as_raw_fd(),
                    target.name.as_ptr(),
                )
            })
        }

        pub(super) fn link_to(&self, target: &Self) -> io::Result<()> {
            // SAFETY: both directories are live handles and both names are C strings.
            syscall(unsafe {
                libc::linkat(
                    self.dir.as_raw_fd(),
                    self.name.as_ptr(),
                    target.dir.as_raw_fd(),
                    target.name.as_ptr(),
                    0,
                )
            })
        }
    }

    fn syscall(result: libc::c_int) -> io::Result<()> {
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn bad_path() -> io::Error {
        io::Error::new(io::ErrorKind::InvalidInput, "unsafe rewind path")
    }

    fn c_string(name: &OsStr) -> io::Result<CString> {
        CString::new(name.as_bytes()).map_err(|_| bad_path())
    }

    fn open_at(dir: &File, name: &CString, flags: libc::c_int) -> io::Result<File> {
        // SAFETY: the parent dir and NUL-terminated name outlive the call.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat returned a fresh owned descriptor.
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

#[cfg(unix)]
pub(super) struct Entry(unix::Entry);

#[cfg(not(unix))]
pub(super) struct Entry(std::path::PathBuf);

impl Entry {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        return Ok(Self(unix::Entry::open(path)?));
        #[cfg(not(unix))]
        Ok(Self(path.to_owned()))
    }

    pub(super) fn read(&self) -> io::Result<File> {
        #[cfg(unix)]
        return self.0.read();
        #[cfg(not(unix))]
        {
            if !self.0.symlink_metadata()?.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "not a regular file",
                ));
            }
            File::open(&self.0)
        }
    }

    pub(super) fn move_to(&self, target: &Self) -> io::Result<()> {
        #[cfg(unix)]
        return self.0.move_to(&target.0);
        #[cfg(not(unix))]
        fs::rename(&self.0, &target.0)
    }

    pub(super) fn link_to(&self, target: &Self) -> io::Result<()> {
        #[cfg(unix)]
        return self.0.link_to(&target.0);
        #[cfg(not(unix))]
        fs::hard_link(&self.0, &target.0)
    }
}
