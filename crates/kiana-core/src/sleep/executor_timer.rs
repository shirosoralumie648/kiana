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
    state: Option<Arc<Mutex<TimerState>>>,
}

#[derive(Default)]
struct TimerState {
    done: bool,
    waker: Option<std::task::Waker>,
}

impl TimerSleep {
    fn new(duration: Duration) -> Self {
        TimerSleep {
            // `Instant + Duration` 溢出只可能来自 `u64::MAX` 毫秒级的输入；饱和到一个
            // 实际不可达的远期时刻即可（TS 的 `Date.now() + maxMs` 同样不会溢出）。
            deadline: Instant::now()
                .checked_add(duration)
                .unwrap_or_else(|| Instant::now() + Duration::from_secs(86_400 * 365 * 100)),
            state: None,
        }
    }
}

impl std::future::Future for TimerSleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, context: &mut std::task::Context<'_>) -> std::task::Poll<()> {
        let this = self.get_mut();
        if Instant::now() >= this.deadline {
            return std::task::Poll::Ready(());
        }
        if this.state.is_none() {
            let state = Arc::new(Mutex::new(TimerState::default()));
            let thread_state = Arc::clone(&state);
            let deadline = this.deadline;
            let spawned = std::thread::Builder::new()
                .name("kiana-tui-timer".to_string())
                .spawn(move || {
                    std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                    let waker = {
                        let mut state = thread_state
                            .lock()
                            .unwrap_or_else(|poison| poison.into_inner());
                        state.done = true;
                        state.waker.take()
                    };
                    if let Some(waker) = waker {
                        waker.wake();
                    }
                });
            if spawned.is_err() {
                // 极端资源耗尽：退化为阻塞等待，语义（到期后继续）不变。
                std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                return std::task::Poll::Ready(());
            }
            this.state = Some(state);
        }
        let state = this.state.as_ref().expect("timer started");
        let mut state = state.lock().unwrap_or_else(|poison| poison.into_inner());
        if state.done {
            std::task::Poll::Ready(())
        } else {
            state.waker = Some(context.waker().clone());
            std::task::Poll::Pending
        }
    }
}

/// 创建一个 [`TimerSleep`]（`setTimeout(ms)` 之后等待）。
pub fn sleep_for(duration: Duration) -> TimerSleep {
    TimerSleep::new(duration)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::task::{Context, Wake, Waker};

    struct Notify(std::sync::mpsc::Sender<()>);

    impl Wake for Notify {
        fn wake(self: Arc<Self>) {
            let _ = self.0.send(());
        }
    }

    #[test]
    fn pending_near_deadline_always_wakes() {
        for micros in (1..=64).cycle().take(512) {
            let (sender, receiver) = std::sync::mpsc::channel();
            let waker = Waker::from(Arc::new(Notify(sender)));
            let mut timer = sleep_for(Duration::from_micros(micros));
            let mut context = Context::from_waker(&waker);
            if Pin::new(&mut timer).poll(&mut context).is_pending() {
                receiver.recv_timeout(Duration::from_secs(2)).unwrap();
                assert!(Pin::new(&mut timer).poll(&mut context).is_ready());
            }
        }
    }
}
