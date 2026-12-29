//! Local filesystem primitives shared by the durable stores.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::Path;
use std::time::{Duration, Instant};

const LOCK_TIMEOUT: Duration = Duration::from_secs(2);
const INITIAL_DELAY: Duration = Duration::from_millis(5);
const MAX_DELAY: Duration = Duration::from_millis(50);

struct LockRetry {
    deadline: Instant,
    delay: Duration,
}

impl LockRetry {
    fn new() -> Self {
        Self {
            deadline: Instant::now() + LOCK_TIMEOUT,
            delay: INITIAL_DELAY,
        }
    }

    fn next_delay(&mut self) -> io::Result<Duration> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(ErrorKind::TimedOut, "file lock is busy"));
        }
        let delay = self.delay.min(remaining);
        self.delay = (self.delay * 2).min(MAX_DELAY);
        Ok(delay)
    }
}

pub(crate) fn open_lock(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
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
    match options.clone().create_new(true).open(path) {
        Ok(file) => {
            file.sync_all()?;
            sync_directory(parent_directory(path))?;
            Ok(file)
        }
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            let file = options.open(path)?;
            let metadata = file.metadata()?;
            if !metadata.is_file() || is_path_link(&metadata) {
                return Err(io::Error::new(ErrorKind::InvalidData, "invalid lock file"));
            }
            Ok(file)
        }
        Err(error) => Err(error),
    }
}

#[cfg(not(windows))]
pub(crate) fn is_path_link(metadata: &fs::Metadata) -> bool {
    metadata.is_symlink()
}

#[cfg(windows)]
pub(crate) fn is_path_link(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Open an existing lock without creating or changing the ledger.
pub(crate) fn open_existing_lock(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || is_path_link(&metadata) {
        return Err(io::Error::new(ErrorKind::InvalidData, "invalid lock file"));
    }
    Ok(file)
}

/// A concurrent fork can hold another descriptor until the child execs.
/// Release the advisory lock at the end of the transaction even in that gap.
#[derive(Debug)]
pub(crate) struct WriterLease(File);

impl Drop for WriterLease {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Synchronous callers on an executor thread cannot yield during contention.
pub(crate) fn lock_file(file: File) -> io::Result<WriterLease> {
    if tokio::runtime::Handle::try_current().is_ok() {
        file.try_lock()?;
        return Ok(WriterLease(file));
    }
    lock_file_blocking(file)
}

pub(crate) fn lock_file_blocking(file: File) -> io::Result<WriterLease> {
    let mut retry = LockRetry::new();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(WriterLease(file)),
            Err(fs::TryLockError::Error(error)) => return Err(error),
            Err(fs::TryLockError::WouldBlock) => std::thread::sleep(retry.next_delay()?),
        }
    }
}

pub(crate) fn create_dir_all(path: &Path) -> io::Result<()> {
    create_directories(path, sync_directory)
}

fn create_directories(
    path: &Path,
    mut sync: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut ancestor = path;
    while !ancestor.as_os_str().is_empty() {
        match fs::metadata(ancestor) {
            Ok(metadata) if metadata.is_dir() => break,
            Ok(_) => return Err(io::Error::from(ErrorKind::NotADirectory)),
            Err(error) if error.kind() == ErrorKind::NotFound => missing.push(ancestor),
            Err(error) => return Err(error),
        }
        ancestor = ancestor.parent().unwrap_or(Path::new(""));
    }
    // A previous attempt may have created the last visible directory before its parent
    // sync failed. Confirm that entry before creating or using any deeper directories.
    if ancestor.parent().is_some() {
        sync(parent_directory(ancestor))?;
    }
    for directory in missing.into_iter().rev() {
        match fs::create_dir(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists && directory.is_dir() => {}
            Err(error) => return Err(error),
        }
        sync(parent_directory(directory))?;
    }
    Ok(())
}

fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

#[cfg(not(windows))]
pub(crate) fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(windows)]
pub(crate) fn sync_directory(path: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let result = OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .and_then(|directory| directory.sync_all());
    // Windows filesystems can reject flushing a directory handle. File installation uses
    // write-through replacement on Windows to persist the new directory entry in that case.
    const DIRECTORY_FLUSH_UNAVAILABLE: [i32; 5] = [1, 5, 6, 50, 87];
    match result {
        Err(error)
            if error
                .raw_os_error()
                .is_some_and(|code| DIRECTORY_FLUSH_UNAVAILABLE.contains(&code))
                && fs::metadata(path)?.is_dir() =>
        {
            Ok(())
        }
        result => result,
    }
}

#[cfg(not(windows))]
pub(crate) fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

#[cfg(windows)]
pub(crate) fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }

    fn rename_path(path: &Path) -> io::Result<Vec<u16>> {
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::from(ErrorKind::InvalidInput))?;
        let path = fs::canonicalize(parent_directory(path))?.join(name);
        let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::from(ErrorKind::InvalidInput));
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

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::{Command, Stdio};

    use super::*;

    #[test]
    fn retry_syncs_directory_left_by_an_interrupted_creation() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().join("parent");
        let target = parent.join("target");
        let error = create_directories(&target, |path| {
            if path == temp.path() {
                return Err(io::Error::other("injected directory sync failure"));
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "injected directory sync failure");
        assert!(parent.is_dir());
        assert!(!target.exists());

        let mut synced = Vec::new();
        create_directories(&target, |path| {
            synced.push(path.to_owned());
            Ok(())
        })
        .unwrap();
        assert_eq!(synced, [temp.path(), parent.as_path()]);
        assert!(target.is_dir());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_writer_lease_releases_even_with_a_duplicate_descriptor() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("writer.lock");
        let writer = open_lock(&path).unwrap();
        let inherited = writer.try_clone().unwrap();
        let lease = lock_file(writer).unwrap();
        let contender = open_lock(&path).unwrap();
        assert!(matches!(
            contender.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        drop(lease);
        contender.try_lock().unwrap();
        drop(inherited);
    }

    #[test]
    fn writer_lock_is_exclusive_across_processes() {
        const CHILD_PATH: &str = "KIANA_TEST_DURABLE_LOCK_CHILD_PATH";
        const READY: &str = "writer lock acquired";
        if let Some(path) = std::env::var_os(CHILD_PATH) {
            let _guard = lock_file_blocking(open_lock(Path::new(&path)).unwrap()).unwrap();
            println!("{READY}");
            io::stdout().flush().unwrap();
            io::stdin().read_exact(&mut [0]).unwrap();
            return;
        }

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("writer.lock");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                concat!(
                    module_path!(),
                    "::writer_lock_is_exclusive_across_processes"
                )
                .strip_prefix("kiana_core::")
                .unwrap(),
                "--nocapture",
            ])
            .env(CHILD_PATH, &path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        assert!(stdout.by_ref().lines().any(|line| line.unwrap() == READY));

        let contender = open_lock(&path).unwrap();
        assert!(matches!(
            contender.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
        child.stdin.take().unwrap().write_all(b"x").unwrap();
        assert!(child.wait().unwrap().success());
        contender.try_lock().unwrap();
    }
}
