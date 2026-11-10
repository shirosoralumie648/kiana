//! 会话文件 writer lease：进程内共享、跨进程独占。
//!
//! 设计取舍（见 `docs/implementation/kiana-v1/ARCHITECTURE-ADR.md` ADR-002）：
//! - **跨进程**：每个会话文件一个 sidecar `<file>.lock`，`flock(LOCK_EX | LOCK_NB)`；
//!   第二个进程得到 [`SessionWriterLeaseError::Busy`]，不写会话文件一个字节。
//! - **进程内**：同一进程的多个 `SessionManager`（例如 TUI rename 打开第二个 manager）
//!   共享同一个 `Arc` lease，只有一把内核锁；写入由 [`SessionWriterLease::lock`] 的
//!   `Mutex` 串行化。这与 TS `sessionLeases` 的进程内 refcount 语义一致。
//! - 锁文件不删除；`flock` 在 fd 关闭/进程退出时由内核释放。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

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
    /// 锁文件打开/`flock` 失败。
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
    /// 保持 fd 存活；`flock` 在 fd 关闭时释放。
    _lock: FileLock,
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
        if registry
            .get(&self.key)
            .is_some_and(|weak| weak.strong_count() == 0)
        {
            registry.remove(&self.key);
        }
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
        // 清理已经释放的弱引用，避免长时间运行的进程累积条目。
        registry.retain(|_, weak| weak.strong_count() > 0);
        if let Some(existing) = registry.get(&key).and_then(Weak::upgrade) {
            return Ok(Self { inner: existing });
        }
        // 持有注册表锁期间取内核锁：同一进程的两个线程不会同时误判“无人持有”。
        let lock_path_display = lock_path.display().to_string();
        match FileLock::try_acquire_exclusive(&lock_path).map_err(|error| {
            SessionWriterLeaseError::Io {
                error,
                path: lock_path_display.clone(),
            }
        })? {
            Some(lock) => {
                let inner = Arc::new(LeaseInner {
                    key: key.clone(),
                    lock_path,
                    _lock: lock,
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
fn lock_path_for(key: &Path) -> PathBuf {
    let parent = key.parent().unwrap_or_else(|| Path::new("."));
    let name = key.file_name().unwrap_or_default();
    let mut lock_name = std::ffi::OsString::from(".");
    lock_name.push(name);
    lock_name.push(".lock");
    parent.join(lock_name)
}
