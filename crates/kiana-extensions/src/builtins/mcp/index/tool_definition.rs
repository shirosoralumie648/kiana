//! 组装单个 MCP 工具的运行时定义（客户端获取、写合同守卫与恢复入口）。

use std::sync::Arc;

use kiana_ext_api::tool_types::ToolDefinition;
use kiana_mcp::auth_provider::McpTransportError;

use crate::builtins::mcp::config::{McpExposure, get_mcp_tool_exposure};
use crate::builtins::mcp::filter::check_tool_enabled;
use crate::builtins::mcp::tools::effects::Effects;
use crate::builtins::mcp::tools::write_contract::{WriteGuard, WriteReceipts};
use crate::builtins::mcp::tools::{
    McpGetClientFn, McpToolDefinitionOptions, create_mcp_tool_definition_with_effects,
};

use super::effect_entrypoints::{
    hints, read_resolver, recovery_resolver, resource_resolver, write_read_resolver,
};
use super::state_helpers::find_server;
use super::tool_catalog::CatalogTool;
use super::tool_registration::ensure_current_contract;
use super::{SharedState, blocked_by_policy, current_policy, policy_block_reason};

pub(super) fn build_definition(
    state: &SharedState,
    name: &str,
    entry: &CatalogTool,
    effects: Effects,
    write_receipts: &WriteReceipts,
) -> ToolDefinition {
    let state_for_client = Arc::downgrade(state);
    let server_for_client = entry.server.clone();
    let tool_for_client = entry.tool.name.clone();
    let contract_for_client = entry.contract_fingerprint;
    let annotations = entry.tool.annotations.clone();
    let get_client: McpGetClientFn = Arc::new(move || {
        let state = state_for_client.clone();
        let server = server_for_client.clone();
        let tool = tool_for_client.clone();
        let contract = contract_for_client;
        let annotations = annotations.clone();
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
            Ok(client.registered_caller(move |offered| {
                ensure_current_contract(&server, &tool, &contract, offered)?;
                if hints(annotations.as_ref()) != hints(offered.annotations.as_ref()) {
                    return Err(McpTransportError::new("The MCP tool's effect annotations changed. Refresh the tool before trying again."));
                }
                Ok(())
            }))
        })
    });
    let write_guard = (!entry.write_contracts.is_empty())
        .then(|| {
            WriteGuard::new(
                entry.server.clone(),
                &entry.tool.name,
                &entry.write_contracts,
                write_receipts.clone(),
                write_read_resolver(state, &entry.server),
            )
        })
        .flatten();
    create_mcp_tool_definition_with_effects(
        McpToolDefinitionOptions {
            server: entry.server.clone(),
            tool: entry.tool.clone(),
            name: name.to_owned(),
            exposure: entry.exposure,
            namespace: entry.namespace.clone(),
            timeout_ms: entry.timeout_ms,
            get_client,
            readable_resources: Some(resource_resolver(state, &entry.server)),
        },
        entry.effects.clone(),
        Some(read_resolver(state, &entry.server)),
        effects,
        Some(recovery_resolver(state, &entry.server)),
        write_guard,
    )
}
