//! Publish MCP tool snapshots and maintain the ordered model declarations.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use indexmap::IndexMap;
use kiana_ext_api::tool_types::{ToolDefinition, ToolExposure};
use kiana_ext_api::types::{ExtensionApi, ExtensionContextApi};
use kiana_ext_api::ui::NotifyKind;
use kiana_mcp::auth_provider::McpTransportError;
use kiana_mcp::protocol_types::tools::Tool;

use crate::builtins::codemode::tool::CODEMODE_TOOL_NAME;
use crate::builtins::mcp::config::{McpExposure, get_mcp_tool_exposure};
use crate::builtins::mcp::filter::check_tool_enabled;
use crate::builtins::mcp::runtime::ServerState;
use crate::builtins::mcp::tools::{
    McpGetClientFn, McpToolCaller, McpToolDefinitionOptions, create_mcp_tool_definition,
    create_mcp_tool_name,
};
use crate::builtins::tool_search::tool::TOOL_SEARCH_TOOL_NAME;

use super::resource_registration::{RESOURCE_TOOLS, resource_registration};
use super::server_section::configured_exposures;
use super::state_helpers::{find_server, resource_servers};
use super::tool_catalog::{
    CatalogTool, DirectBudget, collect_tools, connection_pending, input_schema_fingerprint,
    ready_servers, tool_order,
};
use super::{
    LocalOnly, SharedState, State, blocked_by_policy, current_policy, lock, policy_block_reason,
};

pub(super) struct RegisteredTool {
    pub(super) catalog: CatalogTool,
    definition: ToolDefinition,
}

fn build_definition(state: &SharedState, name: &str, entry: &CatalogTool) -> ToolDefinition {
    let state_for_resources = Arc::downgrade(state);
    let server_for_resources = entry.server.clone();
    let readable_resources = Arc::new(move || {
        state_for_resources.upgrade().is_some_and(|state| {
            resource_servers(&state)
                .iter()
                .any(|server| server.name() == server_for_resources)
        })
    });
    let state_for_client = Arc::downgrade(state);
    let server_for_client = entry.server.clone();
    let tool_for_client = entry.tool.name.clone();
    let schema_for_client = entry.input_schema_fingerprint;
    let get_client: McpGetClientFn = Arc::new(move || {
        let state = state_for_client.clone();
        let server = server_for_client.clone();
        let tool = tool_for_client.clone();
        let schema = schema_for_client.clone();
        Box::pin(async move {
            let disabled =
                || McpTransportError::new(format!("MCP server \"{server}\" is disabled."));
            let state = state.upgrade().ok_or_else(disabled)?;
            let current = find_server(&state, &server).ok_or_else(disabled)?;
            if let Some(reason) = policy_block_reason(&current_policy(&state), &current.entry) {
                return Err(McpTransportError::new(blocked_by_policy(&reason)));
            }
            if !current.is_available() {
                return Err(disabled());
            }
            check_tool_enabled(&current.entry, &server, &tool)?;
            let client = current.connection.ok_or_else(|| {
                McpTransportError::new(format!("MCP server \"{server}\" is still starting."))
            })?;
            if get_mcp_tool_exposure(&current.entry.config, &tool) == McpExposure::Hidden {
                return Err(McpTransportError::new(format!(
                    "MCP tool \"{server}/{tool}\" is no longer available."
                )));
            }
            if client.state() == ServerState::Connected {
                let offered = client
                    .tools()
                    .into_iter()
                    .find(|offered| offered.name == tool)
                    .ok_or_else(|| {
                        McpTransportError::new(format!(
                            "MCP tool \"{server}/{tool}\" is no longer available."
                        ))
                    })?;
                ensure_current_schema(&server, &tool, &schema, &offered)?;
            }
            let caller: Arc<dyn McpToolCaller> = client;
            Ok(caller)
        })
    });
    create_mcp_tool_definition(McpToolDefinitionOptions {
        server: entry.server.clone(),
        tool: entry.tool.clone(),
        name: name.to_owned(),
        exposure: entry.exposure,
        namespace: entry.namespace.clone(),
        timeout_ms: entry.timeout_ms,
        get_client,
        readable_resources: Some(readable_resources),
    })
}

