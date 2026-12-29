//! Hold the ledger's shared lease while the CLI copies its data.

use std::fs::File;
use std::io;
use std::path::Path;

use super::{CliError, storage};
#[cfg(unix)]
use crate::sessions_cli::headers::open_regular;

pub(super) fn lock_ledger(directory: &Path) -> Result<Option<File>, CliError> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let file = match open_regular(&directory.join("owner.lock")) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(storage(error)),
        };
        loop {
            // SAFETY: file keeps the descriptor open for this nonblocking lock attempt.
            let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
            if result == 0 {
                return Ok(Some(file));
            }
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::WouldBlock => {
                    return Err((3, "Session is owned by a live process".to_owned()));
                }
                io::ErrorKind::Interrupted => {}
                _ => return Err(storage(error)),
            }
        }
    }
    #[cfg(not(unix))]
    {
        if directory.join("owner.json").try_exists().map_err(storage)? {
            return Err((3, "Session may be owned by a live process".to_owned()));
        }
        #[cfg(windows)]
        return lock_windows_ledger(&directory.join("owner.lock"));
        #[cfg(not(windows))]
        Ok(None)
    }
}

#[cfg(windows)]
fn lock_windows_ledger(path: &Path) -> Result<Option<File>, CliError> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};

    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const REPARSE_POINT: u32 = 0x0400;
    // Match the writer's kernel lock without creating or changing the sidecar.
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(storage(error)),
    };
    let metadata = file.metadata().map_err(storage)?;
    if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 {
        return Err(storage("Expected a regular ledger lock file"));
    }
    match file.try_lock_shared() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => {
            Err((3, "Session is owned by a live process".to_owned()))
        }
        Err(std::fs::TryLockError::Error(error)) => Err(storage(error)),
    }
}
