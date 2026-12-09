//! 管理传输监听器、连接状态与初始化握手。
//! 处理显式关闭和传输关闭事件，并清理进行中的请求。

use std::sync::{Arc, PoisonError, Weak};
use std::time::Duration;

use serde_json::{Map, Value};

use crate::auth_provider::McpTransportError;
use crate::jsonrpc::McpError;
use crate::protocol_types::{
    Implementation, InitializeResult, ListChangedCapability, SUPPORTED_PROTOCOL_VERSIONS,
    is_supported_protocol_version,
};
use crate::transports::McpTransport;

use super::incoming::{IncomingEntry, handle_message};
use super::options::LATEST_PROTOCOL_VERSION;
use super::requests::{RequestStart, await_pending, remove_pending, timeout_millis};
use super::state::{ClientInner, PendingEntry, SessionRecoveryState};
use super::subscriptions::emit_error;
use super::validation::validate_initialize_result;
use super::{CloseListener, ConnectionState, JsonRpcId, McpClient, McpRequestOptions};

pub(super) enum SessionExpiryAction {
    Recover,
    Close,
    Ignore,
}

// ---------------------------------------------------------------------------
// connect（§13.3）
// ---------------------------------------------------------------------------

impl McpClient {
    /// `connect(transport)`：启动传输、执行 `initialize` 握手、发送 `notifications/initialized`。
    ///
    /// 只允许从 `Idle` 调用；其他状态（含 `Closed`）返回
    /// `Cannot connect MCP client in <state> state`，不会碰传输。
    ///
    /// 任何失败都会经 `close()` 把状态置为 `"closed"`（§30.8：之后不能重连）。
    ///
    /// 失败来源包括 `transport.start()`、`initialize` 请求本身、结果形状校验、服务器选了不受
    /// 支持的协议版本、`notifications/initialized` 发送失败。成功返回值就是服务器的
    /// `initialize` 结果。`server_info`/`server_capabilities`/`instructions`/
    /// `protocol_version` 在 `initialize` 结果校验与版本检查通过后即写入；若只是其后的
    /// `notifications/initialized` 发送失败，`connect` 返回 `Err`，但四个 getter 已经按结果
    /// 赋值（`instructions` 在服务器未提供时仍为 `None`）。
    pub async fn connect(
        &self,
        transport: Arc<dyn McpTransport>,
    ) -> Result<InitializeResult, McpTransportError> {
        {
            let mut state = self.inner.lock();
            if state.status != ConnectionState::Idle {
                return Err(McpTransportError::new(format!(
                    "Cannot connect MCP client in {} state",
                    state.status
                )));
            }
            state.status = ConnectionState::Connecting;
            state.transport = Some(Arc::clone(&transport));
        }

        self.inner.lock().manages_sessions =
            self.inner.options.auto_recover_session && transport.enable_session_recovery();
        self.install_transport_listeners(&transport);

        let result = {
            let _recovery = self.inner.recovery.lock().await;
            self.handshake(&transport, false).await
        };
        match result {
            Ok(result) => Ok(result),
            Err(error) => {
                self.inner.lock().last_error = Some(error.clone());
                let _ = self.close().await;
                Err(error)
            }
        }
    }

