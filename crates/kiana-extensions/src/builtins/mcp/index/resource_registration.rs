//! Allocate and publish the three shared MCP resource definitions.

use std::collections::HashSet;
use std::sync::Arc;

use kiana_ext_api::tool_types::{ToolDefinition, ToolExposure};

use crate::builtins::mcp::config::McpExposure;
use crate::builtins::mcp::resources::{
    LIST_MCP_RESOURCE_TEMPLATES_TOOL, LIST_MCP_RESOURCES_TOOL, McpResourceToolOptions,
    READ_MCP_RESOURCE_TOOL, create_mcp_resource_tool_definitions,
};

use super::server_section::exposure_of;
use super::state_helpers::resource_servers;
use super::tool_catalog::{DirectBudget, resource_schema_tokens};
use super::{McpServer, SharedState, lock};

pub(super) const RESOURCE_TOOLS: [&str; 3] = [
    LIST_MCP_RESOURCE_TEMPLATES_TOOL,
    LIST_MCP_RESOURCES_TOOL,
    READ_MCP_RESOURCE_TOOL,
];

pub(super) fn is_resource_tool(name: &str) -> bool {
    RESOURCE_TOOLS.contains(&name)
}

/// The generic resource tools share the same direct budget as per-server tools.
pub(super) fn resource_registration(
    state: &SharedState,
    available: &[McpServer],
    budget: &mut DirectBudget,
) -> (Vec<ToolDefinition>, Vec<String>, bool) {
    let exposures: HashSet<_> = available
        .iter()
        .filter(|server| {
            server
                .connection
                .as_ref()
                .is_some_and(|connection| connection.has_resources())
        })
        .map(|server| exposure_of(&server.entry))
        .collect();
    let desired = [
        McpExposure::Direct,
        McpExposure::Codemode,
        McpExposure::Deferred,
    ]
    .into_iter()
    .find(|candidate| exposures.contains(candidate))
    .unwrap_or(McpExposure::Hidden);
    let previous = lock(state).resource_tools_exposure;
    if previous.is_none() && desired == McpExposure::Hidden {
        return (Vec::new(), Vec::new(), false);
    }
    let state_for_servers = Arc::downgrade(state);
    let servers = Arc::new(move || {
        state_for_servers
            .upgrade()
            .map_or_else(Vec::new, |state| resource_servers(&state))
    });
    let mut definitions = create_mcp_resource_tool_definitions(McpResourceToolOptions {
        exposure: desired,
        servers,
    });
    let auto_deferred =
        desired == McpExposure::Direct && !budget.reserve(resource_schema_tokens(&definitions));
    let exposure = if auto_deferred {
        McpExposure::Deferred
    } else {
        desired
    };
    if Some(exposure) == previous {
        return (Vec::new(), Vec::new(), auto_deferred);
    }
    lock(state).resource_tools_exposure = Some(exposure);
    if auto_deferred {
        for definition in &mut definitions {
            definition.exposure = Some(ToolExposure::Deferred);
        }
    }
    let retired = if previous == Some(McpExposure::Direct) && exposure != McpExposure::Direct {
        RESOURCE_TOOLS.into_iter().map(str::to_owned).collect()
    } else {
        Vec::new()
    };
    (definitions, retired, auto_deferred)
}
