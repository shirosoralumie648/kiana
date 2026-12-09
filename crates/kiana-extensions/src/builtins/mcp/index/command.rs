//! 处理 `/mcp` 的参数补全与子命令分派。
//! 根据交互模式展示服务器状态或打开管理器。

use std::rc::Rc;
use std::sync::Arc;

use kiana_ext_api::types::ExtensionCommandContextApi;
#[cfg(feature = "tui")]
use kiana_ext_api::types::ExtensionMode;
use kiana_ext_api::ui::NotifyKind;
#[cfg(feature = "tui")]
use kiana_tui::autocomplete::AutocompleteItem;

use crate::builtins::mcp::runtime::ServerState;

#[cfg(feature = "tui")]
use super::lock;
use super::login_ui::login_command;
#[cfg(feature = "tui")]
use super::manager::show_manager;
use super::server_actions::{reconnect, sign_out};
use super::server_status::{OAUTH_NONE, describe_state, format_status, pick_server, uses_oauth};
use super::state_helpers::find_server;
use super::text::js_split_whitespace;
#[cfg(feature = "tui")]
use super::text::js_trim_start;
use super::tool_registration::ensure_discovery_active;
use super::{LocalOnly, McpExtensionOptions, McpServer, SharedState};

/// `/mcp` 的用法提示。TS: `MCP_USAGE`。
const MCP_USAGE: &str =
    "Usage: /mcp, /mcp login [server], /mcp logout [server], /mcp reconnect [server]";

// ---------------------------------------------------------------------------
// `/mcp` 命令
// ---------------------------------------------------------------------------

/// 参数补全。TS: `getArgumentCompletions`。
///
/// 复刻 TS 的 `trimStart().split(/\s+/)`（保留首尾空串）：只去掉前导空白，因此 `login `
/// 的尾随空格会产生一个空的服务器词，正好进入服务器名补全分支。超过两个词时不补全。
/// 第二个词还不存在时补全动作名；否则只在 `login`/`logout`/`reconnect` 下补全服务器名
/// （前两者用 OAuth 服务器，`reconnect` 用已有连接的服务器），并按已输入前缀过滤。没有
/// 匹配项时返回 `None` 而不是空列表。
#[cfg(feature = "tui")]
pub(super) fn command_completions(
    prefix: &str,
    state: &SharedState,
) -> Option<Vec<AutocompleteItem>> {
    let trimmed = js_trim_start(prefix);
    let parts = js_split_whitespace(trimmed);
    let action = parts.first().copied().unwrap_or("");
    let server = parts.get(1).copied();
    let rest = parts.len().saturating_sub(2);
    if rest > 0 {
        return None;
    }
    let Some(server) = server else {
        let items: Vec<AutocompleteItem> = ["login", "logout", "reconnect"]
            .into_iter()
            .filter(|item| item.starts_with(action))
            .map(|item| AutocompleteItem::new(format!("{item} "), item))
            .collect();
        return Some(items);
    };
    if action != "login" && action != "logout" && action != "reconnect" {
        return None;
    }
    let guard = lock(state);
    let items: Vec<AutocompleteItem> = guard
        .servers
        .iter()
        .filter(|candidate| {
            if action == "reconnect" {
                candidate.connection.is_some()
            } else {
                uses_oauth(candidate)
            }
        })
        .filter(|candidate| candidate.entry.name.starts_with(server))
        .map(|candidate| {
            AutocompleteItem::new(
                format!("{action} {}", candidate.entry.name),
                candidate.entry.name.clone(),
            )
            .with_description(describe_state(candidate, true))
        })
        .collect();
    if items.is_empty() { None } else { Some(items) }
}

