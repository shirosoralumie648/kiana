//! 构造并安装内建 MCP 扩展。
//! 注册事件、命令与工具渲染器，并启动本地连接事件桥。

use std::cell::RefCell;
use std::rc::Rc;
#[cfg(feature = "tui")]
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use kiana_ext_api::events::{ExtensionEvent, ExtensionEventKind};
#[cfg(feature = "tui")]
use kiana_ext_api::tool_types::NextToolRenderersFn;
#[cfg(feature = "tui")]
use kiana_ext_api::types::ArgumentCompletionsFn;
use kiana_ext_api::types::{
    CommandHandler, ExtensionApi, ExtensionCommandContextApi, ExtensionFactory,
    RegisterCommandOptions,
};
#[cfg(feature = "tui")]
use regex::Regex;
use tokio::sync::mpsc;

#[cfg(feature = "tui")]
use crate::builtins::mcp::tools::create_mcp_tool_renderers;

#[cfg(feature = "tui")]
use super::command::command_completions;
use super::command::handle_command;
use super::connection_auth::reconnect_signed_in;
use super::lifecycle::{
    DEFAULT_STARTUP_WAIT_MS, mcp_servers_change, no_result, on_tool_call, session_shutdown,
    session_start, standard_handler,
};
use super::prompt_updates::install_prompt_updates;
use super::prompts::register_prompts;
use super::state_helpers::{emit_change, start_is_current, take_session_connections};
use super::tool_registration::register_tools_if_ready;
use super::{
    ConnectionEvent, LocalOnly, McpExtensionOptions, SharedState, State, lock, lookup_local,
    register_local,
};

/// `^mcp__<server>__<tool>$`（中间段非贪婪）。TS: `mcp/index.ts` 的 `registerToolRenderer` 正则。
#[cfg(feature = "tui")]
static MCP_TOOL_NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("^mcp__(.+?)__(.+)$").expect("MCP tool name regex is valid"));

/// 下一个本地状态注册标识。
static NEXT_LOCAL_ID: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// 工厂
// ---------------------------------------------------------------------------

