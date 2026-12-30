//! 配置文件的原子替换与目录锁。读改写调用方应先持有文件锁，再读取当前内容并写回。

pub use crate::auth::lock::{
    LockError, LockGuard, acquire_lock_sync_with_retry, acquire_lock_sync_with_retry_at,
};
pub use kiana_core::atomic_file::{AtomicWriteMode, write_atomic};
pub(crate) use kiana_core::atomic_file::{WritePhase, replace_atomic};