    /// 把三个传输监听器（消息/错误/关闭）挂到 `transport` 上，并把退订句柄存入 `disposers`。
    ///
    /// 监听器只捕获 `Weak<ClientInner>`：`ClientState.transport` 强引用传输，传输又持有这些
    /// 回调，用强引用会形成环、客户端永不释放。`Weak::upgrade` 失败（客户端已 drop）时该事件
    /// 被静默忽略。
    ///
    /// 调用顺序保证监听器先于 `transport.start()` 安装（`connect` 先调本函数，再由
    /// `initialize` 启动传输），否则启动阶段到达的消息会没人接收。
    fn install_transport_listeners(&self, transport: &Arc<dyn McpTransport>) {
        let message_client = Arc::downgrade(&self.inner);
        let message_listener = transport.on_message(Arc::new(move |message: &Value| {
            match Weak::upgrade(&message_client) {
                Some(inner) => handle_message(&inner, message),
                None => Ok(()),
            }
        }));

        let error_client = Arc::downgrade(&self.inner);
        let error_listener =
            transport.on_error(Arc::new(
                move |error: &McpTransportError| match Weak::upgrade(&error_client) {
                    Some(inner) => {
                        if error.is_session_expired() {
                            let generation = inner.lock().session_generation;
                            let client = McpClient {
                                inner: Arc::clone(&inner),
                            };
                            match client.expire_session(generation, error) {
                                SessionExpiryAction::Recover => {
                                    tokio::spawn(async move {
                                        let _ = client.recover_session(generation).await;
                                    });
                                }
                                SessionExpiryAction::Close => {
                                    tokio::spawn(async move {
                                        let _ = client.close().await;
                                    });
                                }
                                SessionExpiryAction::Ignore => {}
                            }
                        }
                        emit_error(&inner, error.clone())
                    }
                    None => Ok(()),
                },
            ));

        let close_client = Arc::downgrade(&self.inner);
        let close_listener =
            transport.on_close(Arc::new(move || match Weak::upgrade(&close_client) {
                // TS 的 `handleTransportClose` 没有 try/catch：error listener 的异常会从这里
                // 冲出 `transport.emitClose()`，传给调用 `server.close()` 的一方（§30.4）。
                Some(inner) => handle_transport_close(&inner),
                None => Ok(()),
            }));

        self.inner.lock().disposers = vec![message_listener, error_listener, close_listener];
    }

    /// `connect` 的握手主体：启动传输 → 发 `initialize` → 校验结果 → 记录服务器信息 →
    /// `set_protocol_version` → 发 `notifications/initialized` → 置 `Connected`。
    ///
    /// `initialize` 请求与 `notifications/initialized` 都传 `allow_connecting = true`，因为
    /// 此刻状态仍是 `Connecting`。服务器返回的 `protocolVersion` 不在受支持版本列表里时直接
    /// 报错；此时状态仍是 `Connecting`，由 [`McpClient::connect`] 调 `close()` 收尾。
    async fn handshake(
        &self,
        transport: &Arc<dyn McpTransport>,
        reconnecting: bool,
    ) -> Result<InitializeResult, McpTransportError> {
        let handshake = async {
            if reconnecting {
                transport.reset_expired_session().await?;
            } else {
                transport.start().await?;
            }
            self.initialize(transport, reconnecting).await
        };
        if let Some(millis) = timeout_millis(self.inner.options.timeout_for("initialize")) {
            tokio::time::timeout(Duration::from_millis(millis), handshake)
                .await
                .map_err(|_| McpTransportError::request_timeout(millis, "initialize", None))?
        } else {
            handshake.await
        }
    }

