//! `client.ts`：`McpClient` 状态机、pending 表、超时、取消与分页。
//!
//! TS 源：`packages/mcp/src/client.ts`。规格：`docs/wiki/reference/spec/telemetry-mcp.md` §13（§13.1–§13.8）、§27.3、
//! §30.2/§30.4/§30.5/§30.8/§30.25/§30.27/§30.30。
//!
//! # 结构
//!
//! [`McpClient`] 是 [`Arc`] 包着的句柄：客户端注册到**传输**上的三个回调只持有
//! `Weak<ClientInner>`（传输由 `ClientState` 强引用，回调再用强引用会形成环）；
//! 用户注册的请求 handler 与通知监听器以 `Arc` 句柄存在状态表里，捕获什么由调用方决定。
//! 所有可变状态在内部的 `ClientState` 里由一把短临界区的 `std::sync::Mutex` 保护
//! （§4.2：纯内存短临界区）。锁**从不**跨 `await` 持有。
//!
//! # 一次连接的生命周期
//!
//! 1. [`McpClient::new`]：状态为 `Idle`，预置 `ping` handler；配置了 [`Roots`] 时再预置
//!    `roots/list`。
//! 2. [`McpClient::connect`]：`Idle` → `Connecting`，保存传输并挂上三个传输监听器；握手依次
//!    是 `transport.start()` → `initialize` 请求 → 校验并记录 `serverInfo`/
//!    `serverCapabilities`/`instructions` → `transport.set_protocol_version` →
//!    `notifications/initialized` → `Connected`。任一步失败都会 `close()`，最终停在 `Closed`。
//! 3. 出站请求：`request()`/`ping()`/`call_tool()`/`read_resource()`/`list_*()` 在**调用时**
//!    同步完成 `require_transport`、预取消检查、分配 id、登记 pending 与定时器；真正的等待
//!    在独立 task 里（`start_request` → `PendingDriver::run`）。调用方 drop 返回的 future
//!    不会撤销已经开始的请求。
//! 4. 入站消息：传输回调 → `handle_message`，按 **response → request → notification** 归类。
//!    响应结算 pending；服务端请求先同步查 handler、登记 `incoming`，再在 task 里等待并把
//!    结果或错误写回；通知先处理内置的 `notifications/progress` 与
//!    `notifications/cancelled`，再按注册顺序派发。
//! 5. 关闭：[`McpClient::close`] 或传输 `on_close` → `mark_closed`：状态置 `Closed`，所有
//!    pending 以 `McpConnectionClosedError` 拒绝，所有 incoming 被取消，close 监听器按快照
//!    调用一次。`Closed` 是终态，不能重连。
//!
//! # 并发与锁
//!
//! 只有一把客户端锁（`ClientInner.state` 的 `std::sync::Mutex`）。**同时获取**时顺序固定为
//! **客户端锁 → 独立子锁**（`ListenerSet`、`IncomingEntry.reason`），代码里没有反向再取客户端
//! 锁的情况（`handle_cancelled` 是客户端锁 → `reason` 的嵌套例子）。注意这两个子锁并不由
//! 客户端锁保护，也会在不持客户端锁时被单独获取：`handle_notification` 在释放客户端锁后
//! 直接锁 `ListenerSet`，`RequestContext::reason` 与 `mark_closed` 也直接锁 `reason`。
//! 锁不跨 `await`。监听器、progress 回调与请求 handler 都在**释放客户端锁之后**
//! 调用（先把需要的 `Arc`/条目克隆出来再出锁），回调执行期间不占这把锁。锁中毒一律用
//! `PoisonError::into_inner` 继续：某次加锁期间 panic 后，后续调用不会因 `PoisonError`
//! 失败。
//!
//! # 调用方与测试
//!
//! 生产代码里构造并使用 `McpClient` 的地方是 `kiana-extensions/src/builtins/mcp/runtime.rs`
//! （MCP 服务器连接管理：配置 roots/timeout、注册通知与 close 监听器、`connect`、
//! `list_tools`、`call_tool`、`close`）。行为契约由 `crates/kiana-mcp/tests/client.rs` 的
//! 集成测试锁定（`packages/mcp/test/client.test.ts` 的 13 个 `it` 逐字移植，另有评审回归
//! 用例）。
//!
//! # 阅读顺序
//!
//! [`McpClientOptions`]/[`McpRequestOptions`] → [`McpClient::connect`]（`initialize`）→
//! `start_request`/`PendingDriver`（出站）→ `handle_message`（入站）→ `mark_closed`（关闭）。
//!
//! # 与 TS 的映射
//!
//! - `Promise` → `async fn`；`AbortSignal` → [`CancellationToken`]；`AbortSignal.reason` 没有等价物，
//!   因此 [`McpRequestOptions::signal_reason`] 显式携带 `signal.reason` 的 JSON 值（见 §13.5 的
//!   逐项实测表）：
//!   `None`（裸 abort，DOMException）→ `"AbortError: This operation was aborted"`，
//!   `Some(null)` → `"Aborted"`，其余 → `String(value)`。
//! - 每个请求用 `tokio::sync::watch` 保存截止时刻，以 [`tokio::time::sleep_until`] 等待。
//!   进度通知按同一有效等待时长重新设置截止时刻。
//! - `pending: Map<JsonRpcId, PendingRequest>` / `progressRequests` / `incoming` 三张表的键是
//!   [`JsonRpcId`]，其 `Eq`/`Hash` 已是 JS SameValueZero（§30.2）。
//! - `emitError` **不**捕获 listener 异常（§30.4）：Rust 的 error listener 返回 `Result`，
//!   错误沿调用链向上传播（传输的 message 派发点上表现为 `emit_message` 返回 `Err`）。
//! - `handleMessage` 的归类顺序是 **response → request → notification**（§13.7），与
//!   `parse_json_rpc_message` 的 request 优先不同；这里用
//!   [`classify_json_rpc_message`]。
//!
//! # 已知偏差（均为类型化 Rust 的固有差异）
//!
//! - 请求的**同步前缀**（`requireTransport`、预取消检查、分配 id、注册 pending、`armTimeout`）
//!   在调用 `request()`/`ping()`/`call_tool()`/… 的那一刻同步完成，与 TS 的
//!   `requestInternal` 在返回 Promise 之前完成这些步骤一致。`McpTransport::send` 本体是
//!   `async fn`，函数体在 driver task 的第一次 poll 才运行，因此"发出请求后立刻查询服务端收到
//!   的消息"仍需让出至少一次；但 id 占用与取消通知的行为与 TS 相同。
//! - `McpError::JsonRpc.code` 是 `i64`（冻结契约），非整数的 JSON-RPC error code 会被截断
//!   （TS 保留 f64）。
//! - 请求超时使用整毫秒调度，非有限值或非正值禁用定时器。正值截断并限制在 1 ms 至
//!   2,147,483,647 ms，`McpError::Timeout.timeout_ms` 保存实际调度的等待时长。
//! - `Roots` 的 `readonly Root[] | (() => ...)` 用 [`Roots`] 枚举表达：`List` 每次调用克隆一份
//!   全新数组（等价于 `[...roots]`），`Provider` 每次 `await` 提供者。[`Roots::fallible_provider`]
//!   对应"提供者 throw"（TS 的回 `-32603` 路径）。
//! - 请求 ID 是 `u64`（TS 的 `nextRequestId++` 到 2^53 才丢精度，实际不可达）。
//! - `McpClientOptions.capabilities` 的"显式 `null`"无法表达：TS 用
//!   `capabilities.roots === undefined` 判断是否补 `{}`，因此配置输入 `{roots: null}` 会原样发送
//!   `"roots": null`；[`ClientCapabilities`]（冻结契约）把 `null` 与缺省都读成 `None`，这里只能
//!   当作缺省处理。同理 `call_tool` 的 `args` 是 `Option<Map>`，表达不了 TS 的
//!   `callTool(name, null)` → `"arguments": null`（`None` 等价于 `undefined`，省略该键）。
//! - 出站 JSON 的**键序**对调用方构造的对象同样按结构体声明序：`initialize` 的
//!   `capabilities`（TS 里是 `{...options.capabilities}`，键序由调用方的对象字面量决定）与
//!   `roots/list` 的每个 `Root`（TS 原样发送数组里的对象）。能复刻的只有 TS 语义里的**追加**：
//!   自动补的 `capabilities.roots` 排在末尾。`extra`（未知键）同样排在已知键之后；需要逐字
//!   保留键序的调用方可以把全部键放进 `capabilities.extra`（客户端只发送它，不做类型化读取），
//!   这样 `extra` 的插入序就是线上键序。`Root` 没有等价的兜底（冻结契约）。
//! - `list_resources`/`list_resource_templates`/`list_*_page`/`read_resource`/`call_tool` 返回
//!   **类型化**结构体（`Resource`/`CallToolResult`/…，§4.9 冻结）：键序是结构体声明序而不是
//!   TS `{...item, name}` 的"服务端原序 + 追加"，且 `Resource.extra` 等未知键排在已知键之后。
//!   显式 `null` 的已知可选字段（含 `serverInfo`/`capabilities`/`Tool`/`contents[]`/
//!   `content[]` 及 `annotations`/`execution` 的**嵌套**层）都会被补进 `extra` 保留下来，
//!   但它们同样排在已知键之后。要做到逐字等价需要把这些方法的返回类型改成原始 `Value`（契约变更）。
//!
//! - `handleRequest` 的"同步前奏"（查 handler、`incoming.set`）在客户端消息派发里同步完成，
//!   之后才 spawn 等待部分；TS 的实现同样在第一个 `await` 之前同步完成这些步骤。
//! - `notifications/cancelled` 的发送是后台任务（TS 的 `void transport.send(...)`）；顺序上
//!   它排在当前请求的 reject 之后（先 `entry.reject`，再 `void send`）。发送失败
//!   经 `emitError` 上报（§13.7）；与 TS 一样，这次 `emitError` 发生在后台任务里，因此即使
//!   error listener 抛错也不会传回调用方。
//! - 请求的等待循环（`receiver`/定时器/取消/send）在**调用时**就放进独立 task 运行，对应 TS
//!   的"Promise executor 独立于 await 方"。因此调用方 drop 掉 `request()` 的 future 之后，
//!   超时仍然触发、`notifications/cancelled` 仍然发送、pending 条目仍然被清理（TS 语义）；
//!   即使在调用后立刻 drop（从未 poll）也一样。
//! - `with_progress_token` 对非对象 `params` 按 JS 对象展开处理（字符串/数组按索引展开）；
//!   字符串以 UTF-16 code unit 索引，孤立代理项在 JSON 里只能写成 U+FFFD（Rust 字符串是
//!   UTF-8，无法表达单个未配对的高/低代理项）。
//! - `handleRequest` 的后台 task 里，`emitError` 的 listener 异常无处传播（TS 里是未处理的
//!   Promise rejection），这里直接丢弃。

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::jsonrpc::{JsonRpcId, classify_json_rpc_message};
use crate::protocol_types::ClientCapabilities;

