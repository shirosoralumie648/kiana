//! 跨进程文件锁。
//!
//! 记忆写入是「读-改-写」：读取索引、计算新内容、temp+rename 覆盖。两个进程同时写时，
//! 只有一把锁能进入临界区；另一个在 `lock_timeout` 后返回 [`MemoryError::LockTimeout`]，
//! 不写任何字节。
//!
//! The kernel releases the lock when its file handle closes. Keep the lock file
//! in place so concurrent writers always lock the same inode.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::error::{MemoryError, MemoryResult, io_error};

/// 已持有的文件锁；`Drop` 时释放。
#[derive(Debug)]
pub struct FileLock {
    path: PathBuf,
    _file: File,
}

impl FileLock {
    /// 获取独占锁，最多等待 `timeout`。
    pub fn acquire(path: impl AsRef<Path>, timeout: Duration) -> MemoryResult<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
        }
        let started = Instant::now();
        loop {
            match Self::try_acquire(&path) {
                Ok(Some(lock)) => return Ok(lock),
                Ok(None) => {}
                Err(error) => return Err(error),
            }
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                return Err(MemoryError::LockTimeout {
                    path,
                    waited_ms: duration_millis(elapsed),
                });
            }
            let remaining = timeout.saturating_sub(elapsed);
            std::thread::sleep(remaining.min(Duration::from_millis(5)));
        }
    }

    fn try_acquire(path: &Path) -> MemoryResult<Option<Self>> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(|error| io_error(path, error))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self {
                path: path.to_path_buf(),
                _file: file,
            })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error))
                if error.kind() == io::ErrorKind::Interrupted =>
            {
                Ok(None)
            }
            Err(std::fs::TryLockError::Error(error)) => Err(io_error(path, error)),
        }
    }

    /// 锁文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }
}

pub(crate) fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_times_out_when_already_held() {
        let dir = std::env::temp_dir().join(format!(
            "kiana-memory-lock-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(".lock");
        let held = FileLock::acquire(&path, Duration::from_millis(100)).unwrap();
        let error = FileLock::acquire(&path, Duration::from_millis(60)).unwrap_err();
        assert!(matches!(error, MemoryError::LockTimeout { .. }));
        drop(held);
        let _ = FileLock::acquire(&path, Duration::from_millis(100)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
