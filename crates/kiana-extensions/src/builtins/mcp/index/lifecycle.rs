//! 处理 MCP 会话启动、注册变更、工具调用及关闭。
//! 按工具可达性等待服务器，并维护会话的服务器列表。

use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;

use futures::FutureExt;
use kiana_config::{McpGovernance, McpGovernancePaths};
use kiana_core::config::get_agent_dir;
use kiana_core::mcp_servers::{RegisteredMcpServer, mcp_namespace};
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::events::{
    ExtensionEvent, ExtensionEventResult, ExtensionHandler, ToolCallEvent,
};
use kiana_ext_api::tool_types::ReachesToolsResult;
use kiana_ext_api::types::{ExtensionApi, ExtensionContextApi};
use kiana_ext_api::ui::NotifyKind;
use serde_json::Value;

use crate::builtins::mcp::approval::{
    ApprovalPrompt, ContextApprovalPrompt, ProjectApprovalStatus, run_project_approvals,
};
use crate::builtins::mcp::config::{
    LoadMcpConfigOptions, LoadedMcpConfig, McpServerEntry, McpServerScope, load_mcp_config,
};
use crate::builtins::mcp::write_stderr_line;

use super::connection::{report_problems, start_connection, wait_for_servers};
use super::manager::approve_project_servers;
use super::resource_registration::is_resource_tool;
use super::state_helpers::{emit_change, find_server, take_session_connections, track};
use super::tool_catalog::discovery_wait_set;
use super::tool_registration::{ensure_discovery_active, register_tools};
use super::{
    LocalOnly, McpExtensionOptions, McpServer, SharedLocal, SharedState, current_policy, lock,
    policy_block_reason,
};

/// 首个 prompt 等待服务器启动连接的默认上限（毫秒）。TS: `DEFAULT_STARTUP_WAIT_MS`。
pub(super) const DEFAULT_STARTUP_WAIT_MS: u64 = 10_000;

/// 触达 `reach` 的调用是否需要该服务器：触达全部工具，或某个词包含服务器命名空间。
fn reaches_server(reach: &ReachesToolsResult, server: &str) -> bool {
    match reach {
        ReachesToolsResult::All => true,
        ReachesToolsResult::Names(words) => {
            let namespace = mcp_namespace(server);
            words.iter().any(|word| word.contains(&namespace))
        }
    }
}

// ---------------------------------------------------------------------------
// 事件处理器
// ---------------------------------------------------------------------------

/// 事件 handler 的结果类型。
type HandlerResult = Result<Option<ExtensionEventResult>, Box<dyn std::error::Error + Send + Sync>>;

/// 没有结果（TS 的 `undefined`）。
pub(super) fn no_result() -> HandlerResult {
    Ok(None)
}

/// 把 `Fn` 包装成标准事件处理器。
pub(super) fn standard_handler<F, Fut>(handler: F) -> ExtensionHandler
where
    F: Fn(ExtensionEvent, Arc<dyn ExtensionContextApi>) -> Fut + 'static,
    Fut: Future<Output = HandlerResult> + 'static,
{
    ExtensionHandler::Standard(Arc::new(move |event, ctx| Box::pin(handler(event, ctx))))
}

/// 缺省配置加载。TS: `defaultLoadConfig`。
///
/// 读 `<agentDir>/mcp.json` 与（项目被信任时的）`<cwd>/.kiana/mcp.json`。读取/校验错误
/// 只进 `LoadedMcpConfig::errors`，不会让事件处理器失败（`load_mcp_config` 不返回 `Result`）。
fn default_load_config(ctx: &dyn ExtensionContextApi) -> LoadedMcpConfig {
    load_mcp_config(LoadMcpConfigOptions {
        agent_dir: get_agent_dir(),
        cwd: ctx.cwd().to_path_buf(),
        project_trusted: ctx.is_project_trusted(),
    })
}

