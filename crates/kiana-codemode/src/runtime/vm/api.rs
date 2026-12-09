//! 定义 VM 启动选项、会话句柄和启动错误。
//! 按编译特性选择 Wasm 后端，提供一致的启动与会话入口。

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

#[cfg(feature = "wasm")]
use super::wasm_impl;
use crate::runtime::protocol::{HostToWorkerMessage, WorkerToHostMessage};
use crate::wasm::CodemodeWasmModule;

/// `startVm` 的选项。
///
/// TS: `StartVmOptions`。整体移交给 [`start_vm`]，之后随 VM 线程存活到 `dispose`；两个回调
/// 都在 VM 线程上被调用，所以要求 `Send + Sync`。
pub struct StartVmOptions {
    /// 运行一个脚本所需的全部数据。
    pub data: crate::runtime::protocol::VmStartData,
    /// 编译好的 `quickjs.wasm`（与 TS 的 `WebAssembly.Module` 等价）。
    pub wasm: CodemodeWasmModule,
    /// QuickJS 对自身栈的守卫上限；缺省为 [`MAX_STACK_SIZE`](super::MAX_STACK_SIZE)。
    ///
    /// wasm 帧也用宿主线程的原生栈，所以守卫必须在原生栈耗尽之前触发：宿主栈溢出会让整个
    /// 执行失败，而不是抛出一个可 catch 的 `RangeError`。
    ///
    /// TS 的 `maxStackSize` 是任意 number，quickjs-wasi 的 `normalizeOptions` 用
    /// `RangeError` 拒绝非整数、负数与超过 [`MAX_STACK_SIZE`](super::MAX_STACK_SIZE) 的值；`Option<usize>` 只能
    /// 表示其中合法的整数，所以前两类在 Rust 里是类型层拒绝（编译错误），只有超限会在
    /// 运行期得到一个 name 为 `RangeError` 的 [`StartVmError`]。
    pub max_stack_size: Option<usize>,
    /// 这次 VM 可用的中断轮询次数（如果 launcher 计数）；只进入指纹。
    ///
    /// TS 的 `interruptBudget` 是任意 number，指纹用 JS 的 `String(number)` 插值；
    /// `Option<u32>` 是骨架冻结的 API（launcher 传的是整数计数），因此 `50000.5` 这类
    /// 非整数预算不可表示——已发布的后端都不传非整数。
    pub interrupt_budget: Option<u32>,
    /// 每条发往宿主的消息的回调，**同步**地由 VM 回调内调用。
    pub post: Arc<dyn Fn(WorkerToHostMessage) + Send + Sync>,
    /// QuickJS 的 interrupt handler；`true` 表示中断脚本。
    pub should_interrupt: Arc<dyn Fn() -> bool + Send + Sync>,
    /// 由宿主设置的强停标志，Wasmtime epoch 检查此标志，独立于 QuickJS 步数轮询。
    pub force_stop: Arc<AtomicBool>,
}

impl fmt::Debug for StartVmOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StartVmOptions")
            .field("data", &self.data)
            .field("max_stack_size", &self.max_stack_size)
            .field("interrupt_budget", &self.interrupt_budget)
            .finish_non_exhaustive()
    }
}

/// 一个绑定到某次脚本运行的 VM 会话。
///
/// TS: `VmSession`。`dispose` 之后不得再使用。
pub struct VmSession {
    #[cfg(feature = "wasm")]
    inner: Option<wasm_impl::Handle>,
    #[cfg(not(feature = "wasm"))]
    _private: (),
}

impl fmt::Debug for VmSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VmSession")
    }
}

impl VmSession {
    /// 把一条宿主回答交给 VM，并跑到它再次等待（或结束）。
    ///
    /// TS: `session.deliver(message)`。失败以 `crash` 消息报告，不返回 `Err`。
    ///
    /// 返回时脚本已经停住（或已 `done`/`crash`）。`dispose` 之后调用是 no-op。确定性模式下
    /// 结果必须带 `seq` 且不能回退或重复：早到的会先缓冲，缺 `seq`/重复会变成 `crash`。
    pub fn deliver(&mut self, message: HostToWorkerMessage) {
        #[cfg(feature = "wasm")]
        if let Some(session) = self.inner.as_mut() {
            session.deliver(message);
        }
        #[cfg(not(feature = "wasm"))]
        let _ = message;
    }

