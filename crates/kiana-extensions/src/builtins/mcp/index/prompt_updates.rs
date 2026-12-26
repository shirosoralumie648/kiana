//! 在远端 MCP 服务器连接、instructions 或工具变化时生成追加提示。

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use indexmap::indexmap;
use kiana_ai::types::UserContent;
use kiana_core::mcp_servers::mcp_namespace;
use kiana_ext_api::events::{
    BeforeAgentStartEventResult, ExtensionEventKind, ExtensionEventResult,
};
use kiana_ext_api::types::CustomMessagePayload;
use kiana_json::js_trim;
use kiana_mcp::Tool;

use crate::builtins::mcp::config::{McpExposure, get_mcp_tool_exposure};
use crate::builtins::mcp::filter::McpToolFilter;
use crate::builtins::mcp::metadata::sanitize_mcp_text;
use crate::builtins::mcp::runtime::{McpServerConnection, ServerState};
use crate::builtins::mcp::tools::create_mcp_tool_name;

use super::connection::wait_for_direct_servers;
use super::lifecycle::standard_handler;
use super::prompts::escape_mcp_prompt_text;
use super::server_section::{
    MCP_SERVERS_SECTION, ServerToolSummary, render_servers_section_with_tools,
};
use super::text::{first_line, truncate_text, utf16_len};
use super::tool_catalog::tool_order;
use super::tool_registration::sort_registered_mcp_declarations;
use super::{LocalOnly, McpServer, McpServerConnectionInfo, McpServerListing, SharedState, lock};

const MAX_INSTRUCTION_UPDATE_CHARS: usize = 8192;
const MAX_INSTRUCTION_BODY_CHARS: i64 = 4096;
const MAX_STATUS_ERROR_CHARS: i64 = 300;
const INSTRUCTIONS_INTRO: &str = "Updated MCP server instructions supplied by the named servers:";
const STATUS_INTRO: &str = "Updated MCP server status:";

pub(super) fn install_prompt_updates(
    local: Rc<LocalOnly>,
    state: SharedState,
    startup_wait_ms: u64,
) {
    let kiana = local.api();
    let _ = kiana.on(
        ExtensionEventKind::BeforeAgentStart,
        standard_handler(move |_, ctx| {
            let local = Rc::clone(&local);
            let state = Arc::clone(&state);
            async move {
                let timed_out =
                    wait_for_direct_servers(&local, &state, ctx.as_ref(), startup_wait_ms).await;
                let Some(api) = local.live_api() else {
                    return Ok(None);
                };
                sort_registered_mcp_declarations(&api, &state);
                let PromptSnapshot {
                    listings,
                    instructions,
                    tools,
                    statuses,
                } = prompt_snapshot(&state);
                let instruction_message = instruction_update(
                    &mut local.announced_instructions.borrow_mut(),
                    &listings,
                    instructions,
                );
                let status_message = status_update(
                    &mut local.announced_servers.borrow_mut(),
                    &statuses,
                    timed_out,
                );
                let message = combine_updates(instruction_message, status_message);
                Ok(Some(ExtensionEventResult::BeforeAgentStart(
                    BeforeAgentStartEventResult {
                        message,
                        system_prompt_sections: Some(indexmap! {
                            MCP_SERVERS_SECTION.to_string() => render_servers_section_with_tools(&listings, &tools),
                        }),
                        ..Default::default()
                    },
                )))
            }
        }),
    );
}

type Instructions = Vec<(String, Option<String>)>;
type AnnouncedServers = Option<HashMap<String, ServerStatusSnapshot>>;

/// 首次 prompt 与后续 prompt 对比用的服务器状态快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ServerStatusSnapshot {
    name: String,
    namespace: String,
    connected: bool,
    state: String,
    error: Option<String>,
    tools: Vec<ServerToolSummary>,
}

struct PromptSnapshot {
    listings: Vec<McpServerListing>,
    instructions: Instructions,
    tools: HashMap<String, Vec<ServerToolSummary>>,
    statuses: Vec<ServerStatusSnapshot>,
}