/// 扩展注册的服务器（`mcp.json` 定义的名字优先）。TS: `registeredServers`。
///
/// 判重按命名空间（`mcp_namespace`，`-`/`_` 等价）：被配置覆盖的注册只产生一条
/// `overridden` 说明，不会成为服务器。`registered_config` 保存注册时配置的
/// `JSON.stringify` 结果，`mcp_servers_change` 靠它判断扩展是否改了配置。
fn registered_servers(
    kiana: &Arc<dyn ExtensionApi>,
    state: &SharedState,
) -> (Vec<McpServer>, Vec<String>) {
    let configured_entries = lock(state).configured_entries.clone();
    let mut servers: Vec<McpServer> = Vec::new();
    let mut overridden: Vec<String> = Vec::new();
    for RegisteredMcpServer {
        name,
        config,
        extension_path,
    } in kiana.get_mcp_servers()
    {
        let configured = configured_entries
            .iter()
            .find(|entry| mcp_namespace(&entry.name) == mcp_namespace(&name));
        if let Some(configured) = configured {
            overridden.push(format!(
                "\"{name}\" registered by {extension_path} is overridden by \"{}\" in {}",
                configured.name, configured.source
            ));
            continue;
        }
        let registered_config =
            kiana_json::js_object::stringify(&serde_json::to_value(&config).unwrap_or(Value::Null));
        servers.push(McpServer {
            entry: McpServerEntry {
                name,
                config,
                source: extension_path,
                scope: Some(McpServerScope::Extension),
                override_: None,
            },
            project_approval: None,
            paused: false,
            blocked_by: None,
            connection: None,
            registered_config: Some(registered_config),
            #[cfg(feature = "tui")]
            message: None,
            attempt: None,
            ready: None,
            #[cfg(any(test, feature = "tui"))]
            closing: None,
        });
    }
    (servers, overridden)
}

