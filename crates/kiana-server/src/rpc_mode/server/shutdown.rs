//! Maps process signals and session shutdown requests to RPC exit behavior.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{NO_FORCE_EXIT, RpcServer, lock};

/// `shutdown` 收到的进程信号。
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunSignal {
    /// `SIGTERM`。
    Term,
    /// `SIGHUP`（非 win32）。
    Hup,
}

impl RunSignal {
    /// 退出码：`SIGTERM` -> 143，`SIGHUP` -> 129。
    pub fn exit_code(self) -> i32 {
        match self {
            RunSignal::Term => 143,
            RunSignal::Hup => 129,
        }
    }

    /// TS 只在 `SIGTERM` 上跳过 `flushRawStdout()`。
    pub fn skips_flush(self) -> bool {
        matches!(self, RunSignal::Term)
    }
}

impl RpcServer {
    /// 注册 SIGTERM / SIGHUP 处理器（只注册一次）。
    ///
    /// 用 `sigaction` + self-pipe 而不是 `tokio::signal::unix`：tokio 的处理器永不注销，
    /// 无法复刻 TS `process.off` 的两个语义（见 [`crate::signal`]）。注册顺序固定
    /// SIGTERM 先、SIGHUP 后（与 TS 的 signals 数组一致）。
    pub(super) fn register_signal_handlers(self: &Arc<Self>) {
        if self.signals_registered.swap(true, Ordering::SeqCst) {
            return;
        }
        #[cfg(unix)]
        {
            use crate::signal::{self, SignalKind};

            for (kind, run_signal) in [
                (SignalKind::Term, RunSignal::Term),
                (SignalKind::Hup, RunSignal::Hup),
            ] {
                let Some(registration) = signal::register(kind) else {
                    continue;
                };
                let signal::Registration {
                    signal_number,
                    previous,
                    read_end,
                    write_end,
                } = registration;
                // SAFETY: `read_end` 是打开的管道读端，所有权交给 `AsyncFd`；写端由任务
                // 持有，不会提前关闭（否则 EOF 会被误判为一次信号）。
                let reader = match unsafe {
                    tokio::io::unix::AsyncFd::register_with_interest(
                        read_end,
                        tokio::io::Interest::READABLE,
                    )
                } {
                    Ok(reader) => reader,
                    Err(_) => {
                        signal::restore(signal_number, previous);
                        continue;
                    }
                };
                let server = Arc::clone(self);
                let stop = self.signals_stop.clone();
                let stop_for_task = stop.clone();
                let handle = tokio::task::spawn_local(async move {
                    let _write_keepalive = write_end;
                    loop {
                        tokio::select! {
                            biased;
                            // `process.off` 已还原默认处置；任务只需退出。
                            () = stop_for_task.cancelled() => return,
                            () = signal::read_wake_byte(&reader) => {}
                        }
                        // TS 的 handler：`killTrackedDetachedChildren()` 后
                        // `void shutdown(...)`（处理器本身不等待关停）。关停放独立任务，
                        // 监听循环才能继续接收信号；但 shutdown 一开始就会执行
                        // `process.off`（还原处置），之后的信号由内核按默认动作终止进程。
                        if !server.shutting_down.load(Ordering::SeqCst) {
                            kiana_core::shell::kill_tracked_detached_children();
                        }
                        let server = Arc::clone(&server);
                        tokio::task::spawn_local(async move {
                            let _ = server.shutdown_for_signal(Some(run_signal)).await;
                        });
                    }
                });
                lock(&self.signal_tasks).push(handle);
                lock(&self.signal_cleanups).push(Box::new(move || {
                    // `process.off(signal, handler)`：恢复注册前的处置（通常是 SIG_DFL），
                    // 并让监听任务离开 select。
                    signal::restore(signal_number, previous);
                    stop.cancel();
                }));
            }
        }
        // Windows：没有 `sigaction`/tokio SIGTERM 源，因此信号表为空——这是记录在案的
        // 平台限制（spec §2.6.8 的实现说明）。
        #[cfg(not(unix))]
        {
            // 无信号处理器：EOF 与扩展 shutdownHandler 仍然工作。
        }
    }

    /// EOF 后的收尾（TS 的 `onInputEnd`：`void shutdown()`）。
    ///
    /// TS 的 `shutdown` 是无条件调用：若已有 shutdown（信号 / 扩展请求）在进行，
    /// `shuttingDown` 已为 true，重入分支直接 `process.exit(0)`——即使那个 shutdown 还卡在
    /// `dispose()`。因此这里用 [`Self::shutdown_once`] 的重入语义，而不是只等待已有调用者。
    pub(super) async fn finish_run(self: Arc<Self>) -> i32 {
        let cleanup = self.shutdown_once(0, None);
        tokio::pin!(cleanup);
        tokio::select! {
            biased;
            code = self.await_shutdown_code() => code,
            (code, _) = &mut cleanup => code,
        }
    }