fn prompt_snapshot(state: &SharedState) -> PromptSnapshot {
    let state = lock(state);
    let registered_names: HashMap<(String, String), String> = state
        .registered_tools
        .iter()
        .map(|(name, registered)| {
            (
                (
                    registered.catalog.server.clone(),
                    registered.catalog.tool.name.clone(),
                ),
                name.clone(),
            )
        })
        .collect();
    let mut listings = Vec::new();
    let mut instructions = Vec::new();
    let mut tools = HashMap::new();
    let mut statuses = Vec::new();
    for server in state.servers.iter().filter(|server| server.is_available()) {
        let connection = server.connection.as_ref();
        let connection_state = connection.map(|connection| connection.state());
        let state_name = connection_state
            .map(|state| state.as_str().to_owned())
            .unwrap_or_else(|| "connecting".to_owned());
        let connected = connection_state == Some(ServerState::Connected);
        let connection_instructions = connection.and_then(|connection| connection.instructions());
        listings.push(McpServerListing {
            entry: server.entry.clone(),
            connection: connection_instructions.clone().map(|instructions| {
                McpServerConnectionInfo {
                    instructions: Some(instructions),
                }
            }),
        });
        // 不论 exposure，也不论连接状态是否刚切换：只要服务器给过 instructions 或已连上，
        // 就进入对比；已连上但没有 instructions 时才会发出“清空”更新。
        if connected || connection_instructions.is_some() {
            instructions.push((server.entry.name.clone(), connection_instructions));
        }
        let (indirect_tools, all_tools) =
            collect_prompt_tools(server, connection, &registered_names);
        tools.insert(server.entry.name.clone(), indirect_tools);
        statuses.push(ServerStatusSnapshot {
            name: server.entry.name.clone(),
            namespace: mcp_namespace(&server.entry.name),
            connected,
            state: state_name,
            error: connection
                .and_then(|connection| connection.error())
                .map(|error| prompt_line(&error)),
            tools: all_tools,
        });
    }
    PromptSnapshot {
        listings,
        instructions,
        tools,
        statuses,
    }
}

fn prompt_line(text: &str) -> String {
    let sanitized = sanitize_mcp_text(text);
    js_trim(first_line(&sanitized)).to_string()
}

fn tool_summary(tool: &Tool) -> String {
    let raw = tool
        .description
        .as_deref()
        .filter(|text| !js_trim(text).is_empty())
        .or_else(|| {
            tool.title
                .as_deref()
                .filter(|text| !js_trim(text).is_empty())
        })
        .or_else(|| {
            tool.annotations
                .as_ref()
                .and_then(|annotations| annotations.title.as_deref())
                .filter(|text| !js_trim(text).is_empty())
        })
        .unwrap_or("");
    prompt_line(raw)
}

fn collect_prompt_tools(
    server: &McpServer,
    connection: Option<&Arc<McpServerConnection>>,
    registered_names: &HashMap<(String, String), String>,
) -> (Vec<ServerToolSummary>, Vec<ServerToolSummary>) {
    let Some(connection) = connection else {
        return (Vec::new(), Vec::new());
    };
    // 断开后 runtime 会保留最后一次工具快照；未连上时这些工具不可用，不能列给模型。
    if connection.state() != ServerState::Connected {
        return (Vec::new(), Vec::new());
    }
    let filter = McpToolFilter::from_config(&server.entry.config);
    let mut seen = HashSet::new();
    let mut entries: Vec<(String, ServerToolSummary, bool)> = Vec::new();
    for tool in connection.tools() {
        if !filter.is_enabled(&tool.name) || !seen.insert(tool.name.clone()) {
            continue;
        }
        let exposure = get_mcp_tool_exposure(&server.entry.config, &tool.name);
        if exposure == McpExposure::Hidden {
            continue;
        }
        let name = registered_names
            .get(&(server.entry.name.clone(), tool.name.clone()))
            .cloned()
            .unwrap_or_else(|| create_mcp_tool_name(&server.entry.name, &tool.name, |_| false));
        let summary = tool_summary(&tool);
        let indirect = matches!(exposure, McpExposure::Codemode | McpExposure::Deferred);
        entries.push((tool.name, ServerToolSummary { name, summary }, indirect));
    }
    entries.sort_by_cached_key(|(raw, _, _)| tool_order(&server.entry.name, raw));
    let mut indirect = Vec::new();
    let mut all = Vec::new();
    for (_, summary, is_indirect) in entries {
        if is_indirect {
            indirect.push(summary.clone());
        }
        all.push(summary);
    }
    (indirect, all)
}

