use super::Shared;
use super::bridge::{BridgeError, HostFailure};

/// 单次执行中工具与全局函数共享的调用上限。任一上限为零时，执行不得发起调用。
/// `execute` queues calls when all execution slots are occupied. Exhausting the
/// queue or the total budget ends the script with `ToolCallLimitExceeded`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodemodeToolCallLimits {
    /// Maximum number of running calls in `execute`. The default is 32.
    /// Deterministic `start` reports requests to its caller, which schedules them.
    pub max_concurrent_calls: usize,
    /// 单次执行允许发起的最大调用数。默认 1024。
    pub max_total_calls: usize,
}

impl Default for CodemodeToolCallLimits {
    fn default() -> Self {
        Self {
            max_concurrent_calls: 32,
            max_total_calls: 1024,
        }
    }
}

impl Shared {
    pub(super) fn admit_call(&mut self, id: u64) -> Result<(), HostFailure> {
        if self.pending.contains_key(&id) {
            return Err(BridgeError::new(format!("duplicate call id {id}")).into());
        }
        let limits = self.tool_call_limits;
        if limits.max_concurrent_calls == 0 {
            return Err(HostFailure::ToolCallLimitExceeded {
                scope: "concurrent",
                limit: limits.max_concurrent_calls,
            });
        }
        if self.admitted_calls >= limits.max_total_calls {
            return Err(HostFailure::ToolCallLimitExceeded {
                scope: "total",
                limit: limits.max_total_calls,
            });
        }
        self.admitted_calls += 1;
        Ok(())
    }
}
