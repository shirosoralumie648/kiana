//! 可拨快的时钟：薄封装 tokio 的时间控制。
//!
//! 配合 `#[tokio::test(start_paused = true)]` 使用：测试里的 `sleep`/`timeout` 不会真的
//! 等待，[`advance`] 把时间拨过去即可。也可以在测试体里显式调用 [`pause`]。
//!
//! ```ignore
//! #[tokio::test(start_paused = true)]
//! async fn 超时() {
//!     let task = tokio::spawn(async { tokio::time::sleep(Duration::from_secs(30)).await });
//!     kiana_test_support::clock::advance(Duration::from_secs(30)).await;
//!     assert!(task.await.is_ok());
//! }
//! ```

use std::time::Duration;

/// 暂停 tokio 的时钟：之后时间只在 [`advance`] 时前进。
pub fn pause() {
    tokio::time::pause();
}

/// 把时钟拨快 `duration`。当前任务会先被 yield，让到点的定时器跑起来。
pub async fn advance(duration: Duration) {
    tokio::time::advance(duration).await;
    tokio::task::yield_now().await;
}

/// 把时钟拨快 `ms` 毫秒。
pub async fn advance_ms(ms: u64) {
    advance(Duration::from_millis(ms)).await;
}

/// 当前 tokio 时间。
pub fn now() -> tokio::time::Instant {
    tokio::time::Instant::now()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn advance_moves_time_forward() {
        let start = now();
        advance_ms(500).await;
        assert!(now() >= start + Duration::from_millis(500));
    }

    #[tokio::test(start_paused = true)]
    async fn sleep_wakes_when_time_is_advanced() {
        let handle = tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        advance(Duration::from_secs(30)).await;
        handle
            .await
            .expect("虚拟时间推进 30 秒后，休眠任务应正常结束");
    }

    #[tokio::test(start_paused = true)]
    async fn pause_keeps_time_still_without_advance() {
        let start = now();
        tokio::task::yield_now().await;
        assert_eq!(now(), start);
    }
}