fn instruction_update(
    announced: &mut HashMap<String, String>,
    listings: &[McpServerListing],
    mut instructions: Instructions,
) -> Option<CustomMessagePayload> {
    let available: HashSet<_> = listings.iter().map(|server| &server.entry.name).collect();
    announced.retain(|server, _| available.contains(server));
    instructions.sort_by_cached_key(|(server, _)| (mcp_namespace(server), server.clone()));

    let mut content = INSTRUCTIONS_INTRO.to_owned();
    let mut cost = utf16_len(&content);
    for (server, instruction) in instructions {
        let instruction = instruction.filter(|text| !text.trim().is_empty());
        if announced.get(&server) == instruction.as_ref() {
            continue;
        }
        let namespace = escape_mcp_prompt_text(&mcp_namespace(&server));
        let text = match instruction.as_deref() {
            Some(text) => truncate_text(&escape_mcp_prompt_text(text), MAX_INSTRUCTION_BODY_CHARS),
            None => "Instructions cleared by the server.".to_owned(),
        };
        let entry = format!(
            "\n<mcp_server_instructions server=\"{namespace}\">{text}</mcp_server_instructions>"
        );
        let entry_cost = utf16_len(&entry);
        if cost + entry_cost > MAX_INSTRUCTION_UPDATE_CHARS {
            continue;
        }
        content.push_str(&entry);
        cost += entry_cost;
        if let Some(instruction) = instruction {
            announced.insert(server, instruction);
        } else {
            announced.remove(&server);
        }
    }
    (content.len() > INSTRUCTIONS_INTRO.len()).then(|| CustomMessagePayload {
        custom_type: "mcp-instructions".to_owned(),
        content: UserContent::Text(content),
        display: false,
        details: None,
    })
}

/// 比较服务器状态快照，生成追加给模型的状态提示。
///
/// 首次 prompt 只说明等待超时后仍未连上的服务器，以及已失败/待登录的服务器；之后的 prompt
/// 报告新连上、断开、状态变化、工具列表变化和不再可用的服务器。返回值更新 `announced`，
/// 因此同一变化只通知一次。
fn status_update(
    announced: &mut AnnouncedServers,
    statuses: &[ServerStatusSnapshot],
    timed_out: bool,
) -> Option<String> {
    let mut lines = Vec::new();
    if announced.is_none() {
        for status in statuses {
            if !status.connected && (timed_out || !is_connecting(status)) {
                lines.push(not_connected_line(status));
            }
        }
        *announced = Some(
            statuses
                .iter()
                .map(|status| (status.name.clone(), status.clone()))
                .collect(),
        );
        return status_message(lines);
    }
    let previous = announced.as_mut().expect("announced statuses initialized");

    let mut next = HashMap::new();
    for status in statuses {
        next.insert(status.name.clone(), status.clone());
        match previous.get(&status.name) {
            None => {
                if status.connected {
                    lines.push(format!(
                        "- MCP server {} is now connected.",
                        escape_mcp_prompt_text(&status.namespace)
                    ));
                } else {
                    lines.push(not_connected_line(status));
                }
            }
            Some(old) => {
                if !old.connected && status.connected {
                    lines.push(format!(
                        "- MCP server {} is now connected.",
                        escape_mcp_prompt_text(&status.namespace)
                    ));
                } else if old.connected && !status.connected {
                    lines.push(format!(
                        "- MCP server {} disconnected (state: {}). Its tools are no longer available.",
                        escape_mcp_prompt_text(&status.namespace),
                        escape_mcp_prompt_text(&status.state)
                    ));
                } else if !old.connected && !status.connected && old.state != status.state {
                    lines.push(not_connected_line(status));
                } else if status.connected && old.connected && old.tools != status.tools {
                    lines.push(tools_changed_line(status, old));
                }
            }
        }
    }
    for (name, old) in previous.iter() {
        if !next.contains_key(name) {
            lines.push(format!(
                "- MCP server {} is no longer available.",
                escape_mcp_prompt_text(&old.namespace)
            ));
        }
    }
    *announced = Some(next);
    status_message(lines)
}

