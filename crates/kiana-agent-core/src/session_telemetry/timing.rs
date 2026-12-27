//! 指定时间窗口回填：让已发生的压缩、hook、启动阶段或兜底记录落回真实起止时刻。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use kiana_telemetry::{Clock, SystemClock};

tokio::task_local! {
    static SPAN_TIME_SHIFT: Arc<TimeShiftState>;
}

/// 一次窗口回填的状态；`settled` 置位后单调时钟冻结在窗口终点。
pub(crate) struct TimeShiftState {
    start_ms: f64,
    end_ms: f64,
    create_mono: OnceLock<f64>,
    settled: AtomicBool,
}

/// 配合 [`SPAN_TIME_SHIFT`] 使用的时钟；窗口外与未结算前读取真实系统时间。
pub(crate) struct BackfillClock;

impl Clock for BackfillClock {
    fn now_ms(&self) -> f64 {
        match SPAN_TIME_SHIFT.try_with(Arc::clone) {
            Ok(state) if !state.settled.load(Ordering::SeqCst) => state.start_ms,
            _ => SystemClock.now_ms(),
        }
    }

    fn now_monotonic_ms(&self) -> f64 {
        match SPAN_TIME_SHIFT.try_with(Arc::clone) {
            Ok(state) if state.settled.load(Ordering::SeqCst) => {
                let base = state
                    .create_mono
                    .get()
                    .copied()
                    .unwrap_or_else(|| SystemClock.now_monotonic_ms());
                base + (state.end_ms - state.start_ms)
            }
            _ => {
                let now = SystemClock.now_monotonic_ms();
                if let Ok(state) = SPAN_TIME_SHIFT.try_with(Arc::clone) {
                    let _ = state.create_mono.set(now);
                }
                now
            }
        }
    }
}

impl TimeShiftState {
    pub(crate) fn mark_settled(&self) {
        self.settled.store(true, Ordering::SeqCst);
    }
}

pub(crate) fn time_window(start_ms: f64, end_ms: f64) -> Arc<TimeShiftState> {
    Arc::new(TimeShiftState {
        start_ms,
        end_ms: end_ms.max(start_ms),
        create_mono: OnceLock::new(),
        settled: AtomicBool::new(false),
    })
}

/// 在指定窗口内运行 span 的创建与结算。
pub(crate) async fn in_time_window<F: std::future::Future>(
    window: Option<Arc<TimeShiftState>>,
    future: F,
) -> F::Output {
    match window {
        Some(state) => SPAN_TIME_SHIFT.scope(state, future).await,
        None => future.await,
    }
}

/// 当前调用点若处于时间窗口内，返回该窗口状态。
pub(crate) fn current_time_window() -> Option<Arc<TimeShiftState>> {
    SPAN_TIME_SHIFT.try_with(Arc::clone).ok()
}
