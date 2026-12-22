use tokio::sync::watch;

use super::{
    EngineShared, JsEngine,
    promise::{self, PendingJsError},
};

pub(super) fn signal_activity(activity: &watch::Sender<u64>) {
    activity.send_modify(|epoch| *epoch = epoch.wrapping_add(1));
}

impl EngineShared {
    pub(super) fn signal_activity(&self) {
        signal_activity(&self.activity);
    }

    pub(super) fn record_error(&self, error: PendingJsError) {
        if !self.shutting_down.get() {
            self.errors.borrow_mut().push(error);
            self.signal_activity();
        }
    }
}

impl JsEngine {
    /// 等待至少一个完成事件，应用**所有**已排队的事件（settle/invoke），然后泵 job。
    ///
    /// 主循环的 `select!` 分支：`n = engine.pump_completions() => {}`。
    /// 返回应用的事件数；通道关闭（引擎销毁）时返回 0。
    ///
    /// 等待期间仅订阅活动通知。其它本地任务可以同时泵队列，接收端的借用只持续到取完事件。
    pub async fn pump_completions(&self) -> usize {
        let mut activity = self.subscribe_activity();
        loop {
            let count = self.try_drain_completions();
            if count > 0 || self.shared.shutdown_token.is_cancelled() {
                return count;
            }
            if activity.changed().await.is_err() {
                return 0;
            }
        }
    }

    /// 订阅宿主完成、定时器和错误的活动；消费方在检查队列前订阅以免丢失唤醒。
    pub(crate) fn subscribe_activity(&self) -> watch::Receiver<u64> {
        self.shared.activity.subscribe()
    }

    /// 不等待地应用当前已排队的完成事件（测试与 `select!` 前的快速路径）。
    ///
    /// 必须在 `with_js` 之外调用。
    pub fn try_drain_completions(&self) -> usize {
        let mut batch = Vec::new();
        {
            let mut guard = self.completions.borrow_mut();
            let Some(receiver) = guard.as_mut() else {
                return 0;
            };
            while let Ok(more) = receiver.try_recv() {
                batch.push(more);
            }
        }
        promise::apply_completions(self, batch)
    }

    /// 返回本次处理的非空批次数（0 或 1）。调用方用它判断是否需要再次检查
    /// Promise，空队列必须让出执行权给 I/O 和定时器。
    pub fn pump_jobs(&self) -> usize {
        // Query before entering with_js, which holds the runtime lock.
        if !self.rt.is_job_pending() {
            return 0;
        }
        self.with_js(|ctx| self.shared.drain_jobs(&ctx));
        self.shared.signal_activity();
        1
    }
}
