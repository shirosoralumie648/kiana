//! 构造 `/mcp` 服务器列表与详情菜单。
//! 展示工具信息并处理工具暴露模式的选择。

use std::rc::Rc;
use std::sync::Arc;

use kiana_core::locale_compare;
use kiana_tui::components::select_list::SelectItem;

use super::super::approval::ProjectApprovalStatus;
use super::super::config::{McpExposure, McpServerEntry, McpServerScope, get_mcp_tool_exposure};
use super::super::runtime::ServerState;
use super::super::ui::{McpMenu, McpMenuBuilder, McpUi};

use super::server_actions::set_exposure;
use super::server_section::{exposure_of, is_enabled_entry};
use super::server_status::{
    attention_rank, describe_state, describe_transport, no_servers_message, scope_or_config,
    scope_str,
};
use super::text::first_line;
use super::{LocalOnly, McpExtensionOptions, McpServer, SharedState, State, lock};

// ---------------------------------------------------------------------------
// 管理器（`/mcp` 的 TUI）
// ---------------------------------------------------------------------------

/// notices：配置错误与被覆盖的注册。TS: `notices`。
fn notices(guard: &State) -> Vec<String> {
    let mut lines: Vec<String> = guard
        .config_errors
        .iter()
        .map(|error| format!("config: {error}"))
        .collect();
    lines.extend(
        guard
            .overridden
            .iter()
            .map(|line| format!("overridden: {line}")),
    );
    lines
}

/// `entry.scope ?? entry.source`。
fn scope_or_source(entry: &McpServerEntry) -> &str {
    entry.scope.map(scope_str).unwrap_or(entry.source.as_str())
}

/// exposure 的说明（`hidden` 在管理器里显示为 unreachable）。
fn exposure_description(exposure: McpExposure) -> &'static str {
    match exposure {
        McpExposure::Codemode => "called from codemode scripts, which find them with searchTools()",
        McpExposure::Deferred => {
            "not declared until tool_search loads them, then called directly; no codemode needed"
        }
        McpExposure::Direct => "declared to the model like built-in tools",
        McpExposure::Hidden => "unreachable",
    }
}

/// 服务器列表菜单。TS: `serversMenu`。
///
/// 排序：先按 `attention_rank` 升序（需要用户处理的在前），同档再按 `locale_compare`。
/// 每项描述是 `状态 · exposure · 来源`；条目有项目覆盖时来源固定写 `global, project override`。
pub(super) fn servers_menu(state: &SharedState) -> McpMenu {
    let guard = lock(state);
    let notices = notices(&guard);
    let mut servers: Vec<&McpServer> = guard.servers.iter().collect();
    servers.sort_by(|left, right| {
        attention_rank(left)
            .cmp(&attention_rank(right))
            .then_with(|| locale_compare(&left.entry.name, &right.entry.name))
    });
    let items: Vec<SelectItem> = servers
        .iter()
        .map(|server| {
            let source = if server.entry.override_.is_some() {
                "global, project override".to_string()
            } else {
                scope_or_source(&server.entry).to_string()
            };
            SelectItem::with_label(server.entry.name.clone(), server.entry.name.clone())
                .with_description(format!(
                    "{} · {} · {source}",
                    describe_state(server, true),
                    exposure_of(&server.entry)
                ))
        })
        .collect();
    McpMenu {
        title: "MCP servers".to_string(),
        details: None,
        error: if notices.is_empty() {
            None
        } else {
            Some(notices.join("\n"))
        },
        items,
        empty: Some(no_servers_message()),
        selected: None,
        confirm_label: "manage".to_string(),
        cancel_label: "close".to_string(),
    }
}

