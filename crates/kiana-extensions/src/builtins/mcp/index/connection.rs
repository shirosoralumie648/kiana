//! 创建并启动 MCP 服务器连接，跟踪当前尝试。
//! 等待服务器就绪，并向会话报告配置与连接问题。

use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::types::{ExtensionContextApi, ExtensionMode};
use kiana_ext_api::ui::NotifyKind;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::builtins::mcp::approval::ProjectApprovalStatus;
use crate::builtins::mcp::runtime::{
    McpServerConnection, McpServerConnectionOptions, ProviderTokenFn, ServerState,
    create_default_transport_with_settings_env,
};

use super::connection_auth::{apply_connection_change, drop_tokens_at_sign_in};
use super::server_section::has_direct_tools;
use super::server_status::describe_state;
use super::state_helpers::{
    credentials_for, emit_change, find_server, new_ready, server_log_for, start_is_current,
    wait_ready,
};
use super::tool_catalog::sort_servers;
use super::tool_registration::{register_tools, register_tools_if_ready};
use super::{
    ConnectionEvent, LocalOnly, McpExtensionOptions, SharedState, current_policy, lock,
    policy_block_reason,
};

/// 下一个连接 attempt（TS 的 `Symbol()`）。
static NEXT_ATTEMPT: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// 连接
// ---------------------------------------------------------------------------

/// 创建服务器的连接。TS: `createConnection`。
///
/// 只构造 [`McpServerConnection`]（构造函数本身不发起连接）。`entry`/`cwd`/`model_registry`
/// 在一次短锁内取快照；凭据存储与日志实例也在这里惰性取得。
///
/// 两个回调都在可能的多线程上下文中运行：
/// - `on_tools` 把事件交给本地桥任务（由桥任务再判断 attempt）；
/// - `on_change` 先复核 attempt：当前才记录登录快照并通知重绘，过期则只清理该 attempt
///   的快照。
///
/// 构造完成后把连接写回 `servers[i].connection` 并 `emit_change`；服务器在取快照之后被
/// 删除时返回 `None`（调用方按“已被替换”处理）。
fn create_connection(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &McpExtensionOptions,
    server_name: &str,
    attempt: u64,
) -> Option<Arc<McpServerConnection>> {
    let entry = lock(state)
        .servers
        .iter()
        .find(|s| s.entry.name == server_name)?
        .entry
        .clone();
    let connection = prepare(local, state, options, entry, attempt);
    if connection.entry.scope == Some(super::McpServerScope::Project) {
        let cwd = lock(state).session_cwd.clone();
        connection
            .protect_project_requests(&kiana_core::config::get_agent_dir(), &cwd)
            .ok()?;
    }
    let mut guard = lock(state);
    let server = guard
        .servers
        .iter_mut()
        .find(|server| server.entry.name == server_name)?;
    server.connection = Some(Arc::clone(&connection));
    drop(guard);
    emit_change(local);
    Some(connection)
}

