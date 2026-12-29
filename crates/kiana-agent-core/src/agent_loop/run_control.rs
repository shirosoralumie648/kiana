//! 把本次运行的墙钟预算转换成单调时钟截止点。
//! 有期限时使用子令牌，使本次超时只向下传播。等待模型与等待工具收尾采用不同的中断策略。

use std::future::{Future, pending};
use std::time::Duration;

use kiana_ai::types::StopReason;
#[cfg(not(target_arch = "wasm32"))]
use tokio::time::{Instant, sleep_until};
#[cfg(target_arch = "wasm32")]
use web_time::Instant;
#[cfg(target_arch = "wasm32")]
async fn sleep_until(deadline: Instant) {
    kiana_ai::web::sleep(deadline.saturating_duration_since(Instant::now())).await;
}
use tokio_util::sync::CancellationToken;

use super::is_aborted;

pub(super) struct RunControl {
    pub(super) signal: Option<CancellationToken>,
    pub(super) deadline: Option<Instant>,
}

impl RunControl {
    pub(super) fn new(
        remaining: Option<Duration>,
        parent_signal: Option<CancellationToken>,
    ) -> Self {
        let deadline = remaining.and_then(|duration| Instant::now().checked_add(duration));
        let signal = if deadline.is_some() {
            Some(
                parent_signal
                    .as_ref()
                    .map(CancellationToken::child_token)
                    .unwrap_or_default(),
            )
        } else {
            parent_signal.clone()
        };
        Self { signal, deadline }
    }

    pub(super) fn deadline_elapsed(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
    }

    async fn wait_for_deadline(&self) {
        match self.deadline {
            Some(deadline) => sleep_until(deadline).await,
            None => pending().await,
        }
    }

    pub(super) async fn interruption(&self) -> StopReason {
        tokio::select! {
            biased;
            _ = async {
                match &self.signal {
                    Some(token) => token.cancelled().await,
                    None => pending().await,
                }
            } => StopReason::Aborted,
            _ = self.wait_for_deadline() => {
                self.cancel_deadline();
                StopReason::TimeCapped
            }
        }
    }

    /// 中断和结果同时就绪时优先返回停止原因，未完成的工作会被丢弃。
    pub(super) async fn interruptible<T>(
        &self,
        work: impl Future<Output = T>,
    ) -> Result<T, StopReason> {
        tokio::select! {
            biased;
            reason = self.interruption() => Err(reason),
            output = work => Ok(output),
        }
    }

    fn cancel_deadline(&self) {
        if let Some(signal) = &self.signal {
            signal.cancel();
        }
    }

    /// 工具可能已产生外部效果。到期只发取消信号，仍要等批次返回并结算。
    /// 布尔值只在本次到期触发了尚未取消的运行时为真。
    pub(super) async fn drain_at_deadline<T>(&self, work: impl Future<Output = T>) -> (T, bool) {
        tokio::pin!(work);
        tokio::select! {
            biased;
            _ = self.wait_for_deadline() => {
                let time_capped = !is_aborted(&self.signal);
                self.cancel_deadline();
                (work.await, time_capped)
            }
            output = &mut work => (output, false),
        }
    }
}
