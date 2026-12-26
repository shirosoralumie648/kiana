//! bash 工具的超时解析：显式超时超过策略上限时按上限执行，并返回给用户看的说明。
//!
//! 工具层实际使用 [`resolve_timeout_ms_clamped`]；需要严格拒绝超限值的调用方仍可用
//! [`crate::bash::resolve_timeout_ms_with_policy`]。

use crate::bash::{BashOperationError, TimeoutPolicy, js_number_text};

/// 工具层实际使用的超时解析：超过策略上限时按上限执行，并返回给用户看的说明。
///
/// 非有限值、非正数仍然报错；显式超限不再直接失败。
pub(crate) fn resolve_timeout_ms_clamped(
    timeout: Option<f64>,
    policy: &TimeoutPolicy,
) -> Result<(f64, Option<String>), BashOperationError> {
    match timeout {
        None => Ok((policy.default_ms as f64, None)),
        Some(seconds) => {
            if !seconds.is_finite() || seconds <= 0.0 {
                return Err(BashOperationError::new(
                    "Invalid timeout: must be a finite number of seconds",
                ));
            }
            let max_seconds = policy.max_ms as f64 / 1000.0;
            if seconds > max_seconds {
                let notice = format!(
                    "Requested timeout {} seconds exceeds maximum {} seconds; using {} seconds instead.",
                    js_number_text(seconds),
                    js_number_text(max_seconds),
                    js_number_text(max_seconds),
                );
                return Ok((max_seconds * 1000.0, Some(notice)));
            }
            Ok((seconds * 1000.0, None))
        }
    }
}