/// The caller owns an unpublished connection until an explicit commit.
/// Callbacks from a failed probe cannot claim another server's attempt.
pub(super) fn prepare(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &McpExtensionOptions,
    entry: super::McpServerEntry,
    attempt: u64,
) -> Arc<McpServerConnection> {
    let server_name = entry.name.clone();
    let (cwd, registry, settings_env, requests) = {
        let guard = lock(state);
        (
            guard.session_cwd.clone(),
            guard.model_registry.clone(),
            Arc::clone(&guard.settings_env),
            guard.requests.clone(),
        )
    };
    let create_transport = options.create_transport.clone().unwrap_or_else(|| {
        let sandbox = options.sandbox.clone();
        Arc::new(move |entry, cwd, auth_provider| {
            create_default_transport_with_settings_env(
                entry,
                cwd,
                auth_provider,
                sandbox.clone(),
                &settings_env,
            )
        })
    });
    let credentials = credentials_for(state);
    let provider_token: Option<ProviderTokenFn> = registry.map(|registry| {
        Arc::new(move |provider: String| {
            let registry = registry.clone();
            let future: kiana_ext_api::BoxFuture<'static, Option<String>> =
                Box::pin(async move { registry.get_api_key_for_provider(&provider).await });
            future
        }) as ProviderTokenFn
    });
    let log = (*server_log_for(state)).clone();
    let sender_tools = local.sender.clone();
    let queued_tools = Arc::clone(&local.queued_tools);
    let wake_tools = Arc::clone(&local.wake);
    let server_tools = server_name.to_string();
    let on_tools: crate::builtins::mcp::runtime::McpConnectionCallback =
        Arc::new(move |connection: &McpServerConnection| {
            super::send_connection_event(
                &sender_tools,
                &queued_tools,
                &wake_tools,
                ConnectionEvent::Tools {
                    connection: Box::new(connection.clone()),
                    attempt,
                    server: server_tools.clone(),
                },
            );
        });
    let sender_change = local.sender.clone();
    let queued_change = Arc::clone(&local.queued_tools);
    let wake_change = Arc::clone(&local.wake);
    let server_change = server_name.to_string();
    let state_for_change = Arc::downgrade(state);
    let on_change: crate::builtins::mcp::runtime::McpConnectionCallback =
        Arc::new(move |connection: &McpServerConnection| {
            let Some(state_for_change) = state_for_change.upgrade() else {
                return;
            };
            // 与 TS 的 `isCurrent()` 一样：仅当前连接写入快照并重绘，迟到的变化只清理快照。
            if start_is_current(&state_for_change, &server_change, attempt) {
                apply_connection_change(&state_for_change, connection, attempt);
                super::send_connection_event(
                    &sender_change,
                    &queued_change,
                    &wake_change,
                    ConnectionEvent::Change,
                );
            } else {
                drop_tokens_at_sign_in(&state_for_change, attempt);
            }
        });
    let connection = McpServerConnection::with_requests(
        McpServerConnectionOptions {
            entry,
            cwd,
            create_transport,
            credentials,
            provider_token,
            on_tools,
            on_change: Some(on_change),
            log: Some(log),
        },
        requests,
    );
    Arc::new(connection)
}

pub(super) fn next_attempt() -> u64 {
    NEXT_ATTEMPT.fetch_add(1, Ordering::SeqCst)
}

/// 后台连接服务器。`server.ready` 在连接或失败后 resolve；返回的 future 在其后完成。
///
/// 同步部分先分配 `attempt` 并登记 `ready`（即使调用者不 poll 返回的 future，这个信号也
/// 已经就位），之后进入 async 体：
/// 1. 可选地等待 `after`（启用一台刚被禁用的服务器时等它的 `closing`）；
/// 2. 复核 attempt → `create_connection` → 再复核；
/// 3. `get_client()`：连接失败不会让 future 失败，状态已由 runtime 写成 failed/needs-auth；
/// 4. 发送就绪信号，并在同批连接结束后按规范顺序发布工具。
pub(super) fn start_connection(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &McpExtensionOptions,
    server_name: String,
    after: Option<watch::Receiver<bool>>,
) -> LocalBoxFuture<'static, ()> {
    let attempt = next_attempt();
    let (ready_id, ready_sender, ready_receiver) = new_ready();
    let signal = {
        let mut guard = lock(state);
        let signal = guard.session.clone();
        let Some(server) = guard
            .servers
            .iter_mut()
            .find(|server| server.entry.name == server_name && server.is_available())
        else {
            return Box::pin(async {});
        };
        server.attempt = Some(attempt);
        server.ready = Some((ready_id, ready_receiver));
        signal
    };
    let local = Rc::clone(local);
    let state = Arc::clone(state);
    let options = options.clone();
    Box::pin(async move {
        async {
            if let Some(receiver) = after {
                tokio::select! {
                    biased;
                    () = signal.cancelled() => return,
                    () = wait_ready(&receiver) => {}
                }
            }
            if !start_is_current(&state, &server_name, attempt) {
                return;
            }
            let policy = current_policy(&state);
            let Some(candidate) = find_server(&state, &server_name) else {
                return;
            };
            let approval = candidate.project_approval.as_ref().map(|_| {
                let cwd = lock(&state).session_cwd.clone();
                let agent_dir = kiana_core::config::get_agent_dir();
                let status = ProjectApprovalStatus::evaluate(
                    &candidate.entry,
                    policy.as_ref().ok().and_then(|p| p.as_deref()),
                    &agent_dir,
                    &cwd,
                );
                if status != ProjectApprovalStatus::Approved || options.load_config.is_some() {
                    return status;
                }
                let fresh = crate::builtins::mcp::config::load_mcp_config(
                    crate::builtins::mcp::config::LoadMcpConfigOptions {
                        agent_dir,
                        cwd,
                        project_trusted: true,
                    },
                );
                if fresh.servers.iter().any(|entry| {
                    entry.scope == candidate.entry.scope
                        && entry.name == candidate.entry.name
                        && crate::builtins::mcp::approval::fingerprint(entry)
                            == crate::builtins::mcp::approval::fingerprint(&candidate.entry)
                }) {
                    status
                } else {
                    ProjectApprovalStatus::Pending
                }
            });
            let blocked = {
                let mut guard = lock(&state);
                guard.servers.iter_mut().any(|server| {
                    if server.entry.name != server_name || server.attempt != Some(attempt) {
                        return false;
                    }
                    server.blocked_by = policy_block_reason(&policy, &server.entry);
                    server.project_approval = approval.clone();
                    !server.is_available()
                })
            };
            if blocked {
                emit_change(&local);
                return;
            }
            if let Some(connection) =
                create_connection(&local, &state, &options, &server_name, attempt)
                && start_is_current(&state, &server_name, attempt)
            {
                let _ = connection.get_client().await;
            }
        }
        .await;
        let _ = ready_sender.send(true);
        if !signal.is_cancelled()
            && let Some(api) = local.live_api()
        {
            register_tools_if_ready(&api, &state);
        }
    })
}

