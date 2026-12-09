//! Process-wide fallback for provider streaming.
//!
//! `Agent::new` resolves the fallback during construction. The low-level loop
//! resolves it when it starts issuing requests. Both hold their own copy of
//! the stream function handle once resolved.

use std::sync::{OnceLock, RwLock};

use crate::types::StreamFn;

/// Error text for an unconfigured fallback.
pub const NO_DEFAULT_STREAM_FN_MESSAGE: &str = "No default stream function configured. Set AgentOptions::stream_fn or call set_default_stream_fn().";

// 进程级单元：首次调用时初始化，此后 set/get/clear 都经过同一把读写锁。
// 中毒时取回内部值（`into_inner`）：这里保存的是可替换的全局配置，而不是需要保持
// 一致性的复合状态，继续使用不会产生半个写入的中间值。
fn cell() -> &'static RwLock<Option<StreamFn>> {
    static CELL: OnceLock<RwLock<Option<StreamFn>>> = OnceLock::new();
    CELL.get_or_init(|| RwLock::new(None))
}

/// Sets or replaces the fallback for new callers. Active runs keep their copy.
pub fn set_default_stream_fn(f: StreamFn) {
    let mut guard = cell().write().unwrap_or_else(|p| p.into_inner());
    *guard = Some(f);
}

/// Returns a shared handle to the current fallback, if configured.
pub fn get_default_stream_fn() -> Option<StreamFn> {
    cell().read().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Reads the fallback or returns a configuration error.
pub fn require_default_stream_fn() -> Result<StreamFn, DefaultStreamFnError> {
    get_default_stream_fn().ok_or(DefaultStreamFnError)
}

/// Clears the fallback for future callers. Active runs keep their copy.
pub fn clear_default_stream_fn() {
    let mut guard = cell().write().unwrap_or_else(|p| p.into_inner());
    *guard = None;
}

/// No process-wide fallback stream function has been configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultStreamFnError;

impl std::fmt::Display for DefaultStreamFnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(NO_DEFAULT_STREAM_FN_MESSAGE)
    }
}

impl std::error::Error for DefaultStreamFnError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn sentinel() -> StreamFn {
        std::sync::Arc::new(|_model, _context, _options| {
            Box::pin(async { panic!("sentinel stream fn must not be invoked") })
        })
    }

    #[test]
    fn default_stream_fn_set_get_clear() {
        // 单一测试串行覆盖全局单例，避免并行测试互相干扰。
        clear_default_stream_fn();
        assert!(get_default_stream_fn().is_none());
        assert_eq!(
            require_default_stream_fn()
                .map(|_| ())
                .unwrap_err()
                .to_string(),
            "No default stream function configured. Set AgentOptions::stream_fn or call set_default_stream_fn()."
        );

        set_default_stream_fn(sentinel());
        assert!(get_default_stream_fn().is_some());
        assert!(require_default_stream_fn().is_ok());

        clear_default_stream_fn();
        assert!(get_default_stream_fn().is_none());
        assert!(require_default_stream_fn().is_err());
    }
}