/// `/mcp` 的 handler。TS: `registerCommand("mcp", …)` 的 handler。
///
/// 无参数：TUI 打开管理器；非 TUI 先等 `pending`（启动连接），再打印 `format_status`。
/// 有参数：多余参数打印用法；否则先等 `pending`，再分派 `login`/`logout`/`reconnect`
/// （未知动作打印用法）。`logout` 的错误用 error 通知表达：`CommandHandler` 没有错误通道。
pub(super) async fn handle_command(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &Arc<McpExtensionOptions>,
    args: String,
    ctx: Arc<dyn ExtensionCommandContextApi>,
) {
    let trimmed = kiana_json::js_string::js_trim(&args);
    let parts: Vec<&str> = js_split_whitespace(trimmed)
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
    let action = parts.first().copied();
    let name = parts.get(1).copied();
    let extra = parts.len().saturating_sub(2);
    let Some(action) = action else {
        #[cfg(feature = "tui")]
        if ctx.mode() == ExtensionMode::Tui {
            show_manager(Arc::clone(&ctx), local, state, options).await;
            return;
        }
        let pending = local.pending.borrow().clone();
        if let Some(pending) = pending {
            pending.await;
        }
        ctx.ui()
            .notify(&format_status(state), Some(NotifyKind::Info));
        return;
    };
    if extra > 0 {
        ctx.ui().notify(MCP_USAGE, Some(NotifyKind::Warning));
        return;
    }
    // 与 TS 相同：执行子命令前先等启动连接（`pick_server` 判断 OAuth 时依赖连接信息）。
    let pending = local.pending.borrow().clone();
    if let Some(pending) = pending {
        pending.await;
    }
    match action {
        "login" => {
            let eligible = |server: &McpServer| uses_oauth(server);
            let preferred = |server: &McpServer| {
                server
                    .connection
                    .as_ref()
                    .is_some_and(|connection| connection.state() == ServerState::NeedsAuth)
            };
            if let Some(name) =
                pick_server(name, &ctx, state, &eligible, &preferred, OAUTH_NONE).await
            {
                login_command(ctx, local, state, options, &name).await;
            }
        }
        "logout" => {
            let eligible = |server: &McpServer| uses_oauth(server);
            let preferred = |server: &McpServer| {
                server
                    .connection
                    .as_ref()
                    .is_some_and(|connection| connection.state() == ServerState::NeedsAuth)
            };
            if let Some(name) =
                pick_server(name, &ctx, state, &eligible, &preferred, OAUTH_NONE).await
            {
                let removed = match sign_out(state, &name).await {
                    Ok(removed) => removed,
                    Err(message) => {
                        ctx.ui().notify(&message, Some(NotifyKind::Error));
                        return;
                    }
                };
                let message = if removed {
                    format!("Signed out of MCP server \"{name}\".")
                } else {
                    format!("No stored credentials for MCP server \"{name}\".")
                };
                ctx.ui().notify(&message, Some(NotifyKind::Info));
            }
        }
        "reconnect" => {
            let eligible = |server: &McpServer| server.connection.is_some();
            let preferred = |server: &McpServer| {
                matches!(
                    server
                        .connection
                        .as_ref()
                        .map(|connection| connection.state()),
                    Some(ServerState::Failed) | Some(ServerState::Disconnected)
                )
            };
            if let Some(name) = pick_server(
                name,
                &ctx,
                state,
                &eligible,
                &preferred,
                "No enabled MCP server to reconnect.",
            )
            .await
            {
                let failure = reconnect(local, state, &name).await;
                if let Some(failure) = failure {
                    ctx.ui().notify(&failure, Some(NotifyKind::Error));
                } else {
                    ensure_discovery_active(local, state, ctx.as_ref());
                    let state_text = find_server(state, &name)
                        .as_ref()
                        .map(|server| describe_state(server, true))
                        .unwrap_or_default();
                    ctx.ui().notify(
                        &format!("Reconnected to MCP server \"{name}\" ({state_text})."),
                        Some(NotifyKind::Info),
                    );
                }
            }
        }
        _ => ctx.ui().notify(MCP_USAGE, Some(NotifyKind::Warning)),
    }
}
