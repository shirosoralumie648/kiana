use std::sync::{Mutex, MutexGuard};

use kiana_core::paths::{PathInputOptions, resolve_path};

// ===========================================================================
// 逐字文案（`docs/wiki/reference/spec/ca-extensions.md` §3.5、§2.2.3）
// ===========================================================================

/// `NotInitialized` 动作桩的【逐字】文案（`loader.ts:162`）。
pub const NOT_INITIALIZED_MESSAGE: &str =
    "Extension runtime not initialized. Action methods cannot be called during extension loading.";

/// `setModel` 桩的 rejected promise 文案（`loader.ts:186`）。
pub const SET_MODEL_NOT_INITIALIZED_MESSAGE: &str = "Extension runtime not initialized";

/// runtime 失效后的默认 stale 文案（`loader.ts:195`，逐字）。
pub const DEFAULT_STALE_MESSAGE: &str = "This extension ctx is stale after session replacement or reload. Do not use a captured kiana or command ctx after ctx.newSession(), ctx.fork(), ctx.switchSession(), or ctx.reload(). For newSession, fork, and switchSession, move post-replacement work into withSession and use the ctx passed to withSession. For reload, do not use the old ctx after await ctx.reload().";

/// 加载失败后任何 API 调用的【逐字】文案（`loader.ts:259`）。
pub(super) fn failed_api_message(extension_path: &str) -> String {
    format!("Extension \"{extension_path}\" failed to load and its API is no longer active.")
}

/// 无效默认导出（`loader.ts:650`）。
pub(super) fn invalid_factory_message(extension_path: &str) -> String {
    format!("Extension does not export a valid factory function: {extension_path}")
}

/// 任意加载错误的前缀（`loader.ts:658`）。
pub(super) fn failed_load_message(message: &str) -> String {
    format!("Failed to load extension: {message}")
}

pub(super) const LOADING_DEFAULT_CWD: &str = "<unknown>";

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // 锁内没有用户代码（只有内存操作与已捕获的闭包）；毒化只可能来自 OOM 级别的 panic。
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `path.resolve(p)`（不展开 `~`，不做其它规范化）。
pub(super) fn resolve_path_resolved(input: &str) -> String {
    let process_cwd = std::env::current_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    resolve_path(input, &process_cwd, &PathInputOptions::default())
}
