//! 进程级环境变量守卫。
//!
//! 同一个测试二进制里的测试共享进程环境，改环境变量的测试必须串行执行。所有守卫都先拿
//! 同一条进程级锁（同步 [`lock`] / 异步 [`lock_async`]）：不同测试文件是不同进程，互不
//! 影响。同步锁同一线程可重入（同时持有多个 [`EnvGuard`] 不会死锁）；异步锁不可重入，
//! 也不要跨 `.await` 持有同步锁——异步测试用 [`EnvGuard::clear_async`] 等 `*_async`
//! 构造，它们走 [`lock_async`]。两种锁共用同一份状态，同步与异步测试互相排斥。
//!
//! 守卫构造时记下旧值，Drop 时按相反顺序恢复。并发测试必须持有守卫（或先 [`lock`]）
//! 才能读写环境变量。

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::thread::ThreadId;

/// 锁的当前持有者：同步线程（按 `ThreadId` 可重入）或异步任务。
enum LockOwner {
    Thread(ThreadId),
    Async,
}

struct LockState {
    owner: Option<LockOwner>,
    depth: usize,
}

static ENV_LOCK: Mutex<LockState> = Mutex::new(LockState {
    owner: None,
    depth: 0,
});
static ENV_LOCK_READY: Condvar = Condvar::new();

fn release() {
    let mut state = ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    state.depth -= 1;
    if state.depth == 0 {
        state.owner = None;
        ENV_LOCK_READY.notify_all();
    }
}

/// 同步环境变量锁的凭据。持有期间可以读写环境变量；同一线程可重入。
///
/// 不要跨 `.await` 持有；异步测试用 [`lock_async`]。
pub struct EnvLock {
    _private: (),
}

impl Drop for EnvLock {
    fn drop(&mut self) {
        release();
    }
}

/// 取得同步的进程级环境变量锁。同一线程可以重入：多次 `lock()` 只在最外层释放时解锁。
pub fn lock() -> EnvLock {
    let me = std::thread::current().id();
    let mut state = ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    loop {
        let reentrant = matches!(&state.owner, Some(LockOwner::Thread(owner)) if *owner == me);
        if state.owner.is_none() {
            state.owner = Some(LockOwner::Thread(me));
            state.depth = 1;
            return EnvLock { _private: () };
        }
        if reentrant {
            state.depth += 1;
            return EnvLock { _private: () };
        }
        state = ENV_LOCK_READY
            .wait(state)
            .unwrap_or_else(|error| error.into_inner());
    }
}

/// 异步环境变量锁的凭据。持有期间可以读写环境变量；同一任务不可重入。
pub struct AsyncEnvLock {
    _private: (),
}

impl Drop for AsyncEnvLock {
    fn drop(&mut self) {
        release();
    }
}

/// 取得异步的进程级环境变量锁。
///
/// 等待时用 `tokio::task::yield_now` 让出执行权，可以在 `#[tokio::test]`（含
/// `flavor = "multi_thread"`）里跨 `.await` 持有。同一任务不可重入：再次 `lock_async()`
/// 会等自己释放。
pub async fn lock_async() -> AsyncEnvLock {
    loop {
        {
            let mut state = ENV_LOCK.lock().unwrap_or_else(|error| error.into_inner());
            if state.owner.is_none() {
                state.owner = Some(LockOwner::Async);
                state.depth = 1;
                return AsyncEnvLock { _private: () };
            }
        }
        tokio::task::yield_now().await;
    }
}

/// 能当作环境变量值的类型；`None` 表示删除这个变量。
pub trait EnvValue {
    /// 转成 `Some(值)` 设置，或 `None` 删除。
    fn into_env_value(self) -> Option<OsString>;
}

macro_rules! impl_env_value {
    ($($type:ty),+ $(,)?) => {
        $(
            impl EnvValue for $type {
                fn into_env_value(self) -> Option<OsString> {
                    let value: &OsStr = self.as_ref();
                    Some(value.to_os_string())
                }
            }
        )+
    };
}

impl_env_value!(
    &str, String, &String, &OsStr, OsString, &OsString, &Path, PathBuf, &PathBuf,
);

impl<T: AsRef<OsStr>> EnvValue for Option<T> {
    fn into_env_value(self) -> Option<OsString> {
        self.map(|value| value.as_ref().to_os_string())
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "测试工具箱：环境变量守卫在持锁时读写进程环境"
)]
fn set_var_raw(key: &str, value: &OsStr) {
    // SAFETY: 调用方持有进程级 ENV_LOCK，测试二进制内对这些环境变量的读写已串行化。
    unsafe { std::env::set_var(key, value) };
}

