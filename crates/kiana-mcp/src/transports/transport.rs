//! MCP transport contract and diagnostic snapshot.

use async_trait::async_trait;
use serde_json::Value;

use crate::auth_provider::McpTransportError;

use super::{
    McpTransportCloseListener, McpTransportErrorListener, McpTransportMessageListener,
    McpTransportSendOptions, Subscription,
};

/// 当前传输状态，用于程序诊断。`session_id` 和 `stderr_tail` 可能包含敏感信息。
#[derive(Debug, Clone, Default)]
pub struct TransportDiagnostics {
    pub mode: &'static str,
    pub session_id: Option<String>,
    pub exit_code: Option<i32>,
    pub exit_signal: Option<i32>,
    pub stderr_tail: Option<String>,
}

/// MCP 传输（`transports/transport.ts` 的 `McpTransport`）。
///
/// 所有方法都取 `&self`：传输以 `Arc<dyn McpTransport>` 共享给客户端与服务端请求 handler。
///
/// 本 crate 的实现：[`crate::transports::stdio::StdioTransport`]、
/// [`crate::transports::streamable_http::StreamableHttpTransport`]、
/// [`crate::transports::in_memory::InMemoryTransport`]（测试用）。crate 外
/// `kiana-extensions::builtins` 的 `mcp/runtime.rs` 也直接实现本 trait（一个只会失败的
/// `FailingTransport`）。`crate::client::McpClient` 只按 trait 对象使用传输，新增传输类型
/// 不需要改客户端。
// 同 `auth_provider`：`async-trait` 生成的 `#[must_use]` 触发 `double_must_use`。
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait McpTransport: Send + Sync {
    /// `start()`：打开底层连接。重复调用在 TS 里抛
    /// `` `MCP ... transport already started` ``。
    ///
    /// 本 crate 的三个实现并不一致：`StdioTransport` 与 `StreamableHttpTransport` 返回同名
    /// 错误，`InMemoryTransport` 的重复 `start` 只是再次置位 `started`（no-op，见其
    /// `start_twice_is_a_no_op_and_start_after_close_fails` 测试）。需要统一行为的调用方
    /// 应自己记录启动状态。
    async fn start(&self) -> Result<(), McpTransportError>;

    /// `send(message, options?)`。
    ///
    /// 收 [`Value`] 而不是 `JsonRpcMessage`：见模块文档（服务端风格的响应、键序逐字保留）。
    /// 观察 `options.signal` 的传输（目前是 `StreamableHttpTransport`）在 signal 已取消时
    /// **不得**再派发消息（例如授权刷新后的重试），但已经派发的消息不会被撤销；stdio 与
    /// in-memory 按 TS 语义完全忽略 `McpTransportSendOptions`（§15.2、§30.6），已取消的
    /// signal 仍会投递。细节见 [`McpTransportSendOptions`]。
    async fn send(
        &self,
        message: Value,
        options: McpTransportSendOptions,
    ) -> Result<(), McpTransportError>;

    /// `close()`：幂等。
    ///
    /// 实现负责释放底层资源（子进程、在途 HTTP 请求/SSE 读循环、对端连接），并通过
    /// [`TransportEvents::emit_close`](super::TransportEvents::emit_close) 通知 close 监听器（每个实例至多一次）。返回 `Ok` 不
    /// 保证监听器已经跑完：stdio 在 spawn 失败等路径上由后台任务稍后发出 close 事件。
    async fn close(&self) -> Result<(), McpTransportError>;

    /// `onMessage(listener)`，返回退订句柄。
    fn on_message(&self, listener: McpTransportMessageListener) -> Subscription;

    /// `onError(listener)`，返回退订句柄。
    fn on_error(&self, listener: McpTransportErrorListener) -> Subscription;

    /// `onClose(listener)`，返回退订句柄。
    fn on_close(&self, listener: McpTransportCloseListener) -> Subscription;

    /// `setProtocolVersion?(version)`：只有 HTTP 传输实现；默认 no-op。
    ///
    /// [`crate::client::McpClient`] 在 `initialize` 成功后无条件调用它（见 `client.rs` 的
    /// 握手流程），stdio 与 in-memory 忽略参数。`StreamableHttpTransport` 把版本存下来，
    /// 后续请求据此发 `MCP-Protocol-Version` 头（空串等价于未设置）。
    fn set_protocol_version(&self, _version: &str) {}

    /// Current transport mode for connection diagnostics.
    fn transport_mode(&self) -> &'static str {
        "custom"
    }

    /// The server-issued session identifier, when the transport uses one.
    fn session_id(&self) -> Option<String> {
        None
    }

    /// Opt into reporting session expiration without permanently closing the transport.
    fn enable_session_recovery(&self) -> bool {
        false
    }

    /// The client has published the initialized session and is ready to handle server events.
    fn session_initialized(&self) {}

    /// Discard the expired session and prepare the underlying connection for a new handshake.
    async fn reset_expired_session(&self) -> Result<(), McpTransportError> {
        Err(McpTransportError::new(
            "This MCP transport does not support session recovery",
        ))
    }

    /// 读取传输当前可用的诊断信息，不执行 I/O。
    fn diagnostics(&self) -> TransportDiagnostics {
        TransportDiagnostics {
            mode: self.transport_mode(),
            session_id: self.session_id(),
            ..TransportDiagnostics::default()
        }
    }
}
