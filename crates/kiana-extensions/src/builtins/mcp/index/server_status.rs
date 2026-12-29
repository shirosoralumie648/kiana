//! 格式化服务器与传输状态。
//! 提供纯文本状态和服务器选择，供命令与管理器复用。

use std::sync::Arc;

use kiana_core::config::get_agent_dir;
use kiana_core::paths::resolve_path;
use kiana_ext_api::types::ExtensionCommandContextApi;
use kiana_ext_api::ui::NotifyKind;
#[cfg(any(test, feature = "tui"))]
use serde_json::Value;

use crate::builtins::mcp::approval::ProjectApprovalStatus;
#[cfg(feature = "tui")]
use crate::builtins::mcp::config::McpServerScope;
#[cfg(any(test, feature = "tui"))]
use crate::builtins::mcp::config::{McpServerEntry, config_to_value};
use crate::builtins::mcp::empty_server_message;
use crate::builtins::mcp::runtime::ServerState;

use super::server_section::exposure_of;
use super::state_helpers::find_server;
use super::text::first_line;
use super::{McpServer, SharedState, lock};

/// 列表里的短状态。`with_error` 追加失败的第一行。
///
/// `with_error` 只影响 `failed`：列表项用 `true` 直接显示原因，详情用 `false` 以免与单独的
/// `error` 文本重复。没有连接时一律是 `starting`（禁用的服务器优先显示 `disabled`）。
pub(super) fn describe_state(server: &McpServer, with_error: bool) -> String {
    if server.blocked_by.is_some()
        || server.project_approval == Some(ProjectApprovalStatus::PolicyDenied)
    {
        return "管理员策略禁止连接".into();
    }
    if server.project_approval == Some(ProjectApprovalStatus::Pending) {
        return "等待你批准".into();
    }
    if let Some(status) = server.governance_status_text() {
        return status;
    }
    if !server.is_available() {
        return "disabled".to_string();
    }
    let Some(connection) = &server.connection else {
        return "starting".to_string();
    };
    match connection.state() {
        ServerState::NeedsAuth => "needs sign-in".to_string(),
        ServerState::Failed => {
            if with_error {
                let error = connection.error().unwrap_or_else(|| "unknown error".into());
                let error = crate::builtins::mcp::diagnostic::safe_diagnostic(&server.entry, error);
                format!("failed: {}", first_line(&error))
            } else {
                "failed".to_string()
            }
        }
        ServerState::Connected => {
            let tools = connection.tools().len();
            let prompts = connection.prompts().len();
            format!(
                "connected · {tools} tool{}{}{}",
                if tools == 1 { "" } else { "s" },
                if prompts > 0 {
                    format!(" · {prompts} prompt{}", if prompts == 1 { "" } else { "s" })
                } else {
                    String::new()
                },
                if connection.has_resources() {
                    " · resources"
                } else {
                    ""
                }
            )
        }
        ServerState::Connecting => "connecting…".to_string(),
        other => other.as_str().to_string(),
    }
}

/// 需要用户先处理的服务器排前面。
///
/// 数值越小越靠前：needs-auth(0) < failed(1) < disconnected(2) < connecting/未知(3) <
/// connected(4) < disabled(5)。`servers_menu` 用它做主排序键。
#[cfg(any(test, feature = "tui"))]
pub(super) fn attention_rank(server: &McpServer) -> u8 {
    if server.project_approval == Some(ProjectApprovalStatus::Pending) {
        return 0;
    }
    if !server.is_available() {
        return 5;
    }
    match server
        .connection
        .as_ref()
        .map(|connection| connection.state())
    {
        Some(ServerState::NeedsAuth) => 0,
        Some(ServerState::Failed) => 1,
        Some(ServerState::Disconnected) => 2,
        Some(ServerState::Connected) => 4,
        _ => 3,
    }
}

/// `describeTransport(entry)`，结果随后放进 `details` 数组并用 `"\n"` 连接，因此
/// `null`/`undefined` 元素写成空串（`Array.prototype.join` 语义），其余按 `String(v)`。
///
/// `url` 键的**存在性**优先于 `command`：stdio 条目带着一个 `url` 键时也按 url 显示
/// （测试 `describe_transport_reads_a_stray_url_like_typescript` 钉住了这一行为）。
#[cfg(any(test, feature = "tui"))]
pub(super) fn describe_transport(entry: &McpServerEntry) -> String {
    if entry.scope == Some(crate::builtins::mcp::config::McpServerScope::Project) {
        return crate::builtins::mcp::diagnostic::review_transport(entry);
    }
    let config = config_to_value(&entry.config);
    if let Some(url) = config.get("url") {
        return match url {
            Value::Null => String::new(),
            other => kiana_json::js_string::js_string(Some(other)),
        };
    }
    let crate::builtins::mcp::config::McpServerConfig::Stdio(config) = &entry.config else {
        // `Http` 的序列化结果一定有 `url` 键；这里不可达。
        return String::new();
    };
    let mut parts = vec![config.command.clone()];
    if let Some(args) = &config.args {
        parts.extend(args.iter().cloned());
    }
    parts.join(" ")
}

/// `scope` 的字符串字面量。
#[cfg(feature = "tui")]
pub(super) fn scope_str(scope: McpServerScope) -> &'static str {
    match scope {
        McpServerScope::Global => "global",
        McpServerScope::Project => "project",
        McpServerScope::Local => "local",
        McpServerScope::Extension => "extension",
    }
}

/// `entry.scope ?? "config"`。
#[cfg(feature = "tui")]
pub(super) fn scope_or_config(entry: &McpServerEntry) -> &str {
    entry.scope.map(scope_str).unwrap_or("config")
}