/// 安装扩展：注册 renderer、事件处理器与 `/mcp` 命令。
///
/// 这里注册的都是扩展生命周期级别的东西：一个工具渲染器（恢复的会话在服务器连接前也能
/// 渲染 MCP 调用）、六个事件处理器、`/mcp` 命令与参数补全。渲染器与命令一经注册不注销。
///
/// `ConnectionEvent` 桥任务在本地线程上消费连接回调的事件：`Tools` 只在 attempt 仍当前时
/// 注册工具，`Change` 只触发监听器重绘。`LocalOnly` 必须先 `register_local`，否则
/// `show_mcp_manager` 的 `Send` 闭包无法按 token 取回它。
fn install_mcp_extension(kiana: Arc<dyn ExtensionApi>, options: McpExtensionOptions) {
    let (sender, mut receiver) = mpsc::unbounded_channel::<ConnectionEvent>();
    let state: SharedState = Arc::new(Mutex::new(State::from_options(&options)));
    let token = NEXT_LOCAL_ID.fetch_add(1, Ordering::SeqCst);
    let stop = kiana.runtime_lifetime();
    let local = Rc::new(LocalOnly {
        announced_instructions: RefCell::default(),
        token,
        kiana: Arc::downgrade(&kiana),
        lifetime: stop.clone(),
        sender: sender.clone(),
        listeners: RefCell::new(Vec::new()),
        pending: RefCell::new(None),
        background_actions: RefCell::new(Vec::new()),
    });
    register_local(&local);
    let options = Arc::new(options);

    // 恢复的会话可能在服务器连接前就渲染 MCP 工具调用。注册一次，永不注销。
    #[cfg(feature = "tui")]
    kiana.register_tool_renderer(Arc::new(|tool_name: &str, next: &NextToolRenderersFn| {
        let fallback = MCP_TOOL_NAME_RE.captures(tool_name).map(|captures| {
            create_mcp_tool_renderers(&format!("{}/{}", &captures[1], &captures[2]))
        });
        next().or(fallback)
    }));

    let _ = kiana.on(
        ExtensionEventKind::SessionStart,
        standard_handler({
            let local = Rc::clone(&local);
            let state = Arc::clone(&state);
            let options = Arc::clone(&options);
            move |_event, ctx| {
                let local = Rc::clone(&local);
                let state = Arc::clone(&state);
                let options = Arc::clone(&options);
                async move {
                    local.announced_instructions.borrow_mut().clear();
                    session_start(&local, &state, &options, ctx).await;
                    no_result()
                }
            }
        }),
    );

    install_prompt_updates(
        Rc::clone(&local),
        Arc::clone(&state),
        options.startup_wait_ms.unwrap_or(DEFAULT_STARTUP_WAIT_MS),
    );

    let _ = kiana.on(
        ExtensionEventKind::ToolCall,
        standard_handler({
            let local = Rc::clone(&local);
            let state = Arc::clone(&state);
            move |event, ctx| {
                let local = Rc::clone(&local);
                let state = Arc::clone(&state);
                async move {
                    if let ExtensionEvent::ToolCall(call) = event {
                        on_tool_call(&local, &state, call, ctx.as_ref()).await;
                    }
                    no_result()
                }
            }
        }),
    );

    let _ = kiana.on(
        ExtensionEventKind::TurnStart,
        standard_handler({
            let local = Rc::clone(&local);
            let state = Arc::clone(&state);
            move |_event, ctx| {
                let local = Rc::clone(&local);
                let state = Arc::clone(&state);
                async move {
                    let has_tokens = !lock(&state).tokens_at_sign_in.is_empty();
                    if has_tokens {
                        reconnect_signed_in(&local, &state, ctx.as_ref()).await;
                    }
                    no_result()
                }
            }
        }),
    );

    let _ = kiana.on(
        ExtensionEventKind::McpServersChange,
        standard_handler({
            let local = Rc::clone(&local);
            let state = Arc::clone(&state);
            let options = Arc::clone(&options);
            move |_event, ctx| {
                let local = Rc::clone(&local);
                let state = Arc::clone(&state);
                let options = Arc::clone(&options);
                async move {
                    mcp_servers_change(&local, &state, &options, ctx).await;
                    no_result()
                }
            }
        }),
    );

    let _ = kiana.on(
        ExtensionEventKind::SessionShutdown,
        standard_handler({
            let local = Rc::clone(&local);
            let state = Arc::clone(&state);
            let stop = stop.clone();
            move |_event, _ctx| {
                let local = Rc::clone(&local);
                let state = Arc::clone(&state);
                let stop = stop.clone();
                async move {
                    session_shutdown(&local, &state).await;
                    stop.cancel();
                    no_result()
                }
            }
        }),
    );

    #[cfg(feature = "tui")]
    let completion_state = Arc::clone(&state);
    #[cfg(feature = "tui")]
    let get_argument_completions: ArgumentCompletionsFn = Arc::new(move |prefix: String| {
        let state = Arc::clone(&completion_state);
        Box::pin(async move { command_completions(&prefix, &state) })
    });
    let handler_state = Arc::clone(&state);
    let handler_options = Arc::clone(&options);
    let handler_token = local.token;
    let handler: CommandHandler = Arc::new(
        move |args: String, ctx: Arc<dyn ExtensionCommandContextApi>| {
            let state = Arc::clone(&handler_state);
            let options = Arc::clone(&handler_options);
            Box::pin(async move {
                let Some(local) = lookup_local(handler_token) else {
                    return;
                };
                handle_command(&local, &state, &options, args, ctx).await;
            })
        },
    );
    kiana.register_command(
        "mcp",
        RegisterCommandOptions {
            description: Some(
                "Manage MCP servers: sign in, reconnect, enable or disable, and change exposure"
                    .to_string(),
            ),
            #[cfg(feature = "tui")]
            get_argument_completions: Some(get_argument_completions),
            handler,
        },
    );

    // Connection callbacks can outlive the extension. Keep the API live while
    // the bridge runs and use weak references for the state that owns senders.
    let local = Rc::downgrade(&local);
    let state = Arc::downgrade(&state);
    tokio::task::spawn_local(async move {
        while let Some(event) = crate::builtins::receive_bridge_request(&stop, &mut receiver).await
        {
            let (Some(local), Some(state)) = (local.upgrade(), state.upgrade()) else {
                break;
            };
            match event {
                ConnectionEvent::Tools {
                    connection,
                    attempt,
                    server,
                } => {
                    if start_is_current(&state, &server, attempt) {
                        register_tools_if_ready(&kiana, &state);
                        register_prompts(&kiana, &state, &connection, local.token);
                    }
                }
                ConnectionEvent::Change => emit_change(&local),
            }
        }
        // Direct invalidation and runner drop bypass the SessionShutdown handler.
        // Stop receiving connection clones before closing the session's transports.
        drop(receiver);
        let closing = state
            .upgrade()
            .map_or_else(Vec::new, |state| take_session_connections(&state));
        drop(kiana);
        futures::future::join_all(closing.iter().map(|connection| connection.close())).await;
    });
}

/// `createMcpExtension(options = {})`。
///
/// 返回一个扩展工厂：工厂返回的 future 在被 `await` 时完成安装（注册渲染器、事件处理器与
/// `/mcp` 命令），没有失败路径；之后的工作全部由事件驱动。每次调用工厂都会克隆一份选项，
/// 每次安装还有独立的本地状态与 token。
///
/// 各字段都是注入点，缺省行为见 [`McpExtensionOptions`] 的字段文档。
pub fn create_mcp_extension(options: McpExtensionOptions) -> ExtensionFactory {
    Arc::new(move |kiana: Arc<dyn ExtensionApi>| {
        let options = options.clone();
        Box::pin(async move {
            install_mcp_extension(kiana, options);
        })
    })
}