/// 单个服务器的菜单。TS: `serverMenu`。
///
/// 条目按状态生成：禁用时只给启用项（可覆盖的全局服务器还多一个“在项目中启用”）；启用时
/// 按状态给登录、工具列表、重连、登出、exposure 与禁用项。详情里的 `State:` 用
/// `with_error = false`；服务器消息与连接错误拼接成的 `error`，已连接时不显示
/// （可能是过期信息）。
pub(super) fn server_menu(state: &SharedState, name: &str) -> McpMenu {
    let guard = lock(state);
    let Some(server) = guard
        .servers
        .iter()
        .find(|server| server.entry.name == name)
    else {
        return McpMenu {
            title: name.to_string(),
            items: Vec::new(),
            empty: Some("This server is no longer configured.".to_string()),
            confirm_label: String::new(),
            cancel_label: "back".to_string(),
            ..McpMenu::default()
        };
    };
    let entry = &server.entry;
    let saved = if entry.scope == Some(McpServerScope::Extension) {
        "for this session".to_string()
    } else if entry.override_.is_some() {
        "saved to the project mcp.json".to_string()
    } else if let Some(scope) = entry.scope {
        format!("saved to the {} mcp.json", scope_str(scope))
    } else {
        "saved to mcp.json".to_string()
    };
    let in_project = entry.scope == Some(McpServerScope::Global)
        && entry.override_.is_none()
        && guard.project_config.is_some();
    let in_project_saved = "saved to the project mcp.json";
    let state_value = server
        .connection
        .as_ref()
        .map(|connection| connection.state());
    let mut items: Vec<SelectItem> = Vec::new();
    if server.blocked_by.is_none()
        && server.project_approval == Some(ProjectApprovalStatus::Pending)
    {
        items.push(
            SelectItem::with_label("approve", "Approve")
                .with_description("saved to local settings"),
        );
    } else if server.governance_status_text().is_some() {
        // Rejection or policy restrictions leave no connection actions available.
    } else if !is_enabled_entry(entry) {
        items.push(SelectItem::with_label("enable", "Enable").with_description(saved.clone()));
        if in_project {
            items.push(
                SelectItem::with_label("enable-project", "Enable in this project")
                    .with_description(in_project_saved),
            );
        }
    } else {
        if state_value == Some(ServerState::NeedsAuth) {
            items.push(
                SelectItem::with_label("signin", "Sign in").with_description("opens the browser"),
            );
        }
        if state_value == Some(ServerState::Connected)
            && let Some(connection) = &server.connection
        {
            items.push(
                SelectItem::with_label("tools", "Tools")
                    .with_description(format!("{} offered", connection.tools().len())),
            );
        }
        if matches!(
            state_value,
            Some(ServerState::Failed)
                | Some(ServerState::Disconnected)
                | Some(ServerState::Connected)
                | Some(ServerState::NeedsAuth)
        ) {
            items.push(SelectItem::with_label("reconnect", "Reconnect"));
        }
        if state_value == Some(ServerState::Connected)
            && server
                .connection
                .as_ref()
                .is_some_and(|connection| connection.oauth_url().is_some())
        {
            items.push(
                SelectItem::with_label("signout", "Sign out")
                    .with_description("deletes the stored credentials"),
            );
        }
        items.push(
            SelectItem::with_label("exposure", "Exposure")
                .with_description(exposure_of(entry).as_str()),
        );
        items.push(SelectItem::with_label("disable", "Disable").with_description(saved.clone()));
        if in_project {
            items.push(
                SelectItem::with_label("disable-project", "Disable in this project")
                    .with_description(in_project_saved),
            );
        }
    }
    let mut details = vec![describe_transport(entry)];
    details.push(format!("{}: {}", scope_or_config(entry), entry.source));
    if let Some(override_) = &entry.override_ {
        details.push(format!("project override: {override_}"));
    }
    details.push(format!("State: {}", describe_state(server, false)));
    let connection_error = match &server.connection {
        Some(connection) if connection.state() != ServerState::Connected => connection.error(),
        _ => None,
    };
    let error = [server.message.clone(), connection_error]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
    let selected = items.first().map(|item| item.value.clone());
    McpMenu {
        title: format!("MCP server {name}"),
        details: Some(details.join("\n")),
        error: if error.is_empty() { None } else { Some(error) },
        items,
        empty: None,
        selected,
        confirm_label: "select".to_string(),
        cancel_label: "back".to_string(),
    }
}