/// `session_start`：载入配置、建连接。TS: `session_start` handler。
///
/// # 步骤
///
/// 1. 用 `options.load_config` 或 `default_load_config` 读配置，重建会话级配置字段
///    （`config_errors`、`project_config`、`auto_enable_codemode`、`warned_unreachable`、
///    `waited_for_startup`、`session_cwd`、`model_registry`、`configured_entries` 等）并把
///    `session` 换成新的未取消令牌；`servers` 整体重建为 `attempt=None`，因此旧连接的
///    `start_is_current` 判定全部失效。
/// 2. 组装服务器列表：配置文件条目在前、扩展注册的在后；与配置同名的注册被记入
///    `overridden` 并丢弃。
/// 3. 根据项目批准与策略设置连接门禁，再处理待批准条目。交互批准走本地后台任务。
///    `ensure_discovery_active` 只看可用条目的配置，所以不必等连接。
/// 4. 没有启用的服务器时报告问题并返回；否则为每台启用服务器构造 `start_connection`
///    future（同步登记 `attempt`/`ready`），放进 `local.pending`，再 `spawn_local` 驱动。
/// 5. 驱动前先 `yield_now()` 让首帧渲染，随后 `join_all`；会话未取消时最后
///    `report_problems`。
///
/// 非 TUI 的 `/mcp` 状态展示与带子命令的 `/mcp` 分派前会等它。与 TS 不同，这里没有
/// `MCP failed to load:` 的错误分支：runtime 静态链接，`start_connection` 不返回错误。
pub(super) async fn session_start(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &McpExtensionOptions,
    ctx: Arc<dyn ExtensionContextApi>,
) {
    let loaded = match &options.load_config {
        Some(load) => load(ctx.as_ref()),
        None => default_load_config(ctx.as_ref()),
    };
    let settings_env = ctx.mcp_settings_env();
    let mut servers: Vec<McpServer> = loaded.servers.iter().cloned().map(McpServer::new).collect();
    {
        let mut guard = lock(state);
        guard.config_errors = loaded.errors.clone();
        guard.project_config = loaded.project_config.clone();
        guard.auto_enable_codemode = loaded.auto_enable_codemode.unwrap_or(true);
        guard.warned_unreachable = false;
        guard.waited_for_startup = false;
        guard.session_cwd = ctx.cwd().to_path_buf();
        guard.settings_env = settings_env;
        guard.model_registry = Some(ctx.model_registry().clone());
        guard.reset_request_session(&ctx, options, &local.lifetime);
        guard.write_receipts.clear();
        guard.configured_entries = loaded.servers.clone();
    }
    let (registered, overridden_notes) = registered_servers(&local.api(), state);
    servers.extend(registered);
    let policy = match (&options.policy_provider, &options.policy) {
        (Some(provider), _) => Ok(Some(provider())),
        (None, Some(policy)) => Ok(Some(Arc::clone(policy))),
        (None, None) => McpGovernance::load_standard(ctx.cwd())
            .map(|governance| Some(Arc::new(governance)))
            .map_err(|error| format!("Could not load MCP governance: {error}")),
    };
    let snapshot = policy.as_ref().ok().and_then(|policy| policy.as_deref());
    for server in &mut servers {
        server.blocked_by = policy_block_reason(&policy, &server.entry);
        if server.project_approval.is_some() {
            server.project_approval = Some(ProjectApprovalStatus::from_governance(
                &server.entry,
                snapshot,
            ));
        }
    }
    {
        let mut guard = lock(state);
        match &policy {
            Err(error) => guard.config_errors.push(error.clone()),
            Ok(Some(governance)) if !governance.conflicts().is_empty() => guard
                .config_errors
                .extend(governance.diagnostics().iter().cloned()),
            _ => {}
        }
        guard.policy = policy.clone();
        guard.overridden = overridden_notes;
        guard.servers = servers;
    }
    let signal = lock(state).session.clone();
    local.pending.borrow_mut().take();
    emit_change(local);
    if lock(state)
        .servers
        .iter()
        .any(|server| server.project_approval == Some(ProjectApprovalStatus::Pending))
    {
        let mut prompt = ContextApprovalPrompt(Arc::clone(&ctx));
        if prompt.has_ui() {
            // The TUI starts pumping terminal input after the startup event returns.
            let (approval_local, state, options, ctx) = (
                Rc::clone(local),
                Arc::clone(state),
                options.clone(),
                Arc::clone(&ctx),
            );
            let approval_signal = signal.clone();
            drop(track(
                local,
                Box::pin(async move {
                    if approval_signal.is_cancelled() {
                        return;
                    }
                    if let Err(error) = approve_project_servers(
                        &approval_local,
                        &state,
                        &options,
                        ctx.as_ref(),
                        &mut prompt,
                        None,
                    )
                    .await
                    {
                        ctx.ui().notify(&error, Some(NotifyKind::Error));
                    }
                }),
            ));
        } else if let Ok(Some(governance)) = policy
            && let Err(error) = run_project_approvals(
                &mut prompt,
                ctx.cwd(),
                &McpGovernancePaths::default(),
                &mut Arc::unwrap_or_clone(governance),
                &loaded.servers,
                write_stderr_line,
            )
            .await
        {
            lock(state).config_errors.push(error);
        }
    }
    // Codemode/tool_search 从配置激活：TUI/RPC 首个 prompt 不等非 direct 服务器；
    // Print/Json 由 wait_for_direct_servers 在首个 prompt 等全部可用服务器。
    register_tools(&local.api(), state);
    ensure_discovery_active(local, state, ctx.as_ref());
    let enabled: Vec<String> = lock(state)
        .servers
        .iter()
        .filter(|server| server.is_available())
        .map(|server| server.entry.name.clone())
        .collect();
    if enabled.is_empty() {
        report_problems(ctx.as_ref(), state, None);
        return;
    }
    // 先登记这一批所有 ready 信号，再并发启动连接。
    let starts: Vec<LocalBoxFuture<'static, ()>> = enabled
        .into_iter()
        .map(|name| start_connection(local, state, options, name, None))
        .collect();
    let pending: LocalBoxFuture<'static, ()> = {
        let state = Arc::clone(state);
        let ctx = Arc::clone(&ctx);
        Box::pin(async move {
            // TS 的 `setImmediate`：让首帧渲染先发生。
            tokio::task::yield_now().await;
            futures::future::join_all(starts).await;
            if !signal.is_cancelled() {
                report_problems(ctx.as_ref(), &state, None);
            }
        })
    };
    let shared = pending.shared();
    *local.pending.borrow_mut() = Some(shared.clone());
    tokio::task::spawn_local(async move {
        shared.await;
    });
}

