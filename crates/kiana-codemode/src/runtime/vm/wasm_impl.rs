//! 在专用线程启动 Wasm 会话，并通过通道等待首次运行完成。
//! 管理启动握手、宿主结果投递、重抛 panic 与线程销毁。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use tokio::sync::oneshot;

use super::errors::crash_message;
use super::session::Session;
use super::{MAX_STACK_SIZE, StartVmError, StartVmOptions};
use crate::runtime::protocol::{HostResult, HostToWorkerMessage, WorkerToHostMessage};

/// 发给 VM 线程的命令。
enum Command {
    /// 应用一条宿主结果。
    Deliver(HostResult, ReplyTo),
    /// 释放 VM 并退出线程。
    Stop,
}

enum ReplyTo {
    Async(oneshot::Sender<Reply>),
    Sync(mpsc::Sender<Reply>),
}

impl ReplyTo {
    fn send(self, reply: Reply) {
        match self {
            ReplyTo::Async(sender) => {
                let _ = sender.send(reply);
            }
            ReplyTo::Sync(sender) => {
                let _ = sender.send(reply);
            }
        }
    }
}

/// VM 线程处理完一条命令的回复。
enum Reply {
    /// 处理完成（`post` 的消息已在返回前全部发出）。
    Done,
    /// 处理过程中 panic 了；调用方线程原样重新 panic（保持 `start_vm`/`deliver` 的
    /// 原有语义：宿主回调里的 panic 不会被吞掉）。
    Panicked(Box<dyn std::any::Any + Send>),
}

/// VM 线程的栈帧里取出 panic 文案（与 `std::panic::PanicHookInfo` 的载荷一致）。
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "unknown panic".to_string()
    }
}

/// 与 VM 线程的句柄（[`VmSession`](super::VmSession) 的内部表示）。
///
/// # 为什么要单独一个线程
///
/// wasm 帧用的是**调用线程**的原生栈，而 wasmtime 的 `max_wasm_stack` 绝不能超过线程
/// 真实可用的栈：超了不是 trap，而是进程 abort。宿主线程的栈大小（worker 线程、tokio
/// worker、测试线程）我们无法假设——默认都只有 2 MiB，比两档 wasm 预算
/// （[`WASM_STACK_SIZE`](super::WASM_STACK_SIZE) /
/// [`INLINE_WASM_STACK_SIZE`](super::INLINE_WASM_STACK_SIZE)）都小。VM 因此跑在自己创建的线程上
/// （[`VM_THREAD_STACK_SIZE`](super::VM_THREAD_STACK_SIZE)），`deliver`/`dispose` 通过通道把命令
/// 交给它并等到处理完成：
/// - `post` 依旧**同步**地在 VM 回调里被调用（只是换了个线程），顺序不变；
/// - `deliver` 返回时脚本已经跑到下一次等待，宿主观测到的时序与 TS 的同步 `deliver` 相同。
pub(super) struct Handle {
    commands: mpsc::Sender<Command>,
    force_stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    exited: Option<oneshot::Receiver<()>>,
}

impl Handle {
    /// 把一条宿主回答交给 VM 线程并等它处理完。
    ///
    /// 已 dispose、或命令通道断开时静默返回。VM 线程处理这条命令时 panic，会在**本**
    /// 线程上重新抛出（`resume_unwind`），调用方看到原始 panic 而不是被吞掉。
    pub(super) fn deliver(&mut self, message: HostToWorkerMessage) {
        let (send, receive) = mpsc::channel();
        self.send_result(message, ReplyTo::Sync(send));
        if let Ok(Reply::Panicked(payload)) = receive.recv() {
            std::panic::resume_unwind(payload);
        }
    }

    pub(super) async fn deliver_async(&mut self, message: HostToWorkerMessage) {
        let (send, receive) = oneshot::channel();
        self.send_result(message, ReplyTo::Async(send));
        if let Ok(Reply::Panicked(payload)) = receive.await {
            std::panic::resume_unwind(payload);
        }
    }

    fn send_result(&self, message: HostToWorkerMessage, reply: ReplyTo) {
        let HostToWorkerMessage::Result(result) = message;
        let _ = self.commands.send(Command::Deliver(result, reply));
    }

    /// 通知 VM 线程退出并等它释放 wasm 实例。
    ///
    /// 只执行一次；重复调用是 no-op。`join` 等 VM 线程在命令循环里看到 `Stop` 后退出。
    pub(super) fn dispose(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.exited = None;
    }

    pub(super) async fn dispose_async(&mut self) {
        self.stop();
        if let Some(exited) = self.exited.as_mut() {
            let _ = exited.await;
        }
        self.exited = None;
        self.thread = None;
    }