    /// 等待“第一个 `shutdown` 完成”或“重入关停的强制退出码”，返回应使用的退出码。
    ///
    /// 重入关停（扩展在关停期间再次请求 / 测试 seam 的第二次调用）优先：TS 的重入分支
    /// 直接 `process.exit(exitCode)`，即使第一个 `shutdown` 还卡在 `dispose()`。
    pub(super) async fn await_shutdown_code(&self) -> i32 {
        let force = self.force_exit_code.load(Ordering::SeqCst);
        if force != NO_FORCE_EXIT {
            return force;
        }
        let mut receiver = self.shutdown_exit.subscribe();
        loop {
            let force = self.force_exit_code.load(Ordering::SeqCst);
            if force != NO_FORCE_EXIT {
                return force;
            }
            if let Some(code) = *receiver.borrow_and_update() {
                return code;
            }
            if receiver.changed().await.is_err() {
                return self.exit_code.load(Ordering::SeqCst);
            }
        }
    }

    /// `checkShutdownRequested()`：扩展请求关停时执行 `shutdown()`。
    #[doc(hidden)]
    pub async fn check_shutdown_requested(self: &Arc<Self>) -> Option<i32> {
        if !self.shutdown_requested.load(Ordering::SeqCst) {
            return None;
        }
        Some(self.shutdown_once(0, None).await.0)
    }

    /// 进程信号触发关停（测试 seam；不调用 `process::exit`）。
    #[doc(hidden)]
    pub async fn shutdown_for_signal(self: &Arc<Self>, signal: Option<RunSignal>) -> i32 {
        let (code, skip_flush) = match signal {
            Some(signal) => (signal.exit_code(), signal.skips_flush()),
            None => (0, false),
        };
        // TS 的重入分支立即 `process.exit(exitCode)`：第一个调用者执行完整流程，
        // 重入调用返回调用方自己的退出码。
        let _ = self.shutdown_once(code, Some(skip_flush)).await;
        code
    }

    /// `shutdown(exitCode, signal)`：幂等；第一次调用者执行完整序列。
    ///
    /// 重入调用模拟 TS 的 `process.exit(exitCode)`：记录调用方的退出码并立刻唤醒所有
    /// 等待者。真实信号的“第二个信号”不再走这里——shutdown 开头已还原默认处置，内核直接
    /// 终止进程（见 [`Self::perform_shutdown`]）；这条分支覆盖扩展在关停期间再次请求关停
    /// 以及测试 seam 的直接调用。
    pub(super) async fn shutdown_once(
        self: &Arc<Self>,
        code: i32,
        skip_flush: Option<bool>,
    ) -> (i32, bool) {
        if self.shutting_down.swap(true, Ordering::SeqCst) {
            force_exit(self, code);
            return (code, false);
        }
        self.perform_shutdown(code, skip_flush).await;
        (code, true)
    }

    /// `shutdown` 的完整序列（TS §2.6.9 步骤 2-7）。
    async fn perform_shutdown(self: &Arc<Self>, code: i32, skip_flush: Option<bool>) {
        self.exit_code.store(code, Ordering::SeqCst);
        self.v3.stop_live_turns();
        // TS 步骤 2：先移除信号处理器（`process.off`），Node 随即恢复默认处置。之后到达的
        // SIGTERM/SIGHUP 由内核按默认动作终止进程（dispose 期间的“第二个信号”因此是
        // `signal=SIGTERM/SIGHUP, code=null`，而不是走重入分支）。嵌入式调用方在
        // `run_rpc_mode` 返回后也不再被遗留的处理器吞掉信号。
        for cleanup in std::mem::take(&mut *lock(&self.signal_cleanups)) {
            cleanup();
        }
        // 退订会话事件与 agent 背压。
        if let Some(unsubscribe) = lock(&self.unsubscribe).take() {
            unsubscribe();
        }
        if let Some(unsubscribe) = lock(&self.unsubscribe_backpressure).take() {
            unsubscribe();
        }
        *lock(&self.question_enabled) = false;
        lock(&self.question_pending).clear();
        lock(&self.pending).clear();
        // 旁路会话只存在内存里：关停前先中止并释放，不写任何会话文件。
        self.close_side().await;
        // `await runtimeHost.dispose()`（emit session_shutdown{reason:"quit"}）。
        self.host.dispose().await;
        // `detachInput()` + `stdin.pause()`：停止读取，不关闭 stdin。
        self.input_stop.cancel();
        // SIGTERM 不 flush；其它情况先 flush 再退出。
        if !skip_flush.unwrap_or(false) {
            self.io.flush().await;
        }
        self.shutdown_exit.send_replace(Some(code));
        // 信号监听任务已在开头的 cleanup 里取消；这里只回收句柄。
        let _tasks = std::mem::take(&mut *lock(&self.signal_tasks));
    }
}

/// 重入关停：记录第一个重入调用者的退出码并唤醒所有等待者（TS 的 `process.exit`）。
///
/// `compare_exchange` 只让第一个重入者留下退出码；每次都 `send_replace` 唤醒等待者，
/// 即使退出码已被占用——等待者总是能立刻看到 `Some(_)` 并返回。
fn force_exit(server: &RpcServer, code: i32) {
    server
        .force_exit_code
        .compare_exchange(NO_FORCE_EXIT, code, Ordering::SeqCst, Ordering::SeqCst)
        .ok();
    server.shutdown_exit.send_replace(Some(code));
}