#[expect(
    clippy::disallowed_methods,
    reason = "测试工具箱：环境变量守卫在持锁时读写进程环境"
)]
fn remove_var_raw(key: &str) {
    // SAFETY: 调用方持有进程级 ENV_LOCK，测试二进制内对这些环境变量的读写已串行化。
    unsafe { std::env::remove_var(key) };
}

/// 守卫持有的锁：同步或异步。
#[allow(dead_code, reason = "字段只用于 Drop 持锁")]
enum GuardLock {
    Sync(EnvLock),
    Async(AsyncEnvLock),
}

/// 进程级环境变量守卫：构造时记下旧值，Drop 时按相反顺序恢复。
pub struct EnvGuard {
    _lock: GuardLock,
    saved: Vec<(String, Option<OsString>)>,
}

impl EnvGuard {
    /// 取得同步锁，不做任何改动；之后用 [`set_value`](Self::set_value)/[`remove`](Self::remove) 改。
    pub fn new() -> Self {
        Self {
            _lock: GuardLock::Sync(lock()),
            saved: Vec::new(),
        }
    }

    /// 取得异步锁（可跨 `.await` 持有），不做任何改动。
    pub async fn new_async() -> Self {
        Self {
            _lock: GuardLock::Async(lock_async().await),
            saved: Vec::new(),
        }
    }

    /// 清空 `keys` 列出的变量，Drop 时恢复。
    pub fn clear(keys: &[&str]) -> Self {
        let mut guard = Self::new();
        for key in keys {
            guard.remove(key);
        }
        guard
    }

    /// 异步版本的 [`clear`](Self::clear)：拿异步锁，可以跨 `.await` 持有。
    pub async fn clear_async(keys: &[&str]) -> Self {
        let mut guard = Self::new_async().await;
        for key in keys {
            guard.remove(key);
        }
        guard
    }

    /// 设一个变量，Drop 时恢复旧值。
    pub fn set(key: &str, value: impl EnvValue) -> Self {
        let mut guard = Self::new();
        guard.set_value(key, value);
        guard
    }

    /// 异步版本的 [`set`](Self::set)：拿异步锁，可以跨 `.await` 持有。
    pub async fn set_async(key: &str, value: impl EnvValue) -> Self {
        let mut guard = Self::new_async().await;
        guard.set_value(key, value);
        guard
    }

    /// 删一个变量，Drop 时恢复旧值。
    pub fn unset(key: &str) -> Self {
        let mut guard = Self::new();
        guard.remove(key);
        guard
    }

    /// 一次设多个变量。
    pub fn set_many<V: EnvValue + Clone>(pairs: &[(&str, V)]) -> Self {
        let mut guard = Self::new();
        for (key, value) in pairs {
            guard.set_value(key, value.clone());
        }
        guard
    }

    /// 修改已有守卫：记下旧值（同一个键只记第一次）后设置。旧值被新值替换，不追加。
    pub fn set_value(&mut self, key: &str, value: impl EnvValue) {
        let value = value.into_env_value();
        self.remember(key);
        match value {
            Some(value) => set_var_raw(key, &value),
            None => remove_var_raw(key),
        }
    }

    /// 修改已有守卫：记下旧值后删除。
    pub fn remove(&mut self, key: &str) {
        self.remember(key);
        remove_var_raw(key);
    }

    /// 把 `dir` 前置到 `PATH`（用平台的 PATH 分隔符，`std::env::join_paths`）。
    pub fn prepend_path(&mut self, dir: &Path) {
        let mut paths = vec![dir.to_path_buf()];
        if let Some(previous) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&previous));
        }
        let joined = std::env::join_paths(&paths).expect("PATH 含平台分隔符");
        self.set_value("PATH", joined);
    }

    fn remember(&mut self, key: &str) {
        if !self.saved.iter().any(|(saved_key, _)| saved_key == key) {
            self.saved.push((key.to_string(), std::env::var_os(key)));
        }
    }
}