    async fn initialize(
        &self,
        transport: &Arc<dyn McpTransport>,
        reconnecting: bool,
    ) -> Result<InitializeResult, McpTransportError> {
        let mut capabilities = self.inner.options.capabilities.clone().unwrap_or_default();
        // `if (this.options.roots && capabilities.roots === undefined) capabilities.roots = {}`：
        // TS 用严格 `undefined` 判断，所以配置里显式写 `roots: null` **不会**被替换成 `{}`。
        // [`ClientCapabilities`] 把 `null` 与缺省都读成 `None`，但调用方仍可通过 `extra` 里的
        // `"roots"` 键表达"显式给了值"（`#[serde(flatten)]` 会把它原样写出）。
        let roots_explicit =
            capabilities.roots.is_some() || capabilities.extra.contains_key("roots");
        let auto_added_roots = self.inner.options.roots.is_some() && !roots_explicit;
        if auto_added_roots {
            let dynamic = matches!(
                self.inner.options.roots,
                Some(super::Roots::Provider(_) | super::Roots::FallibleProvider(_))
            );
            capabilities.roots = Some(ListChangedCapability {
                list_changed: dynamic.then_some(true),
                extra: Map::new(),
            });
        }

        let mut client_info = Implementation::new(
            self.inner.options.name.clone(),
            self.inner.options.version.clone(),
        );
        client_info.title = self.inner.options.title.clone();

        // TS 的 params 是对象字面量 `{ protocolVersion, capabilities, clientInfo }`，其中
        // `capabilities` 来自 `{ ...options.capabilities }`，自动补的 `roots` 由
        // `capabilities.roots = {}` **追加在末尾**。Rust 侧 `ClientCapabilities` 是类型化
        // 结构体，只能按声明序序列化（调用方在 TS 对象字面量里的键序无法表达，见模块文档的
        // 偏差说明）；但"自动补的 roots 排在末尾"可以逐字复刻（评审 finding 3）。
        let mut capabilities_value =
            serde_json::to_value(&capabilities).unwrap_or(Value::Object(Map::new()));
        if auto_added_roots
            && let Value::Object(map) = &mut capabilities_value
            && let Some(roots) = map.shift_remove("roots")
        {
            map.insert("roots".to_owned(), roots);
        }
        self.augment_interactive_capabilities(&mut capabilities_value);
        let mut params = Map::new();
        params.insert(
            "protocolVersion".to_owned(),
            Value::String(self.inner.options.protocol_version.map_or_else(
                || LATEST_PROTOCOL_VERSION.to_owned(),
                |version| version.as_str().to_owned(),
            )),
        );
        params.insert("capabilities".to_owned(), capabilities_value);
        params.insert(
            "clientInfo".to_owned(),
            serde_json::to_value(&client_info).unwrap_or(Value::Null),
        );
        let params_value = Value::Object(params);

        let RequestStart::Sent(response, _) = self.begin_request(
            "initialize",
            Some(&params_value),
            &McpRequestOptions::new(),
            true,
        )?
        else {
            unreachable!("the handshake does not wait for session recovery");
        };
        let result = validate_initialize_result(&await_pending(response).await?)?;
        if !is_supported_protocol_version(&result.protocol_version) {
            return Err(McpTransportError::new(format!(
                "MCP server selected unsupported protocol version {:?} during initialization. \
                 This client supports {}. Configure the server to use a supported version or update Kiana.",
                result.protocol_version,
                SUPPORTED_PROTOCOL_VERSIONS.join(", ")
            )));
        }
        // 先完成结果校验与版本检查，再一次性写入 getter 可见的状态；校验或版本检查失败时
        // 这些字段保持初始值（`None`），连接由 `connect` 的 `close()` 收尾。写入之后的
        // `notifications/initialized` 发送若失败，`connect` 仍返回 `Err`，但 getter 已经按
        // 结果赋值且不会回滚。
        {
            let mut state = self.inner.lock();
            state.protocol_version = Some(result.protocol_version.clone());
            state.server_info = Some(result.server_info.clone());
            state.server_capabilities = Some(result.capabilities.clone());
            state.instructions = result.instructions.clone();
        }
        transport.set_protocol_version(&result.protocol_version);
        self.notify_internal("notifications/initialized", None, true)
            .await?;
        let mut state = self.inner.lock();
        let expected = if reconnecting {
            ConnectionState::Connected
        } else {
            ConnectionState::Connecting
        };
        if state.status != expected || state.transport.is_none() {
            return Err(McpTransportError::from(McpError::connection_closed()));
        }
        state.status = ConnectionState::Connected;
        if reconnecting {
            state.session_generation += 1;
            state.session_recovery = SessionRecoveryState::Ready;
            state.last_recovery_at = Some(tokio::time::Instant::now());
        }
        drop(state);
        transport.session_initialized();
        Ok(result)
    }

