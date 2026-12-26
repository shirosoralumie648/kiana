//! 判断服务器配置中的工具暴露方式。
//! 生成系统提示中的服务器列表，按 UTF-16 长度控制输出。

use std::collections::{HashMap, HashSet};

use kiana_core::mcp_servers::mcp_namespace;

use crate::builtins::mcp::config::{McpExposure, McpServerEntry};
use crate::builtins::mcp::metadata::sanitize_mcp_text;

use super::McpServerListing;
use super::text::{first_line, truncate_text, utf16_len};

/// 列出非声明工具服务器的系统提示 section 名。TS: `MCP_SERVERS_SECTION`。
pub const MCP_SERVERS_SECTION: &str = "mcp_servers";
/// 服务器描述在 section 里的字符数上限（Codex 对 deferred namespace 的上限）。
/// TS: `MAX_SERVER_DESCRIPTION_CHARS`。
const MAX_SERVER_DESCRIPTION_CHARS: i64 = 250;
/// 整个 section 的字符数上限（UTF-16）。TS: `MAX_SERVERS_SECTION_CHARS`。
pub const MAX_SERVERS_SECTION_CHARS: usize = 4096;

// ---------------------------------------------------------------------------
// 配置判定
// ---------------------------------------------------------------------------

/// `server.entry.config.enabled !== false`。
pub(super) fn is_enabled_entry(entry: &McpServerEntry) -> bool {
    entry.config.base().enabled != Some(false)
}

/// `server.entry.config.exposure ?? "codemode"`。
pub(super) fn exposure_of(entry: &McpServerEntry) -> McpExposure {
    entry
        .config
        .base()
        .exposure
        .unwrap_or(McpExposure::Codemode)
}

/// 服务器工具可能有的 exposure（配置里已知，连接前即可算出）。
pub(super) fn configured_exposures(entry: &McpServerEntry) -> HashSet<McpExposure> {
    let mut exposures = HashSet::new();
    exposures.insert(exposure_of(entry));
    if let Some(overrides) = &entry.config.base().tool_exposure {
        exposures.extend(overrides.values().copied());
    }
    exposures
}

/// 是否有工具声明给模型（首个 prompt 要等它）。
pub(super) fn has_direct_tools(entry: &McpServerEntry) -> bool {
    configured_exposures(entry).contains(&McpExposure::Direct)
}

/// 是否有工具通过 codemode 或 tool_search 触达。
pub(super) fn has_indirect_tools(entry: &McpServerEntry) -> bool {
    let exposures = configured_exposures(entry);
    exposures.contains(&McpExposure::Codemode) || exposures.contains(&McpExposure::Deferred)
}

/// section 的首行：只说明列出的服务器实际用到的触达方式。
fn servers_section_intro(reaches: &HashSet<&str>) -> String {
    let mut intro = "MCP servers whose tools are not declared to you.".to_string();
    if reaches.contains("codemode") {
        intro.push_str(" Call the tools of `codemode` servers from codemode scripts.");
    }
    if reaches.contains("tool_search") {
        intro.push_str(" Load the tools of `tool_search` servers with `tool_search`.");
    }
    intro
}

/// 配置描述的第一行，或连接后的服务器 instructions。
fn server_summary(server: &McpServerListing) -> String {
    let text = match server.entry.config.base().description.as_deref() {
        Some(description) if !kiana_json::js_string::js_trim(description).is_empty() => {
            kiana_json::js_string::js_trim(description).to_string()
        }
        _ => server
            .connection
            .as_ref()
            .and_then(|connection| connection.instructions.clone())
            .unwrap_or_default(),
    };
    let sanitized = sanitize_mcp_text(&text);
    kiana_json::js_string::js_trim(first_line(&sanitized)).to_string()
}

/// omission 行（单复数）。
fn omission_lines(count: usize) -> Vec<String> {
    if count == 0 {
        Vec::new()
    } else {
        vec![format!(
            "- … {count} more server{}; find their tools with searchTools()",
            if count == 1 { "" } else { "s" }
        )]
    }
}