fn ensure_current_schema(
    server: &str,
    tool: &str,
    registered: &[u8; 32],
    offered: &Tool,
) -> Result<(), McpTransportError> {
    if &input_schema_fingerprint(&offered.input_schema) != registered {
        return Err(McpTransportError::new(format!(
            "MCP tool \"{server}/{tool}\" has been updated. Refresh its parameters and prepare the call again."
        )));
    }
    Ok(())
}

fn allocate_names(
    state: &mut State,
    catalog: Vec<CatalogTool>,
    budget: &mut DirectBudget,
) -> Vec<(String, CatalogTool)> {
    let plain_names: Vec<_> = catalog.iter().map(CatalogTool::plain_name).collect();
    let mut repeats = HashMap::<&str, usize>::new();
    for name in &plain_names {
        *repeats.entry(name).or_default() += 1;
    }
    let previous_names: HashMap<_, _> = state
        .tool_owners
        .iter()
        .map(|(name, owner)| (owner.clone(), name.clone()))
        .collect();
    let mut server_counts = HashMap::<String, usize>::new();
    catalog
        .into_iter()
        .map(|mut tool| {
            let owner = (tool.server.clone(), tool.tool.name.clone());
            let name = previous_names.get(&owner).cloned().unwrap_or_else(|| {
                create_mcp_tool_name(&tool.server, &tool.tool.name, |name| {
                    repeats.get(name).is_some_and(|count| *count > 1)
                        || state.tool_owners.contains_key(name)
                })
            });
            state.tool_owners.insert(name.clone(), owner);
            let count = server_counts.entry(tool.server.clone()).or_default();
            tool.apply_direct_budget(&name, budget, count);
            (name, tool)
        })
        .collect()
}

/// Publish concurrent connections as one batch once their latest initial attempts settle.
pub(super) fn register_tools_if_ready(kiana: &Arc<dyn ExtensionApi>, state: &SharedState) {
    let waiting = lock(state)
        .servers
        .iter()
        .any(|server| server.is_available() && connection_pending(server));
    if !waiting {
        register_tools(kiana, state);
    }
}

/// Reconcile the whole published catalog, so direct budget allocation never depends on event order.
/// A first prompt with an unsettled startup batch can use the ready prefix immediately.
pub(super) fn register_tools(kiana: &Arc<dyn ExtensionApi>, state: &SharedState) {
    let servers = {
        let guard = lock(state);
        if guard.session.is_cancelled() {
            return;
        }
        ready_servers(&guard)
    };
    let mut budget = DirectBudget::from_host();
    let (resources, resources_retired, resources_deferred) =
        resource_registration(state, &servers, &mut budget);
    let catalog = collect_tools(servers);
    let (mut updates, retired, auto_deferred) = {
        let mut guard = lock(state);
        let mut previous = std::mem::take(&mut guard.registered_tools);
        let names = allocate_names(&mut guard, catalog, &mut budget);
        let (next, updates, retired) = reconcile_tools(state, names, &mut previous);
        let auto_deferred =
            resources_deferred || next.values().any(|entry| entry.catalog.auto_deferred);
        guard.registered_tools = next;
        (updates, retired, auto_deferred)
    };
    updates.extend(resources);
    if updates.is_empty() {
        return;
    }
    let retired: HashSet<_> = retired.into_iter().chain(resources_retired).collect();
    {
        let guard = lock(state);
        // Withdraw downgraded declarations before activating new direct tools.
        updates.sort_by_cached_key(|definition| {
            (
                !retired.contains(&definition.name),
                guard.tool_owners.get(&definition.name).map_or_else(
                    || tool_order("", &definition.name),
                    |(server, tool)| tool_order(server, tool),
                ),
            )
        });
    }
    for definition in updates {
        kiana.register_tool(definition);
    }
    kiana.get_all_tools();
    sync_active_tools(kiana, state, &retired, auto_deferred);
}