/// 首个 prompt 等待服务器启动连接，返回是否超时。
///
/// `-p`（`Print`）与 `Json` 没有界面让用户继续等待，所以等全部可用服务器，避免第一次模型
/// 请求看不到它们的工具和 instructions；`Tui`/`Rpc` 仍只等最后一个 direct 服务器之前的
/// 前缀（非 direct 服务器由 codemode/tool_search 在需要时等待）。两种等待都受
/// `startup_wait_ms` 限制，超时后把尚未连上的服务器状态告诉模型。
pub(super) async fn wait_for_direct_servers(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    ctx: &dyn ExtensionContextApi,
    startup_wait_ms: u64,
) -> bool {
    let wait_for_all = matches!(ctx.mode(), ExtensionMode::Print | ExtensionMode::Json);
    let (ready, signal) = {
        let mut guard = lock(state);
        if guard.waited_for_startup || guard.session.is_cancelled() {
            return false;
        }
        guard.waited_for_startup = true;
        let mut available: Vec<_> = guard
            .servers
            .iter()
            .filter(|server| server.is_available())
            .cloned()
            .collect();
        sort_servers(&mut available);
        if wait_for_all {
            let ready: Vec<_> = available
                .into_iter()
                .filter_map(|server| server.ready.map(|(_, receiver)| receiver))
                .collect();
            (ready, guard.session.clone())
        } else {
            let Some(last_direct) = available
                .iter()
                .rposition(|server| has_direct_tools(&server.entry))
            else {
                return false;
            };
            let ready: Vec<_> = available
                .into_iter()
                .take(last_direct + 1)
                .filter_map(|server| server.ready.map(|(_, receiver)| receiver))
                .collect();
            (ready, guard.session.clone())
        }
    };
    if ready.is_empty() {
        return false;
    }
    let waits = futures::future::join_all(
        ready
            .into_iter()
            .map(|receiver| async move { wait_ready(&receiver).await }),
    );
    let wait = tokio::time::timeout(std::time::Duration::from_millis(startup_wait_ms), waits);
    let timed_out = tokio::select! {
        biased;
        () = signal.cancelled() => return false,
        result = wait => result.is_err(),
    };
    if timed_out {
        ctx.ui().notify(
            "MCP servers are still connecting; their tools become available once connected.",
            Some(NotifyKind::Info),
        );
    }
    if let Some(api) = local.live_api() {
        register_tools(&api, state);
    }
    timed_out
}