/// `tool_call`：等待该调用可能触达的服务器。
///
/// 等待集合取决于工具定义：
/// - 有 `reaches_tools`（codemode / tool_search）：`All` 等全部，`Names` 按“词包含服务器
///   命名空间”过滤（可能过度匹配，TS 相同）；
/// - 三个资源工具：等全部就绪服务器（它们能读任何服务器的资源）；
/// - 普通 MCP 工具：从 `tool_owners` 查找所属服务器；
/// - 其它工具：`waiting` 为空，立即返回。
///
/// 候选只包含启用且已有 `ready` 的服务器。输入只在 `ToolCallEvent::Custom` 时转成 JSON
/// 传给 `reaches_tools`；其它事件传 `null`。
pub(super) async fn on_tool_call(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    event: ToolCallEvent,
    ctx: &dyn ExtensionContextApi,
) {
    let tool_name = event.tool_name().to_string();
    let input = match &event {
        ToolCallEvent::Custom(event) => Value::Object(
            event
                .input
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        ),
        _ => Value::Null,
    };
    let Some(tool) = local
        .api()
        .get_all_tools()
        .into_iter()
        .find(|tool| tool.name == tool_name)
    else {
        return;
    };
    let ready_servers: Vec<String> = lock(state)
        .servers
        .iter()
        .filter(|server| server.is_available() && server.ready.is_some())
        .map(|server| server.entry.name.clone())
        .collect();
    if ready_servers.is_empty() {
        return;
    }
    let waiting: Vec<String> = if let Some(reaches) = &tool.reaches_tools {
        let reach = reaches(&input);
        match &reach {
            ReachesToolsResult::All => ready_servers,
            ReachesToolsResult::Names(_) => discovery_wait_set(
                &lock(state),
                ready_servers
                    .into_iter()
                    .filter(|name| reaches_server(&reach, name))
                    .collect(),
            ),
        }
    } else if is_resource_tool(&tool_name) {
        ready_servers
    } else {
        let owner = lock(state)
            .tool_owners
            .get(&tool_name)
            .map(|(server, _)| server.clone());
        ready_servers
            .into_iter()
            .filter(|name| Some(name) == owner.as_ref())
            .collect()
    };
    if !waiting.is_empty() {
        let signal = ctx.signal();
        wait_for_servers(state, &waiting, signal.as_ref()).await;
        if !signal.is_some_and(|signal| signal.is_cancelled())
            && tool.reaches_tools.is_some()
            && let Some(api) = local.live_api()
        {
            register_tools(&api, state);
        }
    }
}