impl Default for EnvGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, previous) in self.saved.drain(..).rev() {
            match previous {
                Some(value) => set_var_raw(&key, &value),
                None => remove_var_raw(&key),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn assert_test_value(key: &str, expected: &str) {
        // 失败时只报告测试设置的预期值，不输出进程里的实际值。
        match std::env::var(key) {
            Ok(value) => assert!(value == expected, "{key} 应为测试值 {expected}"),
            Err(std::env::VarError::NotPresent) => panic!("测试变量 {key} 未设置"),
            Err(std::env::VarError::NotUnicode(_)) => panic!("测试变量 {key} 不是有效的 Unicode"),
        }
    }

    #[test]
    fn set_restores_previous_value() {
        let _lock = lock();
        set_var_raw("KIANA_TEST_SUPPORT_SET", OsStr::new("before"));
        {
            let _guard = EnvGuard::set("KIANA_TEST_SUPPORT_SET", "after");
            assert_test_value("KIANA_TEST_SUPPORT_SET", "after");
        }
        assert_test_value("KIANA_TEST_SUPPORT_SET", "before");
        remove_var_raw("KIANA_TEST_SUPPORT_SET");
    }

    #[test]
    fn set_value_replaces_inherited_value_instead_of_appending() {
        // 父进程已有同名变量（如 KIANA_OFFLINE=0）时，set_value 必须是替换。
        let _lock = lock();
        set_var_raw("KIANA_TEST_SUPPORT_INHERITED", OsStr::new("0"));
        let mut guard = EnvGuard::new();
        guard.set_value("KIANA_TEST_SUPPORT_INHERITED", "1");
        assert_test_value("KIANA_TEST_SUPPORT_INHERITED", "1");
        drop(guard);
        assert_test_value("KIANA_TEST_SUPPORT_INHERITED", "0");
        remove_var_raw("KIANA_TEST_SUPPORT_INHERITED");
    }

    #[test]
    fn clear_removes_and_restores() {
        let _lock = lock();
        set_var_raw("KIANA_TEST_SUPPORT_CLEAR_A", OsStr::new("a"));
        set_var_raw("KIANA_TEST_SUPPORT_CLEAR_B", OsStr::new("b"));
        {
            let _guard =
                EnvGuard::clear(&["KIANA_TEST_SUPPORT_CLEAR_A", "KIANA_TEST_SUPPORT_CLEAR_B"]);
            assert!(std::env::var_os("KIANA_TEST_SUPPORT_CLEAR_A").is_none());
            assert!(std::env::var_os("KIANA_TEST_SUPPORT_CLEAR_B").is_none());
        }
        assert_test_value("KIANA_TEST_SUPPORT_CLEAR_A", "a");
        assert_test_value("KIANA_TEST_SUPPORT_CLEAR_B", "b");
        remove_var_raw("KIANA_TEST_SUPPORT_CLEAR_A");
        remove_var_raw("KIANA_TEST_SUPPORT_CLEAR_B");
    }

    #[test]
    fn lock_is_reentrant_on_one_thread() {
        let outer = lock();
        let inner = lock();
        drop(inner);
        drop(outer);
        let _again = lock();
    }

    #[test]
    fn nested_guards_restore_in_reverse_order() {
        let _lock = lock();
        set_var_raw("KIANA_TEST_SUPPORT_NESTED", OsStr::new("0"));
        {
            let mut outer = EnvGuard::new();
            outer.set_value("KIANA_TEST_SUPPORT_NESTED", "1");
            let mut inner = EnvGuard::new();
            inner.set_value("KIANA_TEST_SUPPORT_NESTED", "2");
            assert_test_value("KIANA_TEST_SUPPORT_NESTED", "2");
            drop(inner);
            assert_test_value("KIANA_TEST_SUPPORT_NESTED", "1");
        }
        assert_test_value("KIANA_TEST_SUPPORT_NESTED", "0");
        remove_var_raw("KIANA_TEST_SUPPORT_NESTED");
    }

    #[test]
    fn prepend_path_puts_dir_first() {
        let _lock = lock();
        let old = std::env::var_os("PATH").unwrap_or_default();
        let mut guard = EnvGuard::new();
        guard.prepend_path(Path::new("/kiana/test/bin"));
        let path = std::env::var_os("PATH").expect("prepend_path 应设置 PATH");
        let paths: Vec<_> = std::env::split_paths(&path).collect();
        assert!(
            paths.first().map(PathBuf::as_path) == Some(Path::new("/kiana/test/bin")),
            "测试目录应位于 PATH 首位"
        );
        assert_eq!(paths.len(), std::env::split_paths(&old).count() + 1);
        drop(guard);
        assert!(
            std::env::var_os("PATH").unwrap_or_default() == old,
            "守卫释放后应恢复原 PATH"
        );
    }

    #[tokio::test]
    async fn async_guard_sets_and_restores() {
        let previous = std::env::var_os("KIANA_TEST_SUPPORT_ASYNC");
        let mut guard = EnvGuard::new_async().await;
        guard.set_value("KIANA_TEST_SUPPORT_ASYNC", "on");
        assert_test_value("KIANA_TEST_SUPPORT_ASYNC", "on");
        drop(guard);
        assert!(
            std::env::var_os("KIANA_TEST_SUPPORT_ASYNC") == previous,
            "异步守卫释放后应恢复原环境变量"
        );
    }
}