/// 等待最新连接尝试（包括等待期间被替换的），或取消。
///
/// 每轮重新快照候选服务器的 `(ready_id, receiver)`，用 `join_all` 等它们结束；醒来后比较
/// 各服务器当前的 `ready_id`：只要有一个被重连/启用换掉，就整体再等一轮。没有候选、
/// 服务器被禁用/删除、或 `signal` 已取消时返回。
///
/// 之所以用循环而不是只等一次：等待期间 `start_connection` 可能被新的尝试替换，旧的
/// `ready` 结束不代表新尝试也结束了（与 TS 的 `for (;;)` 相同）。
pub(super) async fn wait_for_servers(
    state: &SharedState,
    waiting: &[String],
    signal: Option<&CancellationToken>,
) {
    loop {
        let ready: Vec<(String, u64, watch::Receiver<bool>)> = {
            let guard = lock(state);
            waiting
                .iter()
                .filter_map(|name| {
                    let server = guard
                        .servers
                        .iter()
                        .find(|server| &server.entry.name == name)?;
                    if !server.is_available() {
                        return None;
                    }
                    let (ready_id, receiver) = server.ready.as_ref()?;
                    Some((name.clone(), *ready_id, receiver.clone()))
                })
                .collect()
        };
        if ready.is_empty() || signal.is_some_and(CancellationToken::is_cancelled) {
            return;
        }
        let waits: Vec<LocalBoxFuture<'static, ()>> = ready
            .iter()
            .map(|(_, _, receiver)| {
                let receiver = receiver.clone();
                Box::pin(async move { wait_ready(&receiver).await }) as LocalBoxFuture<'static, ()>
            })
            .collect();
        match signal {
            Some(token) => {
                tokio::select! {
                    _ = futures::future::join_all(waits) => {}
                    () = token.cancelled() => return,
                }
            }
            None => {
                let _ = futures::future::join_all(waits).await;
            }
        }
        if signal.is_some_and(CancellationToken::is_cancelled) {
            return;
        }
        // 被禁用/删除的服务器视为已结束；`ready` 存在但 id 变了说明等待期间换了新尝试，
        // 需要回到循环顶部重新等。
        let unchanged = {
            let guard = lock(state);
            ready.iter().all(|(name, ready_id, _)| {
                let Some(server) = guard
                    .servers
                    .iter()
                    .find(|server| &server.entry.name == name)
                else {
                    return true;
                };
                !server.is_available()
                    || server
                        .ready
                        .as_ref()
                        .is_some_and(|(current_id, _)| current_id == ready_id)
            })
        };
        if unchanged {
            return;
        }
    }
}

/// 启动时报告需要用户处理的问题。TS: `reportProblems`。
///
/// `only == None` 时连同 `config_errors` 一起报告；`Some(names)` 时只看这些服务器
/// （`mcp_servers_change` 用它只报刚连接的服务器）。只有 `needs-auth` 与 `failed` 会形成
/// 条目，每行缩进两个空格，最后提示用户运行 `/mcp`。
pub(super) fn report_problems(
    ctx: &dyn ExtensionContextApi,
    state: &SharedState,
    only: Option<&[String]>,
) {
    let guard = lock(state);
    let mut lines: Vec<String> = Vec::new();
    if only.is_none() {
        for error in &guard.config_errors {
            lines.push(format!("config: {error}"));
        }
    }
    let names: Vec<String> = match only {
        Some(names) => names.to_vec(),
        None => guard
            .servers
            .iter()
            .map(|server| server.entry.name.clone())
            .collect(),
    };
    for name in names {
        let Some(server) = guard
            .servers
            .iter()
            .find(|server| server.entry.name == name)
        else {
            continue;
        };
        match server
            .connection
            .as_ref()
            .map(|connection| connection.state())
        {
            Some(ServerState::NeedsAuth) | Some(ServerState::Failed) => {
                lines.push(format!("{}: {}", name, describe_state(server, true)));
            }
            _ => {}
        }
    }
    drop(guard);
    if lines.is_empty() {
        return;
    }
    let body = lines
        .iter()
        .map(|line| format!("  {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    ctx.ui().notify(
        &format!("MCP servers need attention:\n{body}\nRun /mcp to fix."),
        Some(NotifyKind::Warning),
    );
}