fn is_connecting(status: &ServerStatusSnapshot) -> bool {
    status.state == "connecting"
}

fn not_connected_line(status: &ServerStatusSnapshot) -> String {
    let namespace = escape_mcp_prompt_text(&status.namespace);
    let state = escape_mcp_prompt_text(&status.state);
    let mut line = format!("- MCP server {namespace} is not connected yet (state: {state})");
    if let Some(error) = status.error.as_deref().filter(|error| !error.is_empty()) {
        let error = truncate_text(&escape_mcp_prompt_text(error), MAX_STATUS_ERROR_CHARS);
        line.push_str(&format!(": {error}"));
    }
    line.push_str(". Its tools are unavailable until it connects.");
    line
}

fn tools_changed_line(current: &ServerStatusSnapshot, previous: &ServerStatusSnapshot) -> String {
    let namespace = escape_mcp_prompt_text(&current.namespace);
    let previous_tools: HashMap<&str, &str> = previous
        .tools
        .iter()
        .map(|tool| (tool.name.as_str(), tool.summary.as_str()))
        .collect();
    let current_tools: HashMap<&str, &str> = current
        .tools
        .iter()
        .map(|tool| (tool.name.as_str(), tool.summary.as_str()))
        .collect();
    let mut added: Vec<&str> = current
        .tools
        .iter()
        .filter(|tool| !previous_tools.contains_key(tool.name.as_str()))
        .map(|tool| tool.name.as_str())
        .collect();
    let mut removed: Vec<&str> = previous
        .tools
        .iter()
        .filter(|tool| !current_tools.contains_key(tool.name.as_str()))
        .map(|tool| tool.name.as_str())
        .collect();
    added.sort_unstable();
    removed.sort_unstable();
    let mut changes = Vec::new();
    if !added.is_empty() {
        let names = added
            .iter()
            .map(|name| escape_mcp_prompt_text(name))
            .collect::<Vec<_>>()
            .join(", ");
        changes.push(format!("added {names}"));
    }
    if !removed.is_empty() {
        let names = removed
            .iter()
            .map(|name| escape_mcp_prompt_text(name))
            .collect::<Vec<_>>()
            .join(", ");
        changes.push(format!("removed {names}"));
    }
    if changes.is_empty() {
        changes.push("tool descriptions changed".to_owned());
    }
    format!(
        "- MCP server {namespace} tools changed: {}.",
        changes.join("; ")
    )
}

fn status_message(lines: Vec<String>) -> Option<String> {
    if lines.is_empty() {
        return None;
    }
    let mut content = STATUS_INTRO.to_owned();
    let mut cost = utf16_len(&content);
    for line in lines {
        let line = truncate_text(&line, MAX_INSTRUCTION_UPDATE_CHARS as i64);
        let line_cost = 1 + utf16_len(&line);
        if cost + line_cost > MAX_INSTRUCTION_UPDATE_CHARS {
            break;
        }
        content.push('\n');
        content.push_str(&line);
        cost += line_cost;
    }
    (content.len() > STATUS_INTRO.len()).then_some(content)
}

