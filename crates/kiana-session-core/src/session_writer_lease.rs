//! 会话文件 writer lease：进程内共享、跨进程独占，并维护可读的持有者元数据。
//!
//! 设计取舍（见 `docs/wiki/reference/implementation/ARCHITECTURE-ADR.md` ADR-002）：
//! - **跨进程**：每个会话文件一个锁文件，由 `kiana-core` 的 `FileLock` 非阻塞独占；
//!   第二个进程得到 [`SessionWriterLeaseError::Busy`]，不写会话文件一个字节。
//! - **进程内**：同一进程的多个 `SessionManager`（例如 TUI rename 打开第二个 manager）
//!   共享同一个 `Arc` lease，只有一把内核锁；写入由 [`SessionWriterLease::lock`] 的
//!   `Mutex` 串行化。这与 TS `sessionLeases` 的进程内 refcount 语义一致。
//! - 内核在句柄关闭或进程退出时释放锁。目录协调锁保护锁文件的打开与清理，防止两个进程
//!   锁住同一路径的新旧文件。写入和留存清理共用这套规则。
//! - 持有者在 sidecar 锁旁写 `.<name>.lock.owner.json`（0600），只描述当前写者；死进程
//!   留下的元数据在下一次获取或状态查询时清理。接手通过 `.<name>.takeover` 请求标记
//!   通知旧写者协作降级，旧写者不在时内核锁已释放，可直接获取。

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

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

pub(crate) mod bound;
mod owner;
pub use owner::{
    DEFAULT_TAKEOVER_TIMEOUT, SessionLeaseOwner, TakeoverRequest, is_busy_with_owner, read_owner,
    takeover_requested,
};
use owner::{
    clear_takeover_if_owned, takeover_requested_path, write_private_json, write_takeover_request,
};

#[derive(Debug)]
struct LeaseInner {
    key: PathBuf,
    lock_path: PathBuf,
    file_lock: Option<SessionFileLock>,
    shareable: std::sync::atomic::AtomicBool,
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
    /// 获取新的独占租约；不等待或请求旧写者让出，也不共享进程内租约。
    pub fn try_acquire_fresh(session_file: &Path) -> Result<Self, SessionWriterLeaseError> {
        Self::acquire_fresh_for_session(session_file, None, false)
    }

    /// 获取（或加入）某个会话文件的 lease。
    pub fn acquire(session_file: &Path) -> Result<Self, SessionWriterLeaseError> {
        Self::acquire_for_session(session_file, None)
    }

    /// 获取 lease 并写入会话 id 元数据。
    pub fn acquire_with_session(
        session_file: &Path,
        session_id: &str,
    ) -> Result<Self, SessionWriterLeaseError> {
        Self::acquire_for_session(session_file, Some(session_id))
    }

