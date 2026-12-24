//! Normalize MCP tool metadata and allocate the direct declaration budget.

use std::collections::HashSet;

use kiana_core::mcp_servers::mcp_namespace;
use kiana_ext_api::tool_types::{ToolDefinition, ToolNamespace};
use kiana_mcp::Tool;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::builtins::mcp::config::{
    McpExposure, McpServerScope, config_to_value, get_mcp_tool_exposure,
};
use crate::builtins::mcp::filter::McpToolFilter;
use crate::builtins::mcp::metadata::limit_mcp_metadata;
use crate::builtins::mcp::tools::effects::EffectContract;
use crate::builtins::mcp::tools::{
    create_mcp_tool_name, normalized_mcp_tool_name, normalized_tool_output_schema, to_parameters,
};

use super::{McpServer, State};

const MAX_SCHEMA_BYTES: usize = 16 * 1024;
const DEFAULT_DIRECT_TOOLS_PER_SERVER: usize = 32;
const DEFAULT_DIRECT_SCHEMA_TOKENS: usize = 8_000;
const DECLARATION_OVERHEAD_TOKENS: usize = 24;

pub(super) struct DirectBudget {
    pub(super) per_server: usize,
    remaining_tokens: usize,
}

impl DirectBudget {
    pub(super) fn from_host() -> Self {
        let limit = |key, default| {
            std::env::var(key)
                .ok()
                .and_then(|value| value.parse::<usize>().ok())
                .map_or(default, |value| value.min(default))
        };
        Self {
            per_server: limit(
                "KIANA_MCP_MAX_DIRECT_TOOLS_PER_SERVER",
                DEFAULT_DIRECT_TOOLS_PER_SERVER,
            ),
            remaining_tokens: limit(
                "KIANA_MCP_MAX_DIRECT_SCHEMA_TOKENS",
                DEFAULT_DIRECT_SCHEMA_TOKENS,
            ),
        }
    }

