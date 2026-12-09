use std::sync::Arc;

use crate::runtime::execution::VmEvents;
use crate::types::BoxFuture;

use super::{CodemodeRemoteExchange, CodemodeRemoteRequest};

/// Startup and live-output signaling for a remote adapter.
#[derive(Clone)]
pub struct CodemodeRemoteLifecycle {
    pub(super) events: Arc<dyn VmEvents>,
}

impl CodemodeRemoteLifecycle {
    /// Notify the host that preparation has finished and user JavaScript can run.
    pub fn script_ready(&self) {
        self.events.script_ready();
    }

    /// Whether the caller asked for live progress.
    pub fn wants_live_events(&self) -> bool {
        self.events.wants_live_events()
    }
}

/// 远端端，通常是 `CodemodeSandboxDurableObject` 的 Durable Object stub；任何带这个方法的东西
/// 都行，例如测试里的进程内对象。
///
/// TS: `remote.ts#CodemodeRemote`。
pub trait CodemodeRemote: Send + Sync {
    /// 跑一次执行；`exchange` 把 VM 的消息交给宿主并带回回答。
    ///
    /// 实现约定里有两处会改变调用方看到的错误：
    ///
    /// - 返回 `Ok(())` 之前应已通过 `exchange` 交付终态（`done`/`crash`）或 `failure`；
    ///   否则客户端报 `Remote sandbox returned before the script settled`（`kind:
    ///   "sandbox"`）。
    /// - `Err(message)` 即 TS 里 Promise 的拒绝值（取 `errorMessage` 文本），执行以
    ///   `Remote sandbox failed: <message>` 结束；future 的 panic 走同一条路径。
    ///
    /// 客户端已经 `stop`（正常结算、deadline、abort 或 `close()`）之后，上述错误不再上报：
    /// 本次执行已在本地结算。
    fn execute(
        &self,
        request: CodemodeRemoteRequest,
        exchange: CodemodeRemoteExchange,
    ) -> BoxFuture<'static, Result<(), String>>;

    /// Run with optional live forwarding and a separate preparation deadline.
    /// The default starts script timing when dispatching to a legacy adapter.
    fn execute_with_lifecycle(
        &self,
        request: CodemodeRemoteRequest,
        exchange: CodemodeRemoteExchange,
        lifecycle: CodemodeRemoteLifecycle,
    ) -> BoxFuture<'static, Result<(), String>> {
        lifecycle.script_ready();
        self.execute(request, exchange)
    }
}