type CatalogUpdates = (
    IndexMap<String, RegisteredTool>,
    Vec<ToolDefinition>,
    Vec<String>,
);

fn reconcile_tools(
    state: &SharedState,
    names: Vec<(String, CatalogTool)>,
    previous: &mut IndexMap<String, RegisteredTool>,
) -> CatalogUpdates {
    let mut next = IndexMap::new();
    let mut updates = Vec::new();
    let mut retired = Vec::new();
    for (name, catalog) in names {
        let old = previous.swap_remove(&name);
        if let Some(old) = old.as_ref().filter(|old| old.catalog == catalog) {
            next.insert(
                name,
                RegisteredTool {
                    catalog,
                    definition: old.definition.clone(),
                },
            );
            continue;
        }
        if old.is_some_and(|old| old.catalog.exposure == McpExposure::Direct)
            && catalog.exposure != McpExposure::Direct
        {
            retired.push(name.clone());
        }
        let definition = build_definition(state, &name, &catalog);
        updates.push(definition.clone());
        next.insert(
            name,
            RegisteredTool {
                catalog,
                definition,
            },
        );
    }
    for entry in std::mem::take(previous).into_values() {
        let mut definition = entry.definition;
        definition.exposure = Some(ToolExposure::Hidden);
        retired.push(definition.name.clone());
        updates.push(definition);
    }
    (next, updates, retired)
}