/// 一个可经 codemode/tool_search 调用的工具在系统提示里的名字与一句用途。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ServerToolSummary {
    /// 注册给模型的完整工具名（例如 `mcp__docs__search`）。
    pub(super) name: String,
    /// 工具用途首行；为空时只列工具名。
    pub(super) summary: String,
}

/// 单台服务器工具名放不下时的省略行。
fn tool_omission_line(count: usize) -> String {
    format!(
        "  - … {count} more tool{}; use searchTools() to find them",
        if count == 1 { "" } else { "s" }
    )
}

/// `size(kept)`：intro、前 `kept` 台的强制行（服务器行 + 工具名行）与 omission 行。
fn blocks_size(intro: &str, blocks: &[Vec<String>], total: usize, kept: usize) -> usize {
    let mut text = String::from(intro);
    for block in blocks.iter().take(kept) {
        for line in block {
            text.push('\n');
            text.push_str(line);
        }
    }
    for line in omission_lines(total - kept) {
        text.push('\n');
        text.push_str(&line);
    }
    utf16_len(&text)
}

/// `mcp_servers` section：所有启用且带 codemode/deferred 工具的服务器，含触达方式与一行摘要。
///
/// TS: `mcp/index.ts#renderServersSection`。没有这样的服务器时返回 `None`。
///
/// 按规范化命名空间和原名排序。
/// 预算算法：先把 `kept`
/// 从全部服务器逐步减少，直到 `size(kept)`（intro + 前 `kept` 台的服务器行与工具名行 +
/// omission 行）不超过 [`MAX_SERVERS_SECTION_CHARS`]；再把剩余额度均分给每条摘要（服务器
/// 摘要与每台工具用途，减去标题后的 `": "` 两个字符，封顶 `MAX_SERVER_DESCRIPTION_CHARS`）
/// 作为描述预算。描述按 UTF-16 截断、`trimEnd` 后补 `…`，因此整个 section 的长度不会超过
/// 上限（测试有断言）。工具名优先于用途：空间不够时先省略用途，保留全部工具名。
///
/// 只有 `codemode`/`deferred` 服务器会出现；纯 `direct` 或空列表返回 `None`。
pub fn render_servers_section(servers: &[McpServerListing]) -> Option<String> {
    render_servers_section_impl(servers, None)
}

/// 带工具清单的 `mcp_servers` section；`tools` 的键是服务器原名。
pub(super) fn render_servers_section_with_tools(
    servers: &[McpServerListing],
    tools: &HashMap<String, Vec<ServerToolSummary>>,
) -> Option<String> {
    render_servers_section_impl(servers, Some(tools))
}

/// 某台服务器的工具清单；没有时为空。
fn tools_for<'a>(
    tools: Option<&'a HashMap<String, Vec<ServerToolSummary>>>,
    server: &McpServerListing,
) -> &'a [ServerToolSummary] {
    tools
        .and_then(|map| map.get(&server.entry.name))
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// 单台服务器的服务器行加全部工具名都放不下时的降级：优先保留服务器行，再尽量列出工具名，
/// 其余用工具省略行收尾；这样极端长工具名也不会突破 section 上限。
fn render_zero_kept(
    intro: &str,
    head: &str,
    all_tools: &[ServerToolSummary],
    server_omission: &[String],
) -> Option<String> {
    let head_fits = {
        let mut text = String::from(intro);
        text.push('\n');
        text.push_str(head);
        for line in server_omission {
            text.push('\n');
            text.push_str(line);
        }
        utf16_len(&text) <= MAX_SERVERS_SECTION_CHARS
    };
    if !head_fits {
        return None;
    }
    let mut lines = vec![head.to_string()];
    let mut shown = 0usize;
    for (index, tool) in all_tools.iter().enumerate() {
        let mut trial = lines.clone();
        trial.push(format!("  - {}", tool.name));
        let remaining_tools = all_tools.len() - index - 1;
        let mut text = String::from(intro);
        for line in &trial {
            text.push('\n');
            text.push_str(line);
        }
        if remaining_tools > 0 {
            text.push('\n');
            text.push_str(&tool_omission_line(remaining_tools));
        }
        for line in server_omission {
            text.push('\n');
            text.push_str(line);
        }
        if utf16_len(&text) <= MAX_SERVERS_SECTION_CHARS {
            lines.push(format!("  - {}", tool.name));
            shown = index + 1;
        } else {
            break;
        }
    }
    let mut out = vec![intro.to_string()];
    out.extend(lines);
    if shown < all_tools.len() {
        out.push(tool_omission_line(all_tools.len() - shown));
    }
    out.extend(server_omission.iter().cloned());
    let text = out.join("\n");
    if utf16_len(&text) <= MAX_SERVERS_SECTION_CHARS {
        Some(text)
    } else {
        None
    }
}