    pub(super) fn expire_session(
        &self,
        generation: u64,
        error: &McpTransportError,
    ) -> SessionExpiryAction {
        const RECOVERY_RESET_WINDOW: Duration = Duration::from_secs(5);
        let (action, pending, incoming) = {
            let mut state = self.inner.lock();
            if !state.manages_sessions
                || state.status != ConnectionState::Connected
                || state.session_generation != generation
                || state.session_recovery != SessionRecoveryState::Ready
            {
                return SessionExpiryAction::Ignore;
            }
            if state
                .last_recovery_at
                .is_some_and(|at| at.elapsed() >= RECOVERY_RESET_WINDOW)
            {
                state.consecutive_session_expiries = 0;
            }
            state.consecutive_session_expiries =
                state.consecutive_session_expiries.saturating_add(1);
            state.last_error = Some(error.clone());
            let action = if state.consecutive_session_expiries > 1 {
                state.session_recovery = SessionRecoveryState::Exhausted;
                SessionExpiryAction::Close
            } else {
                state.session_recovery = SessionRecoveryState::Expired;
                SessionExpiryAction::Recover
            };
            let (pending, incoming) = take_in_flight(&mut state);
            (action, pending, incoming)
        };
        reject_in_flight(&self.inner, pending, incoming, error);
        action
    }

    pub(super) async fn recover_session(&self, generation: u64) -> Result<(), McpTransportError> {
        let _recovery = self.inner.recovery.lock().await;
        let transport = {
            let state = self.inner.lock();
            let Some(transport) = state
                .transport
                .as_ref()
                .filter(|_| state.status == ConnectionState::Connected)
            else {
                return Err(McpError::connection_closed().into());
            };
            if state.session_recovery == SessionRecoveryState::Exhausted {
                return Err(McpError::connection_closed().into());
            }
            if state.session_generation != generation
                || state.session_recovery == SessionRecoveryState::Ready
            {
                return Ok(());
            }
            transport.clone()
        };
        if let Err(error) = self.handshake(&transport, true).await {
            let _ = emit_error(&self.inner, error.clone());
            let _ = self.close().await;
            return Err(error);
        }
        Ok(())
    }
}

impl McpClient {
    /// `close()`：脱离传输、退订监听器、拒绝所有 pending 请求，然后关闭传输。幂等。
    ///
    /// TS 的 `markClosed` 之后才 `await transport?.close()`，且 `markClosed` 里 error listener
    /// 抛出的异常**不会**被吞掉——它会在 `await transport.close()` **之前**冲出 `close()`。
    /// 这里同样处理（§30.4）。
    ///
    /// 幂等：第二次调用时 `transport` 已被取走，`mark_closed` 因 `was_closed` 提前返回，
    /// close 监听器不会再触发（测试 `close_is_idempotent`）。返回错误有两个来源：close
    /// 监听器抛错后某个 error 监听器又抛错（此时剩余 close 监听器与 `transport.close()` 都会
    /// 被跳过），以及 `transport.close()` 自身的失败。
    pub async fn close(&self) -> Result<(), McpTransportError> {
        let transport = {
            let mut state = self.inner.lock();
            state.transport.take()
        };
        self.dispose_transport_listeners();
        mark_closed(
            &self.inner,
            McpTransportError::from(McpError::connection_closed()),
        )?;
        if let Some(transport) = transport {
            let result = transport.close().await;
            self.inner.lock().last_transport = Some(transport.diagnostics());
            result
        } else {
            Ok(())
        }
    }

    /// 取走 `disposers` 并逐个退订传输监听器（只在 `close()` 里调用）。
    ///
    /// 先在锁内 `take`、出锁后再退订，避免持着客户端锁去执行传输侧的代码；`disposers` 已
    /// 清空，所以重复调用是 no-op。
    fn dispose_transport_listeners(&self) {
        let disposers = {
            let mut state = self.inner.lock();
            std::mem::take(&mut state.disposers)
        };
        for disposer in disposers {
            disposer.unsubscribe();
        }
    }
}