mod diagnostics;
mod driver;
mod incoming;
mod lifecycle;
mod operations;
mod options;
mod requests;
mod state;
mod subscriptions;
mod validation;

#[cfg(test)]
mod tests;

pub use diagnostics::{McpClientDiagnostics, McpInFlightRequest};
pub use incoming::RequestHandler;
pub use options::{
    ConnectionState, DEFAULT_CONNECT_TIMEOUT_MS, DEFAULT_REQUEST_TIMEOUT_MS,
    DEFAULT_TOOL_CALL_TIMEOUT_MS, McpClientOptions, McpRequestOptions, ProgressCallback,
    RequestContext, Roots,
};
pub use requests::abort_reason_string;
pub use subscriptions::{
    CloseListener, ElicitationCapabilities, ElicitationCompleteListener, ElicitationHandler,
    ErrorListener, LoggingMessageListener, McpSubscription, NotificationListener,
    ResourceUpdatedListener, SamplingCapabilities, SamplingHandler, TaskStatusListener,
};

use state::ClientInner;

/// `MAX_LIST_PAGES = 1_000`（包内常量，不从 crate 根再导出）。
pub const MAX_LIST_PAGES: usize = 1_000;

/// `McpClient`。
///
/// `McpClient` 可克隆；所有克隆共享同一份状态、监听器与 pending 表（TS 的对象引用语义）。
///
/// 一个客户端绑定一条传输：`connect` 时注入，`close` 时取走。支持会话恢复的传输可在连接
/// 期间重新握手，显式关闭后客户端进入终态。公开方法都取 `&self`，可分为三类：
///
/// - 连接管理：[`McpClient::connect`]、[`McpClient::close`] 与状态 getter；
/// - 出站：[`McpClient::request`]、[`McpClient::notify`]、[`McpClient::ping`]、
///   [`McpClient::call_tool`]、`list_*`、[`McpClient::read_resource`]；
/// - 入站：[`McpClient::set_request_handler`]、[`McpClient::on_notification`]、
///   [`McpClient::on_error`]、[`McpClient::on_close`]。
///
/// 请求类方法在调用时同步完成校验/占号/登记，返回的 future 只负责等结果；在 `Idle`/
/// `Connecting`/`Closed` 下调用会得到 `McpConnectionClosedError("MCP client is <state>")`
/// （`initialize` 内部是唯一例外，它以 `allow_connecting` 在握手期间放行）。
/// 会话恢复期间的新请求等待重新握手后才分配请求 ID。
#[derive(Clone)]
pub struct McpClient {
    inner: Arc<ClientInner>,
}

impl std::fmt::Debug for McpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpClient")
            .field("options", &self.inner.options)
            .field("connection_state", &self.connection_state())
            .finish()
    }
}