    /// 投递宿主回答，异步等待 VM 再次停住或结束。
    ///
    /// 取消等待后，已提交的投递仍会由 VM 按顺序处理。
    pub async fn deliver_async(&mut self, message: HostToWorkerMessage) {
        #[cfg(feature = "wasm")]
        if let Some(session) = self.inner.as_mut() {
            session.deliver_async(message).await;
        }
        #[cfg(not(feature = "wasm"))]
        let _ = message;
    }

    /// 释放 VM 的 wasm 实例。之后不得再使用本会话。
    ///
    /// TS: `session.dispose()`。只执行一次。
    ///
    /// wasm 后端下阻塞到 VM 线程退出（`join`）后才返回；重复调用是 no-op。
    pub fn dispose(&mut self) {
        #[cfg(feature = "wasm")]
        if let Some(session) = self.inner.as_mut() {
            session.dispose();
            self.inner = None;
        }
    }

    /// 停止 VM，异步等待其释放 Wasm 实例。
    pub async fn dispose_async(&mut self) {
        #[cfg(feature = "wasm")]
        if let Some(session) = self.inner.as_mut() {
            session.dispose_async().await;
            self.inner = None;
        }
    }
}

/// [`start_vm`] 失败：VM 根本创建不出来。
///
/// TS 的 `startVm` 在这种情况下 reject 一个 `Error`；调用方一般取 `errorMessage`
/// （`message`），而 `worker.ts:37` 那样把启动失败转成 `crash` 的调用方拼的是
/// `` `${error.name}: ${error.message}` ``，所以错误名也是契约的一部分（例如
/// `maxStackSize` 校验失败是 `RangeError`）。
///
/// # 文本
///
/// `Display` 只写 `message`；需要 `${name}: ${message}` 的调用方（如 worker 的 `crash` 文案）
/// 自己用 [`StartVmError::name`] 拼。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartVmError {
    name: &'static str,
    message: String,
}

impl StartVmError {
    /// 用原因文本构造一个普通 `Error`（TS 的 `error.name === "Error"`）。
    pub fn new(message: impl Into<String>) -> Self {
        StartVmError {
            name: "Error",
            message: message.into(),
        }
    }

    /// 用错误名与原因文本构造（TS 的 `error.name` / `error.message`）。
    ///
    /// `name` 是 `'static`：这几种错误来自固定的内建类型名（`"RangeError"` 等），不是数据。
    pub fn with_name(name: &'static str, message: impl Into<String>) -> Self {
        StartVmError {
            name,
            message: message.into(),
        }
    }

    /// TS 的 `error.name`（`"Error"`、`"RangeError"` …）。
    pub fn name(&self) -> &str {
        self.name
    }

    /// 原因文本（TS 的 `error.message`）。
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for StartVmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StartVmError {}

/// `startVm(options)`：创建 VM，跑完 prelude 与脚本，直到它第一次等待（或结束）。
///
/// 实际工作在专用的 VM 线程上完成。本函数异步等待就绪信号，返回时脚本已停在第一次等待或已结束。
///
/// # 失败
///
/// 返回 `Err` 的有两类路径（见 [`StartVmError`]）：
/// - VM 创建阶段：线程起不来、wasm 实例化/初始化失败、模块缺少要求的导出，或
///   `max_stack_size` 超过 [`MAX_STACK_SIZE`](super::MAX_STACK_SIZE)（错误名 `RangeError`）；
/// - 启动段（preamble）里宿主回调 panic：`run_vm_thread` 用 `catch_unwind` 把它转成
///   `StartVmError`（`QuickJS panicked while starting: …`）经就绪通道发回。
///
/// 脚本自己的求值错误不在这里：那条路径会先 `post` 一条失败的 `done`，然后返回 `Ok`。
/// feature `wasm` 关闭时本函数总是返回后端不可用的 `Err`。
pub async fn start_vm(options: StartVmOptions) -> Result<VmSession, StartVmError> {
    start_vm_with_ready(options, None).await
}

pub(crate) async fn start_vm_with_ready(
    options: StartVmOptions,
    on_ready: Option<Arc<dyn Fn() + Send + Sync>>,
) -> Result<VmSession, StartVmError> {
    #[cfg(feature = "wasm")]
    {
        wasm_impl::start(options, on_ready)
            .await
            .map(|session| VmSession {
                inner: Some(session),
            })
    }
    #[cfg(not(feature = "wasm"))]
    {
        let _ = (options, on_ready);
        Err(StartVmError::new(
            "the wasm backend is disabled (enable the \"wasm\" feature)",
        ))
    }
}
