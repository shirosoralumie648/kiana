//! TUI keybindings and compatibility exports for the shared keybinding manager.

use std::borrow::Borrow;
use std::cell::RefCell;
use std::fmt;
use std::ops::Deref;
use std::rc::Rc;

pub use kiana_core::keybindings::*;

thread_local! {
    /// 线程本地全局键位管理器；每次重载直接替换 [`Rc`]，旧实例在无活跃借用后立即释放。
    static GLOBAL_KEYBINDINGS: RefCell<Option<Rc<KeybindingsManager>>> = const { RefCell::new(None) };
}

/// Read-only handle to the thread-local global [`KeybindingsManager`].
///
/// Holds an [`Rc`] snapshot so callers can inspect bindings while [`set_keybindings`]
/// or [`reset_global_keybindings`] replaces and deallocates the previous manager without
/// leaking memory or triggering `RefCell` borrow conflicts.
///
/// Intentionally does not implement [`Clone`] itself so `get_keybindings().clone()`
/// dereferences to [`KeybindingsManager::clone`] and produces an owned `KeybindingsManager`.
/// Use [`get_keybindings_rc`] or [`GlobalKeybindings::into_rc`] to clone the shared handle.
pub struct GlobalKeybindings(Rc<KeybindingsManager>);

impl GlobalKeybindings {
    /// Borrow the underlying shared [`Rc<KeybindingsManager>`].
    pub fn as_rc(&self) -> &Rc<KeybindingsManager> {
        &self.0
    }

    /// Consume this handle and return the underlying [`Rc<KeybindingsManager>`].
    pub fn into_rc(self) -> Rc<KeybindingsManager> {
        self.0
    }
}

impl Deref for GlobalKeybindings {
    type Target = KeybindingsManager;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<KeybindingsManager> for GlobalKeybindings {
    fn as_ref(&self) -> &KeybindingsManager {
        &self.0
    }
}

impl Borrow<KeybindingsManager> for GlobalKeybindings {
    fn borrow(&self) -> &KeybindingsManager {
        &self.0
    }
}

impl fmt::Debug for GlobalKeybindings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}

/// 安装或重载当前线程的全局键位管理器（`setKeybindings`）。
///
/// 替换槽位中的 [`Rc`]，旧管理器在没有剩余引用时立即回收，重复重载不会产生内存泄漏。
pub fn set_keybindings(keybindings: KeybindingsManager) {
    let next = Rc::new(keybindings);
    GLOBAL_KEYBINDINGS.with(|slot| *slot.borrow_mut() = Some(next));
}

/// 取当前线程的全局键位管理器 [`Rc`] 句柄；未设置时懒初始化为默认表。
pub fn get_keybindings_rc() -> Rc<KeybindingsManager> {
    GLOBAL_KEYBINDINGS.with(|slot| {
        let mut slot = slot.borrow_mut();
        let manager = slot.get_or_insert_with(|| Rc::new(KeybindingsManager::with_defaults()));
        Rc::clone(manager)
    })
}

/// 取当前线程的全局键位管理器（`getKeybindings`）；未设置时懒初始化为默认表。
///
/// 返回的 [`GlobalKeybindings`] 通过 [`Deref`] 暴露 [`KeybindingsManager`]，并在离开作用域后
/// 释放引用计数。
pub fn get_keybindings() -> GlobalKeybindings {
    GlobalKeybindings(get_keybindings_rc())
}

/// 以借用方式访问当前线程的全局键位管理器。
///
/// 在调用闭包前先克隆 [`Rc`] 并结束 `RefCell` 借用，因此闭包内调用 [`set_keybindings`]
/// 也不会发生重入冲突。
pub fn with_keybindings<R>(f: impl FnOnce(&KeybindingsManager) -> R) -> R {
    let manager = get_keybindings_rc();
    f(&manager)
}

/// 清除当前线程的全局键位管理器并释放旧实例（测试用）。
///
/// 下一次 [`get_keybindings`] 会在当前线程重新懒初始化默认表。
pub fn reset_global_keybindings() {
    GLOBAL_KEYBINDINGS.with(|slot| *slot.borrow_mut() = None);
}

#[cfg(test)]
#[path = "keybindings/tests.rs"]
mod tests;