    fn stop(&self) {
        if self.exited.is_some() {
            self.force_stop.store(true, Ordering::Relaxed);
            let _ = self.commands.send(Command::Stop);
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // 启动或投递 future 可能刚取消，此时脚本仍在运行。交给 VM 强停，不阻塞调用方。
        self.stop();
    }
}

/// VM 线程主体：创建 VM、跑 `startVm` 的 try 块，然后处理 `deliver`/`dispose`。
fn run_vm_thread(
    options: StartVmOptions,
    max_stack_size: usize,
    runtime: Option<tokio::runtime::Handle>,
    ready: oneshot::Sender<Result<(), StartVmError>>,
    commands: mpsc::Receiver<Command>,
    on_ready: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    // 让 `post` 里的 `tokio::spawn`（若有）仍然可用：worker 后端的 post 运行在
    // `runtime.block_on` 里，换成 VM 线程后补上同样的上下文。
    let _entered = runtime.as_ref().map(|handle| handle.enter());
    // 就绪握手：`ready` 只发一条——要么是创建失败，要么是「启动段已经跑完」。调用方
    // `start` 等待 `ready_rx`；不 send 就 return 的话，它只能看到通道关闭
    // （`Failed to start QuickJS`）而拿不到真正的原因，所以下面每条路径都显式 send。
    let mut session = match Session::create(&options, max_stack_size) {
        Ok(session) => session,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let started = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        session.preamble(&options, max_stack_size, on_ready.as_deref())
    }));
    match started {
        Ok(Ok(())) => {}
        Ok(Err(Some(failure))) => {
            let message = crash_message(&failure);
            session.post(WorkerToHostMessage::Crash { message });
        }
        Ok(Err(None)) => {}
        Err(payload) => {
            let _ = ready.send(Err(StartVmError::new(format!(
                "QuickJS panicked while starting: {}",
                panic_text(&*payload)
            ))));
            return;
        }
    }
    // 启动段结束（成功，或已按 done/crash 收尾）：这时才放行调用方。之后的 `deliver`
    // 由下面的命令循环逐条处理。
    if ready.send(Ok(())).is_err() {
        return;
    }
    while let Ok(command) = commands.recv() {
        match command {
            Command::Deliver(message, reply_to) => {
                // 每条命令单独 `catch_unwind`：一次 `deliver` 里的宿主 panic 只回传给它的
                // 调用方，VM 线程继续服务下一条命令。
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    session.deliver(HostToWorkerMessage::Result(message));
                }));
                let reply = match outcome {
                    Ok(()) => Reply::Done,
                    Err(payload) => Reply::Panicked(payload),
                };
                // 取消一次回复等待不会撤销已投递的结果，也不会关闭会话。
                reply_to.send(reply);
            }
            Command::Stop => break,
        }
    }
    // `Stop`，或命令通道断开（调用方丢掉了 `Handle`）：释放会话与 wasm 实例后退出。
    session.dispose();
    drop(session);
}

/// `startVm(options)`：创建 VM 并跑到第一次等待（或结束）。
///
/// VM 创建、`startVm` 的 try 块和之后的每次 `deliver` 都跑在专用的 VM 线程上（见
/// [`Handle`]）；本函数等它跑到第一次等待后返回，因此宿主看到的时序与 TS 的同步
/// `startVm` 相同。
pub(super) async fn start(
    options: StartVmOptions,
    on_ready: Option<Arc<dyn Fn() + Send + Sync>>,
) -> Result<Handle, StartVmError> {
    let max_stack_size = options.max_stack_size.unwrap_or(MAX_STACK_SIZE);
    if max_stack_size > MAX_STACK_SIZE {
        // quickjs-wasi 的 `normalizeOptions` 对超限的 `maxStackSize` 抛 `RangeError`。
        return Err(StartVmError::with_name(
            "RangeError",
            format!("maxStackSize must be an integer between 0 and {MAX_STACK_SIZE}"),
        ));
    }
    let (command_tx, command_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = oneshot::channel();
    let (exit_tx, exit_rx) = oneshot::channel();
    let force_stop = Arc::clone(&options.force_stop);
    // `post` 里可能用 `tokio::spawn`：worker 后端的 post 原本跑在 runtime 上下文里，
    // 挪到 VM 线程后要补上同样的上下文，否则 `tokio::spawn` 会 panic。
    let runtime = tokio::runtime::Handle::try_current().ok();
    let thread = std::thread::Builder::new()
        .name("kiana-codemode-vm".to_string())
        .stack_size(super::VM_THREAD_STACK_SIZE)
        .spawn(move || {
            run_vm_thread(
                options,
                max_stack_size,
                runtime,
                ready_tx,
                command_rx,
                on_ready,
            );
            let _ = exit_tx.send(());
        })
        .map_err(|error| {
            StartVmError::new(format!("Failed to start the QuickJS thread: {error}"))
        })?;
    // 启动 future 被取消时，句柄的 Drop 会设置强停标志并通知线程退出。
    let mut handle = Handle {
        commands: command_tx,
        force_stop,
        thread: Some(thread),
        exited: Some(exit_rx),
    };
    let ready = ready_rx
        .await
        .unwrap_or_else(|_| Err(StartVmError::new("Failed to start QuickJS")));
    match ready {
        Ok(()) => Ok(handle),
        Err(error) => {
            handle.dispose_async().await;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests;
