//! 定义宿主与 VM 启动器之间的事件回调和消息通道。
//! 同线程后端使用宿主事件循环闸门协调取消监听。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde_json::Value;
use tokio::sync::watch;

use crate::runtime::protocol::{HostToWorkerMessage, VmStartData};
use crate::types::{BoxFuture, CodemodeError};

/// 回调：launcher 用它报告 VM 做了什么。
///
/// TS: `execution.ts#VmEvents`。
pub trait VmEvents: Send + Sync {
    /// VM 的一条消息。这里做校验，所以 launcher 可以原样透传收到的任何值。
    ///
    /// 解码失败或宿主回调 panic 会以 `kind: "sandbox"` 结束本次执行，不会把错误抛回
    /// launcher；`done`/`crash` 之后到达的消息被忽略（`finished` 已置位）。
    fn message(&self, message: Value);
    /// VM 在桥接之外失败或停止，例如 worker 退出或远端错误。
    ///
    /// 错误原样进入结果（`kind` 不被改写）；若本次执行已有终态，这次调用被忽略。
    fn failure(&self, error: CodemodeError);
    /// Report sandbox preparation. Launchers that call this must call
    /// `script_ready` as soon as preparation succeeds.
    fn preparing_sandbox(&self) {}
    /// Start the script budget immediately before evaluating user JavaScript.
    fn script_ready(&self) {}
    /// Whether this receiver would benefit from live output and calls within VM turns.
    fn wants_live_events(&self) -> bool {
        false
    }
    /// 终态裁决后置位，供尚未安装 channel 的启动流程和 VM 中断路径读取。
    fn force_stop(&self) -> Option<Arc<AtomicBool>> {
        None
    }
    /// 只有把 VM 跑在宿主线程上的 launcher（[`crate::runtime::inline`]）才取它：它用这个闸门
    /// 把 abort 事件推迟到 VM 让出宿主之后（TS 里调用线程被计算占住，宿主事件
    /// 循环不跑）。worker 与 remote 的 launcher 不取，宿主事件照常立即触发；默认 `None`。
    fn host_event_loop(&self) -> Option<Arc<HostEventLoop>> {
        None
    }
}

/// 「宿主事件循环」闸门：让跑在宿主线程上的 VM 把 deadline 与 abort 事件推迟到它让出宿主
/// 之后的那个事件循环轮次。
///
/// Inline VM 计算期间保留 TS 的取消通知时序。脚本的墙钟 deadline 独立执行。
/// Launcher 显式占住闸门：[`set_busy`](Self::set_busy) 在 VM
/// 开始执行前调用，[`set_idle`](Self::set_idle) 在 VM 让出、且这一轮产生的 VM 消息都交给
/// 宿主之后调用（TS 的微任务先于取消通知运行）；abort 监听先用
/// [`wait_until_idle`](Self::wait_until_idle) 等待。worker 与 remote 的 launcher 从不占用
/// 闸门，它们的宿主事件照常立即触发。
///
/// `generation` 是唯一真相，`busy` 的 watch 只是唤醒信号：[`wait_until_idle`](Self::wait_until_idle)
/// 每轮先订阅再读 `generation`，因此不会在「读到忙」与「开始等待」之间错过一次
/// [`set_idle`](Self::set_idle)。
pub struct HostEventLoop {
    /// 当前占用者（0 = 空闲）；每次占用加一，让出时必须带上同一代令牌。
    generation: AtomicU64,
    busy: watch::Sender<u64>,
}

impl HostEventLoop {
    /// 新建一个空闲的闸门（每次执行一个）。
    pub(super) fn new() -> Self {
        let (busy, _) = watch::channel(0);
        HostEventLoop {
            generation: AtomicU64::new(0),
            busy,
        }
    }

    /// VM 开始执行（宿主线程被它占住），返回这次占用的令牌。
    pub fn set_busy(&self) -> u64 {
        let token = self
            .generation
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1);
        let _ = self.busy.send(token);
        token
    }

    /// VM 让出宿主。调用方必须先把这一轮 VM 消息交给宿主。
    ///
    /// 只有令牌仍是最新时才会真正放开：并发的下一段执行可能已经重新占住了闸门。
    pub fn set_idle(&self, token: u64) {
        if self
            .generation
            .compare_exchange(token, 0, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            let _ = self.busy.send(0);
        }
    }

    /// 等到 VM 让出宿主；VM 从未开始或已经让出时立即返回。
    pub async fn wait_until_idle(&self) {
        loop {
            let mut busy = self.busy.subscribe();
            if self.generation.load(Ordering::SeqCst) == 0 {
                return;
            }
            if busy.changed().await.is_err() {
                return;
            }
        }
    }
}

/// 宿主对运行中 VM 的句柄。
///
/// TS: `execution.ts#VmChannel`。
pub trait VmChannel: Send + Sync {
    /// 向 VM 投递一条宿主消息。
    ///
    /// channel 装上之前（launcher 的 future 还没返回）产生的回复由 `Execution` 排队，装上后
    /// 按产生顺序冲洗。
    fn post(&self, message: HostToWorkerMessage);
    /// 请求 VM 关闭。只调用一次；可以在 worker 或远端 VM 真正退出之前完成。
    fn stop(&self) -> BoxFuture<'static, ()>;
}

/// 为一次执行启动 VM。返回的 future 失败时错误文本成为 `kind: "sandbox"` 的 message。
///
/// TS: `execution.ts#VmLauncher`。
pub type VmLauncher = Arc<
    dyn Fn(VmStartData, Arc<dyn VmEvents>) -> BoxFuture<'static, Result<Arc<dyn VmChannel>, String>>
        + Send
        + Sync,
>;

/// TS 的 `errorMessage(error)`：`Error` 取 `message`，否则 `String(error)`。
///
/// Rust 侧错误的 `Display` 就是 TS 的 `message`（docs/wiki/reference/ARCHITECTURE.md §4.1），所以这里直接取 `Display`。
/// `host.rs`/`inline.rs`/`remote.rs` 的 launcher 用它把失败文本拼进
/// `Failed to load QuickJS: …` 这类前缀（TS 的同一个导入）。
pub fn error_message(error: &(dyn std::error::Error + 'static)) -> String {
    error.to_string()
}