fn render_servers_section_impl(
    servers: &[McpServerListing],
    tools: Option<&HashMap<String, Vec<ServerToolSummary>>>,
) -> Option<String> {
    let mut listed: Vec<&McpServerListing> = servers
        .iter()
        .filter(|server| is_enabled_entry(&server.entry) && has_indirect_tools(&server.entry))
        .collect();
    listed.sort_by_cached_key(|server| (mcp_namespace(&server.entry.name), &server.entry.name));
    if listed.is_empty() {
        return None;
    }
    let reaches: Vec<&str> = listed
        .iter()
        .map(|server| {
            if configured_exposures(&server.entry).contains(&McpExposure::Codemode) {
                "codemode"
            } else {
                "tool_search"
            }
        })
        .collect();
    let mut reach_set: HashSet<&str> = HashSet::new();
    for reach in &reaches {
        reach_set.insert(*reach);
    }
    let intro = servers_section_intro(&reach_set);
    let heads: Vec<String> = listed
        .iter()
        .zip(reaches.iter())
        .map(|(server, reach)| format!("- {} ({reach})", mcp_namespace(&server.entry.name)))
        .collect();
    let blocks: Vec<Vec<String>> = listed
        .iter()
        .enumerate()
        .map(|(index, server)| {
            let mut block = vec![heads[index].clone()];
            for tool in tools_for(tools, server) {
                block.push(format!("  - {}", tool.name));
            }
            block
        })
        .collect();
    let mut kept = listed.len();
    while kept > 0 && blocks_size(&intro, &blocks, listed.len(), kept) > MAX_SERVERS_SECTION_CHARS {
        kept -= 1;
    }
    if kept == 0 {
        let first = listed[0];
        let server_omission = omission_lines(listed.len() - 1);
        if let Some(text) =
            render_zero_kept(&intro, &heads[0], tools_for(tools, first), &server_omission)
        {
            return Some(text);
        }
    }
    let slots: usize = listed
        .iter()
        .take(kept)
        .map(|server| 1 + tools_for(tools, server).len())
        .sum();
    let per_slot: i64 = if kept == 0 || slots == 0 {
        0
    } else {
        let remaining = MAX_SERVERS_SECTION_CHARS as i64
            - blocks_size(&intro, &blocks, listed.len(), kept) as i64;
        std::cmp::min(
            MAX_SERVER_DESCRIPTION_CHARS,
            remaining.div_euclid(slots as i64) - 2,
        )
    };
    let mut lines: Vec<String> = Vec::new();
    for (index, server) in listed.iter().take(kept).enumerate() {
        let summary = if per_slot > 0 {
            truncate_text(&server_summary(server), per_slot)
        } else {
            String::new()
        };
        if summary.is_empty() {
            lines.push(heads[index].clone());
        } else {
            lines.push(format!("{}: {summary}", heads[index]));
        }
        for tool in tools_for(tools, server) {
            let summary = if per_slot > 0 {
                truncate_text(&tool.summary, per_slot)
            } else {
                String::new()
            };
            if summary.is_empty() {
                lines.push(format!("  - {}", tool.name));
            } else {
                lines.push(format!("  - {}: {summary}", tool.name));
            }
        }
    }
    let mut out: Vec<String> = vec![intro];
    out.extend(lines);
    out.extend(omission_lines(listed.len() - kept));
    Some(out.join("\n"))
}