/// `mcp_servers_change`：扩展注册/注销的服务器立即连接或断开。
///
/// 重新计算扩展注册的服务器，并按 `registered_config` 判断变化：
/// - 移除：`scope == Extension` 且新集合里没有这个名字，或配置文本不同（视为旧条目被
///   替换）；
/// - 保留：其它条目，配置文件条目永远不动；
/// - 新增：注册集合里状态中还不存在的条目。
///
/// 先隐藏被移除服务器的工具并重绘，再关闭旧连接（`await`，在锁外）；新增项只在启用时
/// 连接，连接完成后只对这些新服务器报告问题（不含 config 错误）。等待期间会话取消时，
/// 关闭刚连上的连接并返回，不做报告。
pub(super) async fn mcp_servers_change(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &McpExtensionOptions,
    ctx: Arc<dyn ExtensionContextApi>,
) {
    let signal = lock(state).session.clone();
    if signal.is_cancelled() {
        return;
    }
    let (registered, overridden_notes) = registered_servers(&local.api(), state);
    let policy = current_policy(state);
    let mut removed: Vec<McpServer> = Vec::new();
    let mut added_names: Vec<String> = Vec::new();
    {
        let mut guard = lock(state);
        guard.overridden = overridden_notes;
        let next: HashMap<String, Option<String>> = registered
            .iter()
            .map(|server| (server.entry.name.clone(), server.registered_config.clone()))
            .collect();
        let mut kept: Vec<McpServer> = Vec::new();
        // 只有扩展注册的条目参与这种比对；配置条目不在 `next` 里，但 scope 不是 Extension，
        // 所以永远被保留。
        for server in std::mem::take(&mut guard.servers) {
            let is_removed = server.entry.scope == Some(McpServerScope::Extension)
                && next.get(&server.entry.name).cloned().flatten() != server.registered_config;
            if is_removed {
                removed.push(server);
            } else {
                kept.push(server);
            }
        }
        guard.servers = kept;
        for mut server in registered {
            server.blocked_by = policy_block_reason(&policy, &server.entry);
            if !guard
                .servers
                .iter()
                .any(|existing| existing.entry.name == server.entry.name)
            {
                added_names.push(server.entry.name.clone());
                guard.servers.push(server);
            }
        }
    }
    if !removed.is_empty() {
        register_tools(&local.api(), state);
    }
    emit_change(local);
    ensure_discovery_active(local, state, ctx.as_ref());
    for server in &removed {
        if let Some(connection) = &server.connection {
            connection.close().await;
        }
    }
    let connecting: Vec<String> = {
        let guard = lock(state);
        added_names
            .into_iter()
            .filter(|name| {
                guard
                    .servers
                    .iter()
                    .find(|server| &server.entry.name == name)
                    .is_some_and(|server| server.is_available())
            })
            .collect()
    };
    if signal.is_cancelled() || connecting.is_empty() {
        return;
    }
    let starts: Vec<LocalBoxFuture<'static, ()>> = connecting
        .iter()
        .map(|name| start_connection(local, state, options, name.clone(), None))
        .collect();
    futures::future::join_all(starts).await;
    if signal.is_cancelled() {
        for name in &connecting {
            if let Some(connection) = find_server(state, name).and_then(|server| server.connection)
            {
                connection.close().await;
            }
        }
        return;
    }
    report_problems(ctx.as_ref(), state, Some(&connecting));
}

/// `session_shutdown`：中止并关闭全部连接，等待后台动作。
///
/// 取消令牌让所有 `start_is_current` 失效、`wait_for_servers` 退出；清空 `servers` 并重绘
/// （UI 立刻看不到旧状态）；然后把后台动作与所有连接关闭放进同一个 `join_all` 里轮转等待
/// （不是串行逐个 await）。最后清空动作列表。
pub(super) async fn session_shutdown(local: &Rc<LocalOnly>, state: &SharedState) {
    let closing = take_session_connections(state);
    emit_change(local);
    let actions: Vec<SharedLocal<()>> = local.background_actions.borrow().clone();
    let mut waits: Vec<LocalBoxFuture<'static, ()>> = Vec::new();
    for action in actions {
        waits.push(Box::pin(async move {
            action.await;
        }));
    }
    for connection in closing {
        waits.push(Box::pin(async move {
            connection.close().await;
        }));
    }
    futures::future::join_all(waits).await;
    // TS 的 `track` 在 promise settle 后逐项从集合里移除；本实现不逐个移除，因此在全部
    // 等待完成后统一清空，避免下一次会话看到上一会话的动作。
    local.background_actions.borrow_mut().clear();
}