/// `resolve(getAgentDir(), "mcp.json")`。
fn resolve_mcp_json() -> String {
    resolve_path(
        "mcp.json",
        &get_agent_dir().to_string_lossy(),
        &Default::default(),
    )
}

/// 没有服务器时的文案。
pub(super) fn no_servers_message() -> String {
    empty_server_message(&resolve_mcp_json())
}

// ---------------------------------------------------------------------------
// 纯文本状态与服务器选择
// ---------------------------------------------------------------------------

/// `/mcp` 的非 TUI 状态文本。TS: `formatStatus`。
///
/// 每台服务器一行 `<name>: <state>[, <n> tools] (<exposure>)`；`needs-auth` 提前单独成句并
/// 提示 `/mcp login <name>`，这一行不带工具数与错误。其它情况里，禁用的服务器在状态文本中
/// 显示 `disabled`（不看连接的 state），断开连接显示
/// `disconnected, reconnects on next call`。连接状态不是 `connected` 时，连接错误另起多行、
/// 每行缩进四个空格。最后追加 `config error:` 与 `overridden:` 行。
pub(super) fn format_status(state: &SharedState) -> String {
    let guard = lock(state);
    if guard.servers.is_empty() && guard.config_errors.is_empty() && guard.overridden.is_empty() {
        return no_servers_message();
    }
    let mut lines: Vec<String> = guard
        .servers
        .iter()
        .map(|server| {
            let name = &server.entry.name;
            let exposure = exposure_of(&server.entry);
            let connection = server.connection.as_ref();
            if connection.is_some_and(|connection| connection.state() == ServerState::NeedsAuth) {
                return format!("{name}: needs sign-in, run /mcp login {name} ({exposure})");
            }
            let tools = connection
                .filter(|connection| connection.state() == ServerState::Connected)
                .map(|connection| format!(", {} tools", connection.tools().len()))
                .unwrap_or_default();
            let state_text = if let Some(status) = server.governance_status_text() {
                status
            } else if !server.is_available() {
                "disabled".to_string()
            } else {
                match connection.map(|connection| connection.state()) {
                    Some(ServerState::Disconnected) => {
                        "disconnected, reconnects on next call".to_string()
                    }
                    Some(state) => state.as_str().to_string(),
                    None => "starting".to_string(),
                }
            };
            let error = match connection {
                Some(connection) if connection.state() != ServerState::Connected => connection
                    .error()
                    .map(|error| {
                        format!(
                            "\n    {}",
                            error.split('\n').collect::<Vec<_>>().join("\n    ")
                        )
                    })
                    .unwrap_or_default(),
                _ => String::new(),
            };
            format!("{name}: {state_text}{tools} ({exposure}){error}")
        })
        .collect();
    for error in &guard.config_errors {
        lines.push(format!("config error: {error}"));
    }
    for line in &guard.overridden {
        lines.push(format!("overridden: {line}"));
    }
    lines.join("\n")
}

/// 解析子命令的服务器；名称省略且有多个候选时询问。TS: `pickServer`。
///
/// 给了名字：找不到或不符合 `eligible` 时通知（用 `NotifyKind::Error`）并返回 `None`。
/// 没给名字：没有候选时通知（用 `NotifyKind::Info`）；只有一个候选直接用；恰好一个
/// `preferred` 也用；否则弹选择框，并把返回值再按候选名单过滤一次（选择框可能返回
/// 意外的字符串）。
pub(super) async fn pick_server(
    name: Option<&str>,
    ctx: &Arc<dyn ExtensionCommandContextApi>,
    state: &SharedState,
    eligible: &dyn Fn(&McpServer) -> bool,
    preferred: &dyn Fn(&McpServer) -> bool,
    none: &str,
) -> Option<String> {
    if let Some(name) = name {
        let Some(server) = find_server(state, name) else {
            ctx.ui().notify(
                &format!("No MCP server named \"{name}\"."),
                Some(NotifyKind::Error),
            );
            return None;
        };
        if !eligible(&server) {
            ctx.ui().notify(none, Some(NotifyKind::Error));
            return None;
        }
        return Some(name.to_string());
    }
    let candidates: Vec<McpServer> = lock(state)
        .servers
        .iter()
        .filter(|server| eligible(server))
        .cloned()
        .collect();
    if candidates.is_empty() {
        ctx.ui().notify(none, Some(NotifyKind::Info));
        return None;
    }
    if candidates.len() == 1 {
        return Some(candidates[0].entry.name.clone());
    }
    let preferred_candidates: Vec<&McpServer> = candidates
        .iter()
        .filter(|server| preferred(server))
        .collect();
    if preferred_candidates.len() == 1 {
        return Some(preferred_candidates[0].entry.name.clone());
    }
    let names: Vec<String> = candidates
        .iter()
        .map(|server| server.entry.name.clone())
        .collect();
    let choice = ctx.ui().select("MCP server", &names, None).await;
    choice.filter(|choice| names.iter().any(|name| name == choice))
}

/// 服务器是否用 OAuth。TS: `usesOAuth`。
pub(super) fn uses_oauth(server: &McpServer) -> bool {
    server
        .connection
        .as_ref()
        .is_some_and(|connection| connection.oauth_url().is_some())
}

/// `oauthPick` 的提示文案。
pub(super) const OAUTH_NONE: &str =
    "No enabled MCP server uses OAuth. Only HTTP servers without an Authorization header do.";

#[cfg(feature = "tui")]
pub(super) fn saved_label(entry: &McpServerEntry) -> String {
    if entry.scope == Some(McpServerScope::Extension) {
        "for this session".to_string()
    } else if entry.override_.is_some() {
        "saved to the project mcp.json".to_string()
    } else if let Some(scope) = entry.scope {
        format!("saved to the {} mcp.json", scope_str(scope))
    } else {
        "saved to mcp.json".to_string()
    }
}
