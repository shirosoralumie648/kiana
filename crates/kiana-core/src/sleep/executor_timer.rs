//! Timer future for callers with or without a runtime.

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// executor 无关的定时器
// ---------------------------------------------------------------------------

/// `await new Promise(r => setTimeout(r, ms))` 的等价物，**不要求任何特定 executor**。
///
/// `tokio::time::sleep` 需要 Tokio 的 time driver（没有 runtime 时 poll 会 panic）；TS 的
/// `setTimeout` 计时器与 executor 无关，而 `Terminal::drain_input` / `NativeClipboard::get_text`
/// 都是公开的 `Future`，因此这里用后台线程 + waker 实现：到期时线程唤醒当前任务。
pub struct TimerSleep {
    deadline: Instant,
    receiver: Option<std::sync::mpsc::Receiver<()>>,
    state: Option<Arc<TimerWakeState>>,
    /// 线程创建失败时的最后手段：直接阻塞当前线程。
    blocked: bool,
}

#[derive(Default)]
struct TimerWakeState {
    waker: Mutex<Option<std::task::Waker>>,
}

impl TimerSleep {
    fn new(duration: Duration) -> Self {
        TimerSleep {
            // `Instant + Duration` 溢出只可能来自 `u64::MAX` 毫秒级的输入；饱和到一个
            // 实际不可达的远期时刻即可（TS 的 `Date.now() + maxMs` 同样不会溢出）。
            deadline: Instant::now()
                .checked_add(duration)
                .unwrap_or_else(|| Instant::now() + Duration::from_secs(86_400 * 365 * 100)),
            receiver: None,
            state: None,
            blocked: false,
        }
    }
}

impl std::future::Future for TimerSleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, context: &mut std::task::Context<'_>) -> std::task::Poll<()> {
        let this = self.get_mut();
        if this.blocked || Instant::now() >= this.deadline {
            return std::task::Poll::Ready(());
        }
        if let Some(receiver) = this.receiver.as_ref()
            && receiver.try_recv().is_ok()
        {
            return std::task::Poll::Ready(());
        }
        if this.receiver.is_none() {
            // 首次 poll 才创建线程与通道（构造只记录 deadline）；线程睡到 deadline 后
            // 唤醒当前 waker 并自行结束（future 提前丢弃时 send 失败被忽略）。
            let (sender, receiver) = std::sync::mpsc::channel();
            let state = Arc::new(TimerWakeState::default());
            let thread_state = Arc::clone(&state);
            let deadline = this.deadline;
            let spawned = std::thread::Builder::new()
                .name("kiana-tui-timer".to_string())
                .spawn(move || {
                    std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                    let waker = thread_state
                        .waker
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner())
                        .take();
                    if let Some(waker) = waker {
                        waker.wake();
                    }
                    // 接收端可能已随 future 一起丢弃；发送失败无所谓。
                    let _ = sender.send(());
                });
            if spawned.is_err() {
                // 极端资源耗尽：退化为阻塞等待，语义（到期后继续）不变。
                this.blocked = true;
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                return std::task::Poll::Ready(());
            }
            this.receiver = Some(receiver);
            this.state = Some(state);
        }
        if let Some(state) = this.state.as_ref() {
            *state
                .waker
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = Some(context.waker().clone());
        }
        // 线程可能在存 waker 之前就已到期并发送：再检查一次避免丢唤醒。
        if this
            .receiver
            .as_ref()
            .is_some_and(|receiver| receiver.try_recv().is_ok())
        {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    }
}

/// 创建一个 [`TimerSleep`]（`setTimeout(ms)` 之后等待）。
pub fn sleep_for(duration: Duration) -> TimerSleep {
    TimerSleep::new(duration)
}