/// `handleTransportClose()`：传输关闭事件 → `mark_closed`，错误与 `close()` 使用同一个
/// `McpConnectionClosedError`。因此状态机（置 `Closed`）、pending/incoming 结算与 close
/// 监听器行为与显式 `close()` 等价；区别是显式 `close()` 还会先 `state.transport.take()` 并
/// `dispose_transport_listeners()` 退订传输监听器，而这条路径只调用 `mark_closed`：传输关闭后
/// `ClientState.transport` 仍持有传输、`disposers` 也仍未退订（之后再调显式 `close()` 才会
/// 取走传输并退订）。
fn handle_transport_close(inner: &Arc<ClientInner>) -> Result<(), McpTransportError> {
    let transport = inner.lock().transport.clone();
    let diagnostics = transport.map(|transport| transport.diagnostics());
    let error = if let Some(details) = diagnostics
        .as_ref()
        .filter(|details| details.exit_code.is_some() || details.exit_signal.is_some())
    {
        let message = match (details.exit_code, details.exit_signal) {
            (Some(code), _) => format!("MCP stdio server exited with code {code}"),
            (None, Some(signal)) => format!("MCP stdio server exited on signal {signal}"),
            _ => unreachable!("stdio exit status is present"),
        };
        let message = match details.stderr_tail.as_deref() {
            Some(tail) => format!("{message}. Recent stderr:\n{tail}"),
            None => message,
        };
        let error = McpTransportError::from(McpError::connection_closed_with(message));
        inner.lock().last_error = Some(error.clone());
        error
    } else {
        McpError::connection_closed().into()
    };
    mark_closed(inner, error)
}

/// `markClosed(error)`：幂等；拒绝 pending、取消 incoming、按快照调用 close listener。
///
/// 无论是否已经是 `Closed`，pending 与 incoming 都会被 drain，保证表里不残留条目；但 close
/// 监听器只在**第一次**从其他状态进入 `Closed` 时调用。某个 close 监听器抛出的错误经
/// `emit_error` 上报；若某个 error listener 随后也抛错，该错误会中断剩余的 close 监听器。
fn mark_closed(
    inner: &Arc<ClientInner>,
    error: McpTransportError,
) -> Result<(), McpTransportError> {
    let (was_closed, pending, incoming, listeners) = {
        let mut state = inner.lock();
        let was_closed = state.status == ConnectionState::Closed;
        state.status = ConnectionState::Closed;
        let (pending, incoming) = take_in_flight(&mut state);
        // `[...this.closeListeners]`：close listener 是**快照**迭代（与 notification/error 不同），
        // 因此迭代期间新增/删除都不影响本次派发。
        let listeners: Vec<CloseListener> = state.close_listeners.clone();
        (was_closed, pending, incoming, listeners)
    };
    reject_in_flight(inner, pending, incoming, &error);
    if was_closed {
        return Ok(());
    }
    // Listener failures preserve the existing order and propagation contract.
    for listener in listeners {
        if let Err(listener_error) = listener() {
            emit_error(inner, listener_error)?;
        }
    }
    Ok(())
}

fn take_in_flight(
    state: &mut super::state::ClientState,
) -> (Vec<(JsonRpcId, PendingEntry)>, Vec<IncomingEntry>) {
    (
        state.pending.drain().collect(),
        state.incoming.drain().map(|(_, entry)| entry).collect(),
    )
}

fn reject_in_flight(
    inner: &Arc<ClientInner>,
    pending: Vec<(JsonRpcId, PendingEntry)>,
    incoming: Vec<IncomingEntry>,
    error: &McpTransportError,
) {
    for (id, entry) in pending {
        remove_pending(inner, &id, entry, Err(error.clone()));
    }
    for entry in incoming {
        // TS 的 `controller.abort(error)` 在**已取消**的控制器上是 no-op：被
        // `notifications/cancelled` 取消过的服务端请求保留第一次的 `signal.reason`
        // （评审 finding 6）。这里同样只在尚未取消时写入关闭原因。
        if !entry.token.is_cancelled() {
            let reason = error.as_mcp().map_or(Value::Null, |mcp| {
                let mut object = Map::new();
                object.insert("name".to_owned(), Value::String(mcp.name().to_owned()));
                object.insert("message".to_owned(), Value::String(mcp.to_string()));
                Value::Object(object)
            });
            *entry.reason.lock().unwrap_or_else(PoisonError::into_inner) = Some(reason);
            entry.token.cancel();
        }
    }
}
