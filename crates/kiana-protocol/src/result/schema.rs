//! Describes the machine-readable terminal result and its structured output.

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde_json::Value;

use crate::ProtocolErrorCode;

use super::{
    CiExitCode, PermissionDenial, ProtocolStopReason, ResultBudget, ResultContentBlock,
    ResultErrorCategory, ResultSubtype, ResultUsage,
};

// The existing codec validates the discriminator and computed error flag, and
// emits explicit nulls for two fields with Option storage in Rust.
/// Terminal result for a single headless invocation.
#[allow(dead_code)]
#[derive(JsonSchema)]
#[schemars(rename = "ResultObject")]
#[schemars(extend("allOf" = [
    {
        "if": {"properties": {"subtype": {"const": "success"}}},
        "then": {"properties": {"is_error": {"const": false}}},
        "else": {"properties": {"is_error": {"const": true}}}
    },
    {
        "if": {"anyOf": [
            {"properties": {"subtype": {"not": {"const": "success"}}}},
            {"properties": {"stop_reason": {"const": "pending"}}}
        ]},
        "then": {"properties": {"structured_output": {"type": "null"}}}
    },
    {
        "if": {"properties": {"subtype": {"not": {"const": "error_budget"}}}},
        "then": {"properties": {"budget": false}}
    }
]))]
pub(super) struct ResultObjectSchema {
    /// Discriminator for the terminal result message.
    #[schemars(rename = "type", extend("const" = "result"))]
    message_type: String,
    /// Outcome category for this invocation.
    subtype: ResultSubtype,
    /// Whether this invocation ended with an error.
    is_error: bool,
    /// Final assistant text, or an empty string when no text is available.
    result: String,
    /// Identifier of the session in which the invocation ran.
    session_id: String,
    /// Number of new assistant messages produced during this invocation.
    #[schemars(extend("maximum" = u64::MAX))]
    num_turns: u64,
    /// Incremental model cost for this invocation in US dollars.
    total_cost_usd: f64,
    /// Token counts and model cost incurred during this invocation.
    usage: ResultUsage,
    /// Stop reason of the last assistant message, or null when unavailable.
    #[schemars(schema_with = "nullable::<ProtocolStopReason>")]
    stop_reason: Option<ProtocolStopReason>,
    /// Permission denials during this invocation, deduplicated in occurrence order.
    permission_denials: Vec<PermissionDenial>,
    /// Structured output object or array on successful submission, or null otherwise.
    #[schemars(schema_with = "structured_output_schema")]
    structured_output: Option<Value>,
    /// Limit and usage when a budget was exhausted. Omitted for other outcomes.
    #[schemars(
        with = "ResultBudget",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    budget: Option<ResultBudget>,
    /// Specific machine-readable cause of a failed invocation, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error_code: Option<ProtocolErrorCode>,
    /// Broad classification of a failed invocation, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error_category: Option<ResultErrorCategory>,
    /// Standardized process status reported by the producer, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exit_code: Option<CiExitCode>,
    /// Wall-clock time for this invocation in milliseconds, when measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("maximum" = u64::MAX))]
    duration_ms: Option<u64>,
    /// Ordered visible text blocks when the response contains a refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content_blocks: Option<Vec<ResultContentBlock>>,
    /// Correlates the result with the user request that started this invocation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    query_id: Option<String>,
}

fn nullable<T: JsonSchema>(generator: &mut SchemaGenerator) -> Schema {
    Option::<T>::json_schema(generator)
}

fn structured_output_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({"type": ["object", "array", "null"]})
}
