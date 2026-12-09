//! Separate sandbox preparation and script execution deadlines.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::types::{CodemodeError, CodemodeErrorKind};

use super::{CodemodeEvent, Execution, progress};

impl Execution {
    pub(super) async fn watch_deadlines(
        self: Arc<Self>,
        mut script_start: watch::Receiver<Option<tokio::time::Instant>>,
    ) {
        const SANDBOX_PREPARATION_LIMIT: Duration = Duration::from_secs(120);
        let started = match tokio::time::timeout(
            SANDBOX_PREPARATION_LIMIT,
            script_start.wait_for(Option::is_some),
        )
        .await
        {
            Ok(Ok(started)) => *started,
            Ok(Err(_)) => return,
            Err(_) => {
                self.finish(
                    Some(CodemodeError::new(
                        CodemodeErrorKind::Sandbox,
                        "Sandbox preparation exceeded 120 seconds",
                    )),
                    None,
                    None,
                    None,
                );
                return;
            }
        };
        if let Some(started) = started
            && self.timeout_ms.is_finite()
        {
            tokio::time::sleep_until(started + node_timeout_delay(self.timeout_ms)).await;
            self.finish(
                Some(CodemodeError::new(
                    CodemodeErrorKind::Timeout,
                    progress::timeout_message(self.timeout_ms),
                )),
                None,
                None,
                None,
            );
        }
    }

    pub(super) fn script_ready(&self) {
        if !self.is_finished()
            && self.script_started.send_if_modified(|started| {
                if started.is_some() {
                    return false;
                }
                *started = Some(tokio::time::Instant::now());
                true
            })
        {
            self.emit(|| CodemodeEvent::Running);
        }
    }

    pub(super) fn remaining_script_time(&self) -> Option<Duration> {
        self.script_started
            .borrow()
            .filter(|_| self.timeout_ms.is_finite())
            .map(|started| node_timeout_delay(self.timeout_ms).saturating_sub(started.elapsed()))
    }
}

/// Node 的 `setTimeout` 延迟：`Timeout` 构造器只判断 `!(after >= 1 && after <= 2^31-1)`
/// （判的是**未截断**的值：NaN、< 1、> `TIMEOUT_MAX` 一律 1 ms），通过后原样保留，
/// 由 libuv 的 `uv_timer_start(uint64_t)` 截断成整数毫秒。
pub(super) fn node_timeout_delay(ms: f64) -> Duration {
    const TIMEOUT_MAX: f64 = 2_147_483_647.0;
    if !(1.0..=TIMEOUT_MAX).contains(&ms) {
        Duration::from_millis(1)
    } else {
        Duration::from_millis(ms as u64)
    }
}
