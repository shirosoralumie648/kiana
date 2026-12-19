//! 交互 UI 使用的本地任务定时器。

use std::cell::Cell;
use std::rc::Rc;

use kiana_tui::tui::Timer;

/// 用 tokio 本地任务复刻 `setInterval`（交互模式跑在单线程 `LocalSet` 上）。
///
/// 没有 tokio 运行时（或不在 `LocalSet` 里）时不排程，并把共享的 running 标志置回 false，
/// 让调用方按需接管渲染和收尾。[`Timer`] 的回调是 `Box<dyn FnOnce()>`
/// （非 `Send`），无法跨线程投递。
pub struct LocalTimer {
    running: Rc<Cell<bool>>,
}

impl LocalTimer {
    /// 用调用方共享的「定时器在跑」标志构造。
    pub fn new(running: Rc<Cell<bool>>) -> Self {
        LocalTimer { running }
    }
}

impl Timer for LocalTimer {
    fn set(&mut self, delay_ms: u64, callback: Box<dyn FnOnce()>) {
        if tokio::runtime::Handle::try_current().is_err() {
            self.running.set(false);
            return;
        }
        // `spawn_local` 在非 `LocalSet` 上下文会 panic；这里吞掉该 panic，让动画退化为
        // 「由宿主渲染轮询驱动 + render 自行收尾」，而不是让应用崩溃。
        let spawned = crate::sdk_widgets::components::markdown_transform::catch_unwind_guarded(
            std::panic::AssertUnwindSafe(|| {
                tokio::task::spawn_local(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(delay_ms.max(1))).await;
                    callback();
                });
            }),
        )
        .is_ok();
        if !spawned {
            self.running.set(false);
        }
    }

    fn cancel(&mut self) {
        // 已排程的任务由 Driver 的 generation 检查丢弃。
    }
}
