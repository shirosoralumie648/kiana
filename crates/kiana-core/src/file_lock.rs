//! 跨进程独占文件锁。关闭文件句柄时由内核释放，进程异常退出同样适用。
//! 保留锁文件，避免并发进程在路径被替换后锁住不同的文件。

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// 已持有的独占文件锁，随文件句柄关闭而释放。
#[derive(Debug)]
pub struct FileLock {
    path: PathBuf,
    _file: File,
}

impl FileLock {
    /// 尝试获取独占锁。不等待其他持有者，遇到竞争时返回 `Ok(None)`。
    pub fn try_acquire_exclusive(path: impl AsRef<Path>) -> io::Result<Option<Self>> {
        let path = path.as_ref();
        let file = open_lock_file(path)?;
        Ok(try_lock(&file)?.then(|| Self {
            path: path.to_path_buf(),
            _file: file,
        }))
    }

    /// 等待独占锁，竞争超过 `timeout` 时返回 `io::ErrorKind::TimedOut`。
    /// 即使超时为零也会尝试获取一次。
    pub fn acquire_with_timeout(path: impl AsRef<Path>, timeout: Duration) -> io::Result<Self> {
        const RETRY_INTERVAL: Duration = Duration::from_millis(10);
        let started = Instant::now();
        let path = path.as_ref();
        let file = open_lock_file(path)?;

        loop {
            if try_lock(&file)? {
                return Ok(Self {
                    path: path.to_path_buf(),
                    _file: file,
                });
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("timed out acquiring file lock {}", path.display()),
                ));
            }
            std::thread::sleep(remaining.min(RETRY_INTERVAL));
        }
    }

    /// 锁文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn open_lock_file(path: &Path) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

fn try_lock(file: &File) -> io::Result<bool> {
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(true),
            Err(TryLockError::WouldBlock) => return Ok(false),
            Err(TryLockError::Error(error)) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_open_description_conflicts_and_release_unblocks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.lock");
        let first = FileLock::try_acquire_exclusive(&path)
            .unwrap()
            .expect("first lock");
        // `flock` 绑定 open file description：同一进程的第二次 open 也会冲突。
        assert!(FileLock::try_acquire_exclusive(&path).unwrap().is_none());
        drop(first);
        assert!(FileLock::try_acquire_exclusive(&path).unwrap().is_some());
    }

    #[test]
    fn lock_file_is_not_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.lock");
        {
            let _lock = FileLock::try_acquire_exclusive(&path).unwrap().unwrap();
        }
        assert!(path.exists());
    }

    #[test]
    fn bounded_acquire_times_out_and_retries_after_release() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.lock");
        let first = FileLock::acquire_with_timeout(&path, Duration::ZERO).unwrap();
        let timeout = Duration::from_millis(20);
        let started = Instant::now();
        let error = FileLock::acquire_with_timeout(&path, timeout).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() >= timeout);

        let releaser = std::thread::spawn(move || drop(first));
        let next = FileLock::acquire_with_timeout(&path, Duration::from_secs(2)).unwrap();
        releaser.join().unwrap();
        assert_eq!(next.path(), path);
    }
}