    /// 获取 lease；元数据中的 `sessionId` 可为空。
    pub fn acquire_for_session(
        session_file: &Path,
        session_id: Option<&str>,
    ) -> Result<Self, SessionWriterLeaseError> {
        let key = lease_key(session_file);
        let lock_path = lock_path_for(&key);
        let mut registry = registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while let Some(existing) = registry.get(&key) {
            if let Some(inner) = existing.upgrade() {
                if !inner.shareable.load(std::sync::atomic::Ordering::Acquire) {
                    return Err(SessionWriterLeaseError::Busy {
                        path: session_file.display().to_string(),
                    });
                }
                return Ok(Self { inner });
            }
            // The last Arc is dropping. Let it release the kernel lock and remove this entry.
            registry = LEASE_RELEASED
                .wait(registry)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        // 持有注册表锁期间取内核锁：同一进程的两个线程不会同时误判“无人持有”。
        let lock_path_display = lock_path.display().to_string();
        let owner = SessionLeaseOwner::current(session_id);
        match SessionFileLock::try_acquire_for_lease(&key, &owner).map_err(|error| {
            SessionWriterLeaseError::Io {
                error,
                path: lock_path_display.clone(),
            }
        })? {
            Some(lock) => {
                let inner = Arc::new(LeaseInner {
                    key: key.clone(),
                    lock_path,
                    file_lock: Some(lock),
                    shareable: std::sync::atomic::AtomicBool::new(true),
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

    /// 旧版租约接手：写接手标记并等旧持有者释放，不绑定模型或分支选择。
    ///
    /// 协调锁下原子判断 sidecar 锁是否空闲；不会覆盖已由另一个新写者取得的锁。
    pub fn try_acquire_takeover(
        session_file: &Path,
        timeout: Duration,
    ) -> Result<Self, SessionWriterLeaseError> {
        Self::try_acquire_takeover_for_session(session_file, None, timeout)
    }

    /// 带会话 id 的接手入口。
    pub fn try_acquire_takeover_with_session(
        session_file: &Path,
        session_id: &str,
        timeout: Duration,
    ) -> Result<Self, SessionWriterLeaseError> {
        Self::try_acquire_takeover_for_session(session_file, Some(session_id), timeout)
    }

    fn try_acquire_takeover_for_session(
        session_file: &Path,
        session_id: Option<&str>,
        timeout: Duration,
    ) -> Result<Self, SessionWriterLeaseError> {
        let key = lease_key(session_file);
        let request = TakeoverRequest::current(session_id);
        write_takeover_request(&key, &request).map_err(|error| SessionWriterLeaseError::Io {
            error,
            path: takeover_path_for(&key).display().to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            // 接手必须等旧持有者（即使在同一进程）真正释放，不能共享它手里的 lease。
            match Self::acquire_fresh_for_session(session_file, session_id, true) {
                Ok(lease) => {
                    clear_takeover_if_owned(&key, &request);
                    return Ok(lease);
                }
                Err(SessionWriterLeaseError::Busy { .. }) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => {
                    clear_takeover_if_owned(&key, &request);
                    return Err(error);
                }
            }
        }
    }

    /// 获取独占的新 lease：若同进程已有 lease（或正在释放），返回 Busy 而不共享。
    pub(crate) fn acquire_fresh_for_session(
        session_file: &Path,
        session_id: Option<&str>,
        shareable: bool,
    ) -> Result<Self, SessionWriterLeaseError> {
        Self::acquire_fresh_inner(session_file, session_id, shareable)
    }

    fn acquire_fresh_inner(
        session_file: &Path,
        session_id: Option<&str>,
        shareable: bool,
    ) -> Result<Self, SessionWriterLeaseError> {
        let key = lease_key(session_file);
        let lock_path = lock_path_for(&key);
        let lock_path_display = lock_path.display().to_string();
        let mut registry = registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if registry.get(&key).and_then(Weak::upgrade).is_some() {
            return Err(SessionWriterLeaseError::Busy {
                path: session_file.display().to_string(),
            });
        }
        registry.remove(&key);
        let owner = SessionLeaseOwner::current(session_id);
        match SessionFileLock::try_acquire_for_lease(&key, &owner).map_err(|error| {
            SessionWriterLeaseError::Io {
                error,
                path: lock_path_display,
            }
        })? {
            Some(lock) => {
                let inner = Arc::new(LeaseInner {
                    key: key.clone(),
                    lock_path,
                    file_lock: Some(lock),
                    shareable: std::sync::atomic::AtomicBool::new(shareable),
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

    pub(crate) fn acquire_for_open(path: &Path) -> Result<Self, SessionWriterLeaseError> {
        Self::acquire_fresh_inner(path, None, false)
    }

    /// 初始化完成后允许既有的进程内克隆共享写锁。
    pub(crate) fn enable_sharing(&self) {
        self.inner
            .shareable
            .store(true, std::sync::atomic::Ordering::Release);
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

    /// Temporarily prevent any new shared handle from joining this lease.
    pub(crate) fn isolate_if_unique(&self) -> Option<LeaseIsolation> {
        let mut registry = registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let weak = Arc::downgrade(&self.inner);
        if Arc::strong_count(&self.inner) != 1
            || !registry
                .get(&self.inner.key)
                .is_some_and(|entry| Weak::ptr_eq(entry, &weak))
        {
            return None;
        }
        registry.remove(&self.inner.key);
        Some(LeaseIsolation {
            key: self.inner.key.clone(),
            inner: weak,
            restore: true,
        })
    }

    /// 当前是否有另一个存活窗口请求接手本会话。
    pub fn takeover_requested(&self) -> bool {
        takeover_requested_path(&self.inner.key)
    }

    /// 旧持有者降级完成后确认接手，清除请求标记。
    pub fn acknowledge_takeover(&self) {
        let _ = std::fs::remove_file(takeover_path_for(&self.inner.key));
    }
}

/// Restores registry visibility on rejection or unwinding; commit before dropping the lease.
pub(crate) struct LeaseIsolation {
    key: PathBuf,
    inner: Weak<LeaseInner>,
    restore: bool,
}

impl LeaseIsolation {
    pub(crate) fn commit(mut self) {
        self.restore = false;
    }
}

impl Drop for LeaseIsolation {
    fn drop(&mut self) {
        if !self.restore {
            return;
        }
        let mut registry = registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.inner.strong_count() != 0 {
            registry.insert(self.key.clone(), self.inner.clone());
        }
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
    sibling_hidden_path(key, ".lock")
}

/// 持有者元数据：`/a/b.jsonl` → `/a/.b.jsonl.lock.owner.json`。
pub(crate) fn owner_path_for(key: &Path) -> PathBuf {
    let mut name = lock_path_for(key);
    let file_name = name.file_name().unwrap_or_default().to_os_string();
    let mut owner_name = file_name;
    owner_name.push(".owner.json");
    name.set_file_name(owner_name);
    name
}

/// 接手请求标记：`/a/b.jsonl` → `/a/.b.jsonl.takeover`。
pub(crate) fn takeover_path_for(key: &Path) -> PathBuf {
    sibling_hidden_path(key, ".takeover")
}

fn sibling_hidden_path(key: &Path, suffix: &str) -> PathBuf {
    let parent = key.parent().unwrap_or_else(|| Path::new("."));
    let name = key.file_name().unwrap_or_default();
    let mut lock_name = std::ffi::OsString::from(".");
    lock_name.push(name);
    lock_name.push(suffix);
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
    owner_path: Option<PathBuf>,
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
                owner_path: None,
            }),
        )
    }

    pub(crate) fn try_acquire_for_lease(
        key: &Path,
        owner: &SessionLeaseOwner,
    ) -> io::Result<Option<Self>> {
        let coordination_path = coordination_path_for(key);
        let _coordination =
            FileLock::acquire_with_timeout(&coordination_path, Duration::from_secs(5))?;
        let Some(file) = FileLock::try_acquire_exclusive(lock_path_for(key))? else {
            return Ok(None);
        };
        let owner_path = owner_path_for(key);
        // 已拿到 sidecar 锁，旧元数据必然来自死进程；直接覆盖。
        write_private_json(&owner_path, &owner.to_json())?;
        Ok(Some(Self {
            file: Some(file),
            coordination_path,
            owner_path: Some(owner_path),
        }))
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
        // 先删持有者元数据，再释放 sidecar：新写者不会看到我们的旧元数据。
        if let Some(owner_path) = self.owner_path.take() {
            let _ = std::fs::remove_file(owner_path);
        }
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

    #[test]
    fn isolation_refuses_shared_lease_and_restores_registry_on_rejection() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.jsonl");
        let lease = SessionWriterLease::acquire(&path).unwrap();
        let shared = lease.clone();
        assert!(lease.isolate_if_unique().is_none());
        drop(shared);
        let isolation = lease.isolate_if_unique().expect("unique lease");
        assert!(SessionWriterLease::acquire(&path).is_err());
        drop(isolation);
        let shared = SessionWriterLease::acquire(&path).expect("registry restored");
        drop(shared);
        let isolation = lease.isolate_if_unique().expect("unique again");
        isolation.commit();
        drop(lease);
        assert!(SessionWriterLease::acquire_fresh_for_session(&path, None, true).is_ok());
    }

    #[test]
    fn fresh_lease_is_not_shared_until_initialization_finishes() {
        let directory =
            std::env::temp_dir().join(format!("kiana-lease-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("session.jsonl");
        let lease = SessionWriterLease::try_acquire_fresh(&path).unwrap();
        assert!(matches!(
            SessionWriterLease::acquire(&path),
            Err(SessionWriterLeaseError::Busy { .. })
        ));
        lease.enable_sharing();
        assert!(SessionWriterLease::acquire(&path).is_ok());
    }

    #[test]
    fn owner_metadata_is_private_and_removed_on_drop() {
        let directory =
            std::env::temp_dir().join(format!("kiana-lease-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("session.jsonl");
        let lease = SessionWriterLease::acquire_with_session(&path, "s-1").unwrap();
        let owner_path = owner_path_for(&lease.key());
        let owner = is_busy_with_owner(&path).expect("busy");
        assert_eq!(owner.pid, std::process::id());
        assert_eq!(owner.session_id.as_deref(), Some("s-1"));
        assert!(owner_path.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&owner_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        drop(lease);
        assert!(is_busy_with_owner(&path).is_none());
        assert!(!owner_path.exists());
        let _ = std::fs::remove_dir_all(directory);
    }
}