    pub(super) fn reserve(&mut self, tokens: usize) -> bool {
        let Some(remaining) = self.remaining_tokens.checked_sub(tokens) else {
            return false;
        };
        self.remaining_tokens = remaining;
        true
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct CatalogTool {
    pub(super) server: String,
    pub(super) tool: Tool,
    pub(super) namespace: ToolNamespace,
    pub(super) timeout_ms: f64,
    pub(super) exposure: McpExposure,
    pub(super) auto_deferred: bool,
    schema_tokens: usize,
    pub(super) contract_fingerprint: [u8; 32],
    pub(super) effects: EffectContract,
}

/// Fingerprint the live input and output contract of an MCP tool.
///
/// JSON object key order is insignificant. Array order is preserved, including tuple
/// schemas and literal arrays, where reordering can change the contract. Schema `title`,
/// `description`, and `$comment` are display text and do not change which values are
/// accepted.
pub(super) fn tool_contract_fingerprint(tool: &Tool) -> [u8; 32] {
    fn normalize_data(value: &mut Value) {
        match value {
            Value::Object(object) => {
                for child in object.values_mut() {
                    normalize_data(child);
                }
                object.sort_keys();
            }
            Value::Array(items) => items.iter_mut().for_each(normalize_data),
            _ => {}
        }
    }

    fn normalize_schema(value: &mut Value) {
        match value {
            Value::Object(object) => {
                for annotation in ["title", "description", "$comment"] {
                    object.remove(annotation);
                }
                for (key, child) in object.iter_mut() {
                    match key.as_str() {
                        "properties" | "patternProperties" | "$defs" | "definitions"
                        | "dependentSchemas" | "dependencies" => {
                            if let Value::Object(entries) = child {
                                for entry in entries.values_mut() {
                                    normalize_schema(entry);
                                }
                                entries.sort_keys();
                            } else {
                                normalize_data(child);
                            }
                        }
                        "items"
                        | "prefixItems"
                        | "additionalItems"
                        | "additionalProperties"
                        | "contains"
                        | "allOf"
                        | "anyOf"
                        | "oneOf"
                        | "not"
                        | "if"
                        | "then"
                        | "else"
                        | "propertyNames"
                        | "unevaluatedItems"
                        | "unevaluatedProperties"
                        | "contentSchema" => normalize_schema(child),
                        _ => normalize_data(child),
                    }
                }
                object.sort_keys();
            }
            Value::Array(items) => items.iter_mut().for_each(normalize_schema),
            _ => {}
        }
    }

    let mut input = Value::Object(tool.input_schema.clone());
    normalize_schema(&mut input);
    let output = tool
        .output_schema
        .as_ref()
        .map(|schema| Value::Object(schema.clone()))
        .or_else(|| tool.extra.get("outputSchema").cloned())
        .map(|mut schema| {
            normalize_schema(&mut schema);
            schema
        });
    let mut contract = Map::new();
    contract.insert("input".to_owned(), input);
    contract.insert("output".to_owned(), output.unwrap_or(Value::Null));
    Sha256::digest(kiana_json::stringify(&Value::Object(contract)).as_bytes()).into()
}

impl CatalogTool {
    pub(super) fn apply_direct_budget(
        &mut self,
        name: &str,
        budget: &mut DirectBudget,
        count: &mut usize,
    ) {
        if self.exposure != McpExposure::Direct {
            return;
        }
        let description = self
            .tool
            .description
            .as_deref()
            .map(kiana_json::js_string::js_trim)
            .filter(|text| !text.is_empty())
            .or_else(|| {
                self.tool
                    .title
                    .as_deref()
                    .or_else(|| self.tool.annotations.as_ref()?.title.as_deref())
                    .filter(|text| !text.is_empty())
            });
        let metadata_bytes = description.map_or_else(
            || {
                self.server
                    .len()
                    .saturating_add(self.tool.name.len())
                    .saturating_add(32)
            },
            str::len,
        );
        let tokens = self
            .schema_tokens
            .saturating_add(name.len().saturating_add(metadata_bytes).div_ceil(3))
            .saturating_add(DECLARATION_OVERHEAD_TOKENS);
        if *count >= budget.per_server || !budget.reserve(tokens) {
            self.exposure = McpExposure::Deferred;
            self.auto_deferred = true;
        } else {
            *count += 1;
        }
    }

    pub(super) fn plain_name(&self) -> String {
        create_mcp_tool_name(&self.server, &self.tool.name, |_| false)
    }
}

// The normalized names are primary keys, with raw strings breaking normalization ties.
pub(super) fn sort_servers(servers: &mut [McpServer]) {
    servers.sort_by_cached_key(|server| {
        (mcp_namespace(&server.entry.name), server.entry.name.clone())
    });
}

fn ordered_available_servers(state: &State) -> Vec<McpServer> {
    let mut servers: Vec<_> = state
        .servers
        .iter()
        .filter(|server| server.is_available())
        .cloned()
        .collect();
    sort_servers(&mut servers);
    servers
}

fn previously_published_servers(state: &State) -> HashSet<&str> {
    state
        .registered_tools
        .values()
        .map(|entry| entry.catalog.server.as_str())
        .collect()
}

pub(super) fn connection_pending(server: &McpServer) -> bool {
    server
        .ready
        .as_ref()
        .is_some_and(|(_, ready)| !*ready.borrow() && ready.has_changed().is_ok())
}

pub(super) fn ready_servers(state: &State) -> Vec<McpServer> {
    let mut servers = ordered_available_servers(state);
    let previous = previously_published_servers(state);
    let mut pending_predecessor = false;
    servers.retain(|server| {
        pending_predecessor |= connection_pending(server);
        !pending_predecessor || previous.contains(server.entry.name.as_str())
    });
    servers
}

/// An unpublished discovery target may only appear after unsettled predecessors.
pub(super) fn discovery_wait_set(state: &State, mut targets: Vec<String>) -> Vec<String> {
    if targets.is_empty() {
        return targets;
    }
    let available = ordered_available_servers(state);
    let published = previously_published_servers(state);
    if let Some(index) = available.iter().rposition(|server| {
        targets.contains(&server.entry.name) && !published.contains(server.entry.name.as_str())
    }) {
        for predecessor in &available[..index] {
            let name = &predecessor.entry.name;
            if connection_pending(predecessor) && !targets.contains(name) {
                targets.push(name.clone());
            }
        }
    }
    targets
}

pub(super) fn tool_order(server: &str, tool: &str) -> (String, String, String, String) {
    (
        mcp_namespace(server),
        normalized_mcp_tool_name(tool),
        server.to_owned(),
        tool.to_owned(),
    )
}

fn schema_bytes(schema: &mut serde_json::Map<String, Value>) -> usize {
    let value = Value::Object(std::mem::take(schema));
    let bytes = kiana_json::stringify(&value).len();
    if let Value::Object(value) = value {
        *schema = value;
    }
    bytes
}

fn limit_schema(tool: &mut Tool) -> (usize, bool) {
    let input_bytes = schema_bytes(&mut tool.input_schema);
    let output_bytes = tool.output_schema.as_mut().map_or_else(
        || {
            tool.extra
                .get("outputSchema")
                .map_or(0, |value| kiana_json::stringify(value).len())
        },
        schema_bytes,
    );
    // Avoid relocating references in an already oversized untrusted schema.
    if input_bytes.saturating_add(output_bytes) <= MAX_SCHEMA_BYTES {
        let input_bytes = kiana_json::stringify(&to_parameters(&tool.input_schema)).len();
        let output_bytes = kiana_json::stringify(&normalized_tool_output_schema(tool)).len();
        if input_bytes.saturating_add(output_bytes) <= MAX_SCHEMA_BYTES {
            // The direct tools array carries the input schema. Codemode uses the output schema.
            return (input_bytes.div_ceil(3), false);
        }
    }
    // Keep a searchable descriptor with an object argument. The MCP server validates
    // the forwarded arguments against its own full schema.
    tool.input_schema.clear();
    tool.output_schema = None;
    tool.extra.remove("outputSchema");
    (0, true)
}

pub(super) fn resource_schema_tokens(definitions: &[ToolDefinition]) -> usize {
    definitions
        .iter()
        .map(|definition| {
            let input_bytes = kiana_json::stringify(&definition.parameters).len();
            input_bytes
                .saturating_add(definition.name.len())
                .saturating_add(definition.description.len())
                .div_ceil(3)
                .saturating_add(DECLARATION_OVERHEAD_TOKENS)
        })
        .sum()
}

fn collect_server_tools(server: McpServer) -> impl Iterator<Item = CatalogTool> {
    let entry = server.entry;
    let namespace = ToolNamespace {
        name: mcp_namespace(&entry.name),
        aliases: Some(vec![entry.name.clone()]),
        description: entry
            .config
            .base()
            .description
            .as_deref()
            .map(kiana_json::js_string::js_trim)
            .map(limit_mcp_metadata)
            .filter(|text| !text.is_empty()),
        instructions: server
            .connection
            .as_ref()
            .and_then(|connection| connection.instructions()),
    };
    let timeout_ms = server
        .connection
        .as_ref()
        .map_or(0.0, |connection| connection.timeout_ms());
    let filter = McpToolFilter::from_config(&entry.config);
    let contracts = matches!(
        entry.scope,
        Some(McpServerScope::Global | McpServerScope::Local)
    )
    .then(|| config_to_value(&entry.config).remove("kianaEffects"))
    .flatten()
    .and_then(|value| value.as_object().cloned())
    .unwrap_or_default();
    let mut seen = HashSet::new();
    server
        .connection
        .map_or_else(Vec::new, |connection| connection.tools())
        .into_iter()
        .filter(move |tool| filter.is_enabled(&tool.name) && seen.insert(tool.name.clone()))
        .map(move |mut tool| {
            let configured = get_mcp_tool_exposure(&entry.config, &tool.name);
            let contract_fingerprint = tool_contract_fingerprint(&tool);
            let (schema_tokens, over_limit) = limit_schema(&mut tool);
            let auto_deferred = over_limit && configured != McpExposure::Hidden;
            let mut effects = contracts
                .get(&tool.name)
                .cloned()
                .and_then(|value| serde_json::from_value::<EffectContract>(value).ok())
                .unwrap_or_default();
            effects.idempotency_argument = effects.idempotency_argument.filter(|name| {
                tool.input_schema
                    .get("properties")
                    .and_then(|map| map.get(name))
                    .and_then(|schema| schema.get("type"))
                    .and_then(Value::as_str)
                    == Some("string")
            });
            effects.readback = effects
                .readback
                .filter(|read| read.valid() && read.tool != tool.name);
            CatalogTool {
                server: entry.name.clone(),
                tool,
                namespace: namespace.clone(),
                timeout_ms,
                exposure: if auto_deferred {
                    McpExposure::Deferred
                } else {
                    configured
                },
                auto_deferred,
                schema_tokens,
                contract_fingerprint,
                effects,
            }
        })
}

pub(super) fn collect_tools(servers: Vec<McpServer>) -> Vec<CatalogTool> {
    let mut tools: Vec<_> = servers
        .into_iter()
        .filter(|server| server.is_available())
        .flat_map(collect_server_tools)
        .collect();
    tools.sort_by_cached_key(|entry| tool_order(&entry.server, &entry.tool.name));
    tools
}