/// `Tools of <server>`。TS: `showTools`。
///
/// 详情显示服务器默认 exposure；配置里有 `toolExposure` 覆盖时额外提示一行。单个工具若
/// 与默认 exposure 不同，描述前会加 `[exposure]` 前缀。
pub(super) async fn show_tools(ui: &dyn McpUi, state: &SharedState, name: &str) {
    let builder: McpMenuBuilder = {
        let state = Arc::clone(state);
        let name = name.to_string();
        Rc::new(move || {
            let guard = lock(&state);
            let Some(server) = guard
                .servers
                .iter()
                .find(|server| server.entry.name == name)
            else {
                return McpMenu {
                    title: name.clone(),
                    items: Vec::new(),
                    empty: Some("This server is no longer configured.".to_string()),
                    confirm_label: "back".to_string(),
                    cancel_label: "back".to_string(),
                    ..McpMenu::default()
                };
            };
            let exposure = exposure_of(&server.entry);
            let overridden = server
                .entry
                .config
                .base()
                .tool_exposure
                .as_ref()
                .is_some_and(|overrides| !overrides.is_empty());
            let details = format!(
                "Exposure {exposure}: {}{}",
                exposure_description(exposure),
                if overridden {
                    "\nSome tools override it with toolExposure."
                } else {
                    ""
                }
            );
            let items = server
                .connection
                .as_ref()
                .map(|connection| connection.tools())
                .unwrap_or_default()
                .into_iter()
                .map(|tool| {
                    let tool_exposure = get_mcp_tool_exposure(&server.entry.config, &tool.name);
                    let description =
                        first_line(tool.description.as_deref().unwrap_or("")).to_string();
                    let description = if tool_exposure == exposure {
                        description
                    } else {
                        format!("[{tool_exposure}] {description}")
                    };
                    SelectItem::with_label(tool.name.clone(), tool.name.clone())
                        .with_description(description)
                })
                .collect();
            McpMenu {
                title: format!("Tools of {name}"),
                details: Some(details),
                items,
                empty: Some("The server offers no tools.".to_string()),
                confirm_label: "back".to_string(),
                cancel_label: "back".to_string(),
                ..McpMenu::default()
            }
        })
    };
    let _ = ui.menu(builder, None).await;
}

/// 选择 exposure。TS: `chooseExposure`。
///
/// 选项顺序固定为 `codemode`、`deferred`、`direct`（不含 `hidden`），当前项带 `✓ ` 前缀。
/// 用户取消或选择了当前值时不写配置（返回 `None`）。
pub(super) async fn choose_exposure(
    ui: &dyn McpUi,
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &McpExtensionOptions,
    name: &str,
) -> Option<String> {
    let (current, details) = {
        let guard = lock(state);
        let server = guard
            .servers
            .iter()
            .find(|server| server.entry.name == name)?;
        let entry = &server.entry;
        let details = if entry.scope == Some(McpServerScope::Extension) {
            format!(
                "Applies to this session; the server is registered by {}.",
                entry.source
            )
        } else {
            format!(
                "Saved to {}.",
                entry.override_.as_deref().unwrap_or(entry.source.as_str())
            )
        };
        (exposure_of(entry), details)
    };
    let builder: McpMenuBuilder = {
        let details = details.clone();
        let title = format!("Exposure of {name}");
        Rc::new(move || {
            let items: Vec<SelectItem> = [
                McpExposure::Codemode,
                McpExposure::Deferred,
                McpExposure::Direct,
            ]
            .into_iter()
            .map(|exposure| {
                let label = format!(
                    "{}{}",
                    if exposure == current { "✓ " } else { "  " },
                    exposure.as_str()
                );
                SelectItem::with_label(exposure.as_str(), label)
                    .with_description(exposure_description(exposure))
            })
            .collect();
            McpMenu {
                title: title.clone(),
                details: Some(details.clone()),
                items,
                selected: Some(current.as_str().to_string()),
                confirm_label: "save".to_string(),
                cancel_label: "back".to_string(),
                ..McpMenu::default()
            }
        })
    };
    let choice = ui.menu(builder, None).await;
    let choice = choice?;
    if choice == current.as_str() {
        return None;
    }
    let exposure = McpExposure::parse(&choice)?;
    set_exposure(local, state, options, name, exposure)
}
