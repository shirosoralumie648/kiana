//! bash 工具的超时解析：显式超时超过策略上限时按上限执行，并返回给用户看的说明。
//!
//! 工具层实际使用 [`resolve_timeout_ms_clamped`]；需要严格拒绝超限值的调用方仍可用
//! [`crate::bash::resolve_timeout_ms_with_policy`]。

use crate::bash::{BashOperationError, TimeoutPolicy, js_number_text};

tokio::task_local! {
    static MANAGED_TIMEOUT: ();
    static RAW_OUTPUT: std::sync::Arc<dyn Fn(&[u8]) + Send + Sync>;
}

/// Run a shell tool call whose execution lifetime is managed by the host.
///
/// Timeout arguments are still validated. Keep this scope out of tool arguments
/// so approval checks can compare the exact arguments sent by the model.
pub async fn with_managed_timeout<F: std::future::Future>(execution: F) -> F::Output {
    MANAGED_TIMEOUT.scope((), execution).await
}

pub(crate) fn timeout_is_managed() -> bool {
    MANAGED_TIMEOUT.try_with(|_| ()).is_ok()
}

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

thread_local! {
    static PREVIEW_NOTICE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Mark a synchronous UI-only callback, restoring the previous flag even on panic.
pub(crate) fn with_preview_notice<T>(f: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            PREVIEW_NOTICE.set(self.0);
        }
    }
    let reset = Reset(PREVIEW_NOTICE.replace(true));
    let result = f();
    drop(reset);
    result
}

/// Capture the raw shell byte stream for a host-managed task.
pub async fn with_raw_output<F: std::future::Future>(
    callback: std::sync::Arc<dyn Fn(&[u8]) + Send + Sync>,
    execution: F,
) -> F::Output {
    RAW_OUTPUT.scope(callback, execution).await
}

pub(crate) fn raw_output_callback() -> Option<std::sync::Arc<dyn Fn(&[u8]) + Send + Sync>> {
    let callback = RAW_OUTPUT.try_with(Clone::clone).ok();
    if let Some(callback) = &callback {
        callback(&[]);
    }
    callback
}

/// Capture even after the preview accumulator has failed, until the stream closes.
pub(crate) fn capture_if_accepting(
    callback: &Option<std::sync::Arc<dyn Fn(&[u8]) + Send + Sync>>,
    data: &[u8],
    accepting: bool,
) -> bool {
    if accepting
        && !PREVIEW_NOTICE.get()
        && let Some(callback) = callback
    {
        callback(data);
    }
    accepting
}

#[cfg(test)]
mod raw_capture_tests {
    use super::*;
    use crate::output_accumulator::{OutputAccumulator, OutputAccumulatorOptions};
    use std::sync::{Arc, Mutex};

    #[test]
    fn raw_capture_continues_after_accumulator_failure() {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let sink = captured.clone();
        let callback: Option<Arc<dyn Fn(&[u8]) + Send + Sync>> = Some(Arc::new(move |data| {
            sink.lock().unwrap().extend_from_slice(data);
        }));
        let mut accumulator = OutputAccumulator::new(OutputAccumulatorOptions::default());
        accumulator.finish().unwrap();
        let mut failed = false;
        for data in [b"first".as_slice(), b"second", b"third"] {
            if capture_if_accepting(&callback, data, true) && !failed {
                failed = accumulator.append(data).is_err();
            }
        }
        assert!(failed);
        assert_eq!(*captured.lock().unwrap(), b"firstsecondthird");
        assert!(!capture_if_accepting(&callback, b"late", false));
    }
}