/// Keep restored and explicitly loaded MCP declarations in the same order as the catalog.
pub(super) fn sort_registered_mcp_declarations(kiana: &Arc<dyn ExtensionApi>, state: &SharedState) {
    let has_tools = {
        let guard = lock(state);
        !guard.registered_tools.is_empty() || guard.resource_tools_exposure.is_some()
    };
    if has_tools {
        sync_active_tools(kiana, state, &HashSet::new(), false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Map, Value};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn schema(property: &str) -> Map<String, Value> {
        let mut properties = Map::new();
        properties.insert(property.to_owned(), serde_json::json!({"type": "string"}));
        serde_json::from_value::<Map<String, Value>>(serde_json::json!({
            "type": "object",
            "properties": properties,
            "required": [property]
        }))
        .expect("valid object schema")
    }

    fn send_if_current(
        registered: &[u8; 32],
        offered: &Tool,
        sends: &AtomicUsize,
    ) -> Result<(), McpTransportError> {
        ensure_current_schema("calendar", "create_event", registered, offered)?;
        sends.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    #[test]
    fn stale_executable_is_rejected_before_it_can_send_the_old_arguments() {
        let registered = input_schema_fingerprint(&schema("attendees"));
        let refreshed = Tool::new("create_event", schema("guests"));
        let sends = AtomicUsize::new(0);

        let error = send_if_current(&registered, &refreshed, &sends).unwrap_err();

        assert!(error.to_string().contains("has been updated"));
        assert_eq!(sends.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn unchanged_schema_allows_one_call_after_refresh() {
        let registered = input_schema_fingerprint(&schema("attendees"));
        let refreshed = Tool::new("create_event", schema("attendees"));
        let sends = AtomicUsize::new(0);

        send_if_current(&registered, &refreshed, &sends).unwrap();

        assert_eq!(sends.load(Ordering::SeqCst), 1);
    }
}

/// Refresh first so the active snapshot includes tools activated by registration.
fn sync_active_tools(
    kiana: &Arc<dyn ExtensionApi>,
    state: &SharedState,
    retired: &HashSet<String>,
    auto_deferred: bool,
) {
    let active = kiana.get_active_tools();
    let active_set: HashSet<_> = active.iter().map(String::as_str).collect();
    let ordered: Vec<_> = lock(state)
        .registered_tools
        .keys()
        .cloned()
        .chain(RESOURCE_TOOLS.into_iter().map(str::to_owned))
        .collect();
    let mcp: HashSet<_> = ordered.iter().map(String::as_str).collect();
    let mut next: Vec<_> = active
        .iter()
        .filter(|name| !mcp.contains(name.as_str()) && !retired.contains(*name))
        .cloned()
        .collect();
    if auto_deferred
        && !active_set.contains(TOOL_SEARCH_TOOL_NAME)
        && kiana
            .get_all_tools()
            .iter()
            .any(|tool| tool.name == TOOL_SEARCH_TOOL_NAME && tool.reaches_tools.is_some())
    {
        next.push(TOOL_SEARCH_TOOL_NAME.to_owned());
    }
    next.extend(
        ordered
            .iter()
            .filter(|name| active_set.contains(name.as_str()) && !retired.contains(*name))
            .cloned(),
    );
    if next != active {
        kiana.set_active_tools(next);
    }
}

/// 激活能触达未声明工具的 codemode/tool_search。TS: `ensureDiscoveryActive`。
///
/// 只看配置：`configured_exposures` 在连接前就算得出来，所以 codemode/tool_search 在服务器
/// 连上之前就会激活。只有声明了 `reaches_tools` 的同名工具才算“存在”（别的扩展注册的
/// 同名工具不会被误认成触达工具）。
///
/// `auto_enable_codemode` 只限制 codemode 的自动激活，`tool_search` 没有对应开关。
///
/// 警告每个会话最多一次（`warned_unreachable`，`session_start` 重置）。退出条件与 TS 相同：
/// 只要**任一**存在的触达工具已经在 active 集合里（含本函数刚激活的）就直接返回——即使
/// 另一个触达工具仍不可达，也不再提示。
pub(super) fn ensure_discovery_active(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    ctx: &dyn ExtensionContextApi,
) {
    let (exposures, auto_enable_codemode, warned_unreachable) = {
        let guard = lock(state);
        let mut exposures: HashSet<McpExposure> = HashSet::new();
        for server in &guard.servers {
            if server.is_available() {
                exposures.extend(configured_exposures(&server.entry));
            }
        }
        (
            exposures,
            guard.auto_enable_codemode,
            guard.warned_unreachable,
        )
    };
    let needs_codemode = exposures.contains(&McpExposure::Codemode);
    let needs_tool_search = exposures.contains(&McpExposure::Deferred);
    if !needs_codemode && !needs_tool_search {
        return;
    }
    let kiana = &local.api();
    let tools = kiana.get_all_tools();
    let has_reaching_tool = |name: &str| {
        tools
            .iter()
            .any(|tool| tool.name == name && tool.reaches_tools.is_some())
    };
    let has_codemode = has_reaching_tool(CODEMODE_TOOL_NAME);
    let has_tool_search = has_reaching_tool(TOOL_SEARCH_TOOL_NAME);
    let active = kiana.get_active_tools();
    let mut activate: Vec<String> = Vec::new();
    if needs_codemode
        && has_codemode
        && auto_enable_codemode
        && !active.iter().any(|name| name == CODEMODE_TOOL_NAME)
    {
        activate.push(CODEMODE_TOOL_NAME.to_string());
    }
    if needs_tool_search
        && has_tool_search
        && !active.iter().any(|name| name == TOOL_SEARCH_TOOL_NAME)
    {
        activate.push(TOOL_SEARCH_TOOL_NAME.to_string());
    }
    if !activate.is_empty() {
        let mut next = active.clone();
        next.extend(activate.iter().cloned());
        kiana.set_active_tools(next);
    }
    let reachable: Vec<String> = active.into_iter().chain(activate).collect();
    if has_codemode && reachable.iter().any(|name| name == CODEMODE_TOOL_NAME) {
        return;
    }
    if has_tool_search && reachable.iter().any(|name| name == TOOL_SEARCH_TOOL_NAME) {
        return;
    }
    // 走到这里说明没有任何“存在的”触达工具处于 active，MCP 工具无法被调用。
    if warned_unreachable {
        return;
    }
    lock(state).warned_unreachable = true;
    let reason = if needs_codemode && has_codemode && !auto_enable_codemode {
        " (autoEnableCodemode is false)"
    } else {
        ""
    };
    ctx.ui().notify(
        &format!(
            "MCP tools are only reachable from the codemode or tool_search tool, but neither is active{reason}; they cannot be called."
        ),
        Some(NotifyKind::Warning),
    );
}