fn combine_updates(
    instructions: Option<CustomMessagePayload>,
    status: Option<String>,
) -> Option<CustomMessagePayload> {
    match (instructions, status) {
        (None, None) => None,
        (Some(message), None) => Some(message),
        (None, Some(status)) => Some(CustomMessagePayload {
            custom_type: "mcp-status".to_owned(),
            content: UserContent::Text(status),
            display: false,
            details: None,
        }),
        (Some(mut message), Some(status)) => {
            let used = match &message.content {
                UserContent::Text(text) => utf16_len(text),
                UserContent::Blocks(_) => 0,
            };
            let room = MAX_INSTRUCTION_UPDATE_CHARS.saturating_sub(used + 2);
            let status = if room > 1 {
                truncate_text(&status, room as i64)
            } else {
                String::new()
            };
            if !status.is_empty() {
                if let UserContent::Text(text) = &mut message.content {
                    text.push_str("\n\n");
                    text.push_str(&status);
                }
            }
            Some(message)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::mcp::config::McpServerEntry;
    use serde_json::json;

    fn listing(name: &str) -> McpServerListing {
        McpServerListing {
            entry: McpServerEntry {
                name: name.to_owned(),
                config: kiana_core::mcp_servers::validate_mcp_server_config(
                    name,
                    &json!({"command": "mock"}),
                )
                .unwrap(),
                source: "test".to_owned(),
                scope: None,
                override_: None,
            },
            connection: None,
        }
    }

    fn status(name: &str, connected: bool, state: &str, tools: &[&str]) -> ServerStatusSnapshot {
        ServerStatusSnapshot {
            name: name.to_owned(),
            namespace: mcp_namespace(name),
            connected,
            state: state.to_owned(),
            error: None,
            tools: tools
                .iter()
                .map(|name| ServerToolSummary {
                    name: (*name).to_owned(),
                    summary: String::new(),
                })
                .collect(),
        }
    }

    #[test]
    fn only_changed_instructions_are_emitted_and_cleared() {
        let listings = [listing("beta"), listing("alpha")];
        let mut announced = HashMap::new();
        let snapshot = vec![
            ("beta".to_owned(), Some("Second".to_owned())),
            ("alpha".to_owned(), Some("First <details>".to_owned())),
        ];
        let result = instruction_update(&mut announced, &listings, snapshot.clone()).unwrap();
        let UserContent::Text(text) = result.content else {
            panic!("expected text");
        };
        assert!(text.contains("First &lt;details&gt;"));
        assert!(text.find("mcp__alpha").unwrap() < text.find("mcp__beta").unwrap());
        assert!(instruction_update(&mut announced, &listings, snapshot).is_none());

        let changed = vec![
            ("beta".to_owned(), None),
            ("alpha".to_owned(), Some("Refreshed".to_owned())),
        ];
        let result = instruction_update(&mut announced, &listings, changed.clone()).unwrap();
        let UserContent::Text(text) = result.content else {
            panic!("expected text");
        };
        assert!(text.contains("Refreshed"));
        assert!(text.contains("Instructions cleared by the server."));
        assert!(instruction_update(&mut announced, &listings, changed).is_none());
    }

    #[test]
    fn status_updates_are_emitted_once_for_timeout_and_later_changes() {
        let mut announced = None;
        let first = vec![status("search", false, "connecting", &[])];
        let text = status_update(&mut announced, &first, true).unwrap();
        assert!(text.contains("mcp__search"));
        assert!(text.contains("not connected"));
        assert!(status_update(&mut announced, &first, true).is_none());

        let connected = vec![status(
            "search",
            true,
            "connected",
            &["mcp__search__lookup"],
        )];
        let text = status_update(&mut announced, &connected, false).unwrap();
        assert!(text.contains("now connected"));
        assert!(status_update(&mut announced, &connected, false).is_none());

        let changed = vec![status(
            "search",
            true,
            "connected",
            &["mcp__search__lookup", "mcp__search__write"],
        )];
        let text = status_update(&mut announced, &changed, false).unwrap();
        assert!(text.contains("tools changed"));
        assert!(text.contains("added mcp__search__write"));

        let disconnected = vec![status("search", false, "disconnected", &[])];
        let text = status_update(&mut announced, &disconnected, false).unwrap();
        assert!(text.contains("disconnected"));
        assert!(text.contains("no longer available"));
    }
}
