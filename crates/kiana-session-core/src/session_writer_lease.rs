//! 会话文件 writer lease：进程内共享、跨进程独占。
//!
//! 设计取舍（见 `docs/wiki/reference/implementation/ARCHITECTURE-ADR.md` ADR-002）：
//! - **跨进程**：每个会话文件一个锁文件，由 `kiana-core` 的 `FileLock` 非阻塞独占；
//!   第二个进程得到 [`SessionWriterLeaseError::Busy`]，不写会话文件一个字节。
//! - **进程内**：同一进程的多个 `SessionManager`（例如 TUI rename 打开第二个 manager）
//!   共享同一个 `Arc` lease，只有一把内核锁；写入由 [`SessionWriterLease::lock`] 的
//!   `Mutex` 串行化。这与 TS `sessionLeases` 的进程内 refcount 语义一致。
//! - 内核在句柄关闭或进程退出时释放锁。目录协调锁保护锁文件的打开与清理，防止两个进程
//!   锁住同一路径的新旧文件。写入和留存清理共用这套规则。

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;

use kiana_core::file_lock::FileLock;

/// lease 获取失败。
#[derive(Debug, thiserror::Error)]
pub enum SessionWriterLeaseError {
    /// 另一个进程持有该会话文件的写锁。
    #[error("Session file is busy (locked by another writer): {path}")]
    Busy {
        /// 会话文件路径。
        path: String,
    },
    /// 锁文件打开或独占失败。
    #[error("failed to acquire session writer lease: {error} ({path})")]
    Io {
        /// 底层 I/O 错误。
        error: std::io::Error,
        /// 锁文件路径。
        path: String,
    },
}

#[derive(Debug)]
struct LeaseInner {
    key: PathBuf,
    lock_path: PathBuf,
    file_lock: Option<SessionFileLock>,
    /// 进程内写串行化。所有通过同一 lease 的 append/rewrite 都必须持有它。
    write_lock: Mutex<()>,
}

impl Drop for LeaseInner {
    fn drop(&mut self) {
        let Some(registry) = REGISTRY.get() else {
            return;
        };
        let mut registry = registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        drop(self.file_lock.take());
        registry.remove(&self.key);
        LEASE_RELEASED.notify_all();
    }
}

/// 已持有的会话 writer lease；clone 共享同一把内核锁与进程内互斥量。
#[derive(Debug, Clone)]
pub struct SessionWriterLease {
    inner: Arc<LeaseInner>,
}

impl SessionWriterLease {
    /// 获取（或加入）某个会话文件的 lease。
    pub fn acquire(session_file: &Path) -> Result<Self, SessionWriterLeaseError> {
        let key = lease_key(session_file);
        let lock_path = lock_path_for(&key);
        let mut registry = registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while let Some(existing) = registry.get(&key) {
            if let Some(inner) = existing.upgrade() {
                return Ok(Self { inner });
            }
            // The last Arc is dropping. Let it release the kernel lock and remove this entry.
            registry = LEASE_RELEASED
                .wait(registry)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        // 持有注册表锁期间取内核锁：同一进程的两个线程不会同时误判“无人持有”。
        let lock_path_display = lock_path.display().to_string();
        match SessionFileLock::try_acquire(&key).map_err(|error| SessionWriterLeaseError::Io {
            error,
            path: lock_path_display.clone(),
        })? {
            Some(lock) => {
                let inner = Arc::new(LeaseInner {
                    key: key.clone(),
                    lock_path,
                    file_lock: Some(lock),
                    write_lock: Mutex::new(()),
                });
                registry.insert(key, Arc::downgrade(&inner));
                Ok(Self { inner })
            }
            None => Err(SessionWriterLeaseError::Busy {
                path: session_file.display().to_string(),
            }),
        }
    }

    /// 串行化同一进程内通过该 lease 的写入。
    pub fn lock(&self) -> MutexGuard<'_, ()> {
        self.inner
            .write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 规范化的 lease 键（通常等于会话文件的 canonical path）。
    pub fn key(&self) -> &Path {
        &self.inner.key
    }

    /// 锁文件路径。
    pub fn lock_path(&self) -> &Path {
        &self.inner.lock_path
    }
}

static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Weak<LeaseInner>>>> = OnceLock::new();
static LEASE_RELEASED: Condvar = Condvar::new();

fn registry() -> &'static Mutex<HashMap<PathBuf, Weak<LeaseInner>>> {
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// lease 键：文件存在时 canonicalize；不存在时 canonicalize 父目录后拼回文件名。
pub(crate) fn lease_key(session_file: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(session_file) {
        return canonical;
    }
    let parent = session_file.parent().unwrap_or_else(|| Path::new("."));
    let canonical_parent = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    match session_file.file_name() {
        Some(name) => canonical_parent.join(name),
        None => canonical_parent,
    }
}

/// sidecar 锁文件：`/a/b.jsonl` → `/a/.b.jsonl.lock`（隐藏、不以 `.jsonl` 结尾）。
pub(crate) fn lock_path_for(key: &Path) -> PathBuf {
    let parent = key.parent().unwrap_or_else(|| Path::new("."));
    let name = key.file_name().unwrap_or_default();
    let mut lock_name = std::ffi::OsString::from(".");
    lock_name.push(name);
    lock_name.push(".lock");
    parent.join(lock_name)
}

pub(crate) fn coordination_path_for(key: &Path) -> PathBuf {
    key.with_file_name(".session-writer-coordination.lock")
}

/// 独立的跨进程锁，也用于需要排斥进程内租约的留存维护。
#[derive(Debug)]
pub(crate) struct SessionFileLock {
    file: Option<FileLock>,
    coordination_path: PathBuf,
}

impl SessionFileLock {
    pub(crate) fn try_acquire(key: &Path) -> io::Result<Option<Self>> {
        let coordination_path = coordination_path_for(key);
        let _coordination =
            FileLock::acquire_with_timeout(&coordination_path, Duration::from_secs(5))?;
        Ok(
            FileLock::try_acquire_exclusive(lock_path_for(key))?.map(|file| Self {
                file: Some(file),
                coordination_path,
            }),
        )
    }
}

impl Drop for SessionFileLock {
    fn drop(&mut self) {
        let Ok(_coordination) =
            FileLock::acquire_with_timeout(&self.coordination_path, Duration::from_millis(100))
        else {
            // 内核仍会释放锁，下一次获取此会话锁时可以回收文件。
            return;
        };
        if let Some(file) = self.file.take() {
            let path = file.path().to_path_buf();
            // Windows 也要在关闭锁文件句柄后才能清理。
            drop(file);
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn dropping_last_lease_races_with_reacquisition() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.jsonl");
        let barrier = Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..512 {
                    let lease = SessionWriterLease::acquire(&path).unwrap();
                    barrier.wait();
                    drop(lease);
                    barrier.wait();
                }
            });
            let mut results = Vec::new();
            for _ in 0..512 {
                barrier.wait();
                results.push(SessionWriterLease::acquire(&path).map(drop));
                barrier.wait();
            }
            assert!(results.into_iter().all(|result| result.is_ok()));
        });
    }
}
