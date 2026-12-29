//! 会话级结构化输出工具、schema 校验以及单次调用的结果。

use super::*;
use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture, ToolExecutionMode,
};
use kiana_ai::types::{Tool, ToolCall};
use kiana_ai::utils::validation::{
    check_json_schema, collect_json_schema_errors, format_validation_path, validate_tool_arguments,
};
use kiana_protocol::result::PermissionDenial;
use serde_json::json;

pub const STRUCTURED_OUTPUT_TOOL_NAME: &str = "StructuredOutput";
pub const STRUCTURED_OUTPUT_MAX_ATTEMPTS: u32 = 5;
pub const STRUCTURED_OUTPUT_DESCRIPTION: &str = "Return structured output in the requested format";
pub const STRUCTURED_OUTPUT_PROMPT_SNIPPET: &str = "Use this tool to return your final response in the requested structured format. You MUST call this tool exactly once at the end of your response to provide the structured output.";
pub const STRUCTURED_OUTPUT_SUCCESS_TEXT: &str = "Structured output provided successfully";
pub const STRUCTURED_OUTPUT_REMINDER: &str =
    "You MUST call the StructuredOutput tool to complete this request. Call this tool now.";
pub const STRUCTURED_OUTPUT_MAX_RETRIES_ERROR: &str =
    "Error: Failed to provide valid structured output after 5 attempts";

/// 同一条 assistant 消息里一批工具调用的身份，用来判断拒绝是否发生在同一批。
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ToolBatchKey {
    /// assistant 消息里 toolCall 的 id，按出现顺序排列。
    pub(super) tool_call_ids: Vec<String>,
    pub(super) timestamp: i64,
    pub(super) response_id: Option<String>,
}

/// 本批里被用户拒绝的那次调用，以及它在 assistant 消息中的位置。
#[derive(Clone)]
pub(super) struct RejectedToolBatch {
    pub(super) key: ToolBatchKey,
    pub(super) tool_call_id: String,
    pub(super) tool_name: String,
    /// 1-based 步骤序号；找不到时为 1。
    pub(super) step: usize,
}

/// 从当前 assistant 消息提取批次身份。
pub(super) fn tool_batch_key(message: &AssistantMessage) -> ToolBatchKey {
    let tool_call_ids = message
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantContentBlock::ToolCall(call) => Some(call.id.clone()),
            _ => None,
        })
        .collect();
    ToolBatchKey {
        tool_call_ids,
        timestamp: message.timestamp,
        response_id: message.response_id.clone(),
    }
}

#[derive(Default)]
pub(super) struct InvocationState {
    pub(super) permission_denials: Vec<PermissionDenial>,
    pub(super) permission_interrupted: bool,
    pub(super) last_stop_reason: Option<StopReason>,
    pub(super) last_assistant: Option<kiana_ai::types::AssistantMessage>,
    pub(super) structured_output: Option<JsonValue>,
    pub(super) invalid_attempts: u32,
    /// 最近一次进入 `before_tool_call` 时看到的工具批次。
    pub(super) current_batch: Option<ToolBatchKey>,
    /// 本批最近一次用户拒绝；换批或新 run 时清空。
    pub(super) rejected_batch: Option<RejectedToolBatch>,
}

impl InvocationState {
    pub(super) fn max_retries_exceeded(&self) -> bool {
        self.invalid_attempts >= STRUCTURED_OUTPUT_MAX_ATTEMPTS
    }
}

/// 检查输出 schema 的关键字类型、JS 正则以及引用范围。
pub fn validate_structured_output_schema(schema: &JsonValue) -> Result<(), String> {
    if !schema.is_object() {
        return Err("Invalid JSON schema: expected a JSON object".into());
    }
    validate_schema_node(schema)
}

fn invalid_keyword(keyword: &str) -> String {
    format!("Invalid JSON schema: invalid value for {keyword}")
}

fn validate_schema_node(schema: &JsonValue) -> Result<(), String> {
    if schema.is_boolean() {
        return Ok(());
    }
    let object = schema
        .as_object()
        .ok_or_else(|| "Invalid JSON schema: expected a schema object or boolean".to_string())?;
    for (keyword, value) in object {
        let valid = match keyword.as_str() {
            "$ref" | "$dynamicRef" | "$recursiveRef" => {
                if let Some(reference) = value.as_str() {
                    if !reference.starts_with('#') {
                        return Err("Invalid JSON schema: only local $ref is supported".into());
                    }
                    true
                } else {
                    false
                }
            }
            "type" => {
                valid_type(value)
                    || value.as_array().is_some_and(|types| {
                        !types.is_empty() && types.iter().all(valid_type) && distinct(types)
                    })
            }
            "required" => string_list(value),
            "enum" => value.as_array().is_some_and(|values| !values.is_empty()),
            "pattern" => {
                if let Some(pattern) = value.as_str() {
                    validate_pattern(pattern)?;
                    true
                } else {
                    false
                }
            }
            "properties" | "patternProperties" | "$defs" | "definitions" | "dependentSchemas" => {
                let entries = value.as_object().ok_or_else(|| invalid_keyword(keyword))?;
                for (name, child) in entries {
                    if keyword == "patternProperties" {
                        validate_pattern(name)?;
                    }
                    validate_schema_node(child)?;
                }
                true
            }
            "dependentRequired" => value
                .as_object()
                .is_some_and(|entries| entries.values().all(string_list)),
            "dependencies" => {
                let entries = value.as_object().ok_or_else(|| invalid_keyword(keyword))?;
                for child in entries.values() {
                    if !string_list(child) {
                        validate_schema_node(child)?;
                    }
                }
                true
            }
            "allOf" | "anyOf" | "oneOf" | "prefixItems" => {
                validate_schema_array(value, keyword)?;
                true
            }
            "items" if value.is_array() => {
                validate_schema_array(value, keyword)?;
                true
            }
            "items"
            | "additionalItems"
            | "additionalProperties"
            | "unevaluatedItems"
            | "unevaluatedProperties"
            | "propertyNames"
            | "contains"
            | "not"
            | "if"
            | "then"
            | "else"
            | "contentSchema" => {
                validate_schema_node(value)?;
                true
            }
            "minLength" | "maxLength" | "minItems" | "maxItems" | "minContains" | "maxContains"
            | "minProperties" | "maxProperties" => value
                .as_f64()
                .is_some_and(|number| number >= 0.0 && number.fract() == 0.0),
            "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" => value.is_number(),
            "multipleOf" => value.as_f64().is_some_and(|number| number > 0.0),
            "uniqueItems" | "readOnly" | "writeOnly" | "deprecated" => value.is_boolean(),
            "$schema" | "$id" | "$anchor" | "$dynamicAnchor" | "$comment" | "title"
            | "description" | "format" | "contentEncoding" | "contentMediaType" => {
                value.is_string()
            }
            "examples" => value.is_array(),
            _ => true,
        };
        if !valid {
            return Err(invalid_keyword(keyword));
        }
    }
    Ok(())
}

fn valid_type(value: &JsonValue) -> bool {
    matches!(
        value.as_str(),
        Some("null" | "boolean" | "object" | "array" | "number" | "integer" | "string")
    )
}

fn string_list(value: &JsonValue) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(JsonValue::is_string) && distinct(items))
}

fn distinct(values: &[JsonValue]) -> bool {
    let mut seen = HashSet::new();
    values.iter().all(|value| seen.insert(value.as_str()))
}

fn validate_schema_array(value: &JsonValue, keyword: &str) -> Result<(), String> {
    let children = value
        .as_array()
        .filter(|children| !children.is_empty())
        .ok_or_else(|| invalid_keyword(keyword))?;
    children.iter().try_for_each(validate_schema_node)
}

fn validate_pattern(pattern: &str) -> Result<(), String> {
    // 用空对象触发工具参数校验器的 JS 正则预检。字符串关键字不约束此对象。
    let tool = Tool {
        name: STRUCTURED_OUTPUT_TOOL_NAME.to_string(),
        description: String::new(),
        parameters: json!({ "pattern": pattern }),
        constrained_sampling: None,
    };
    let call = ToolCall {
        name: tool.name.clone(),
        ..Default::default()
    };
    validate_tool_arguments(&tool, &call)
        .map(|_| ())
        .map_err(|error| format!("Invalid JSON schema: {}", error.message))
}

pub(super) fn structured_output_description(schema: &JsonValue) -> String {
    format!(
        "{STRUCTURED_OUTPUT_DESCRIPTION}\n\nJSON schema: {}",
        kiana_json::js_object::stringify(schema)
    )
}

pub(super) fn create_structured_output_definition(
    schema: &JsonValue,
    core: Weak<Core>,
) -> ToolDefinition {
    let mut definition =
        kiana_tools::definition::create_tool_definition_from_agent_tool(AgentTool {
            name: STRUCTURED_OUTPUT_TOOL_NAME.to_string(),
            label: STRUCTURED_OUTPUT_TOOL_NAME.to_string(),
            description: structured_output_description(schema),
            parameters: json!({ "type": "object", "additionalProperties": true }),
            constrained_sampling: None,
            output_schema: None,
            prepare_arguments: None,
            execution_mode: Some(ToolExecutionMode::Sequential),
            replay: None,
            execute: Arc::new(StructuredOutputExecute { core }),
        });
    definition.prompt_snippet = Some(format!(
        "{STRUCTURED_OUTPUT_PROMPT_SNIPPET}\n\nJSON schema: {}",
        kiana_json::js_object::stringify(schema)
    ));
    definition
}

struct StructuredOutputExecute {
    core: Weak<Core>,
}

impl kiana_agent_core::AgentToolExecute for StructuredOutputExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: JsonValue,
        _signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            let Some(core) = self.core.upgrade() else {
                return Ok(output_result(
                    "Structured output session is unavailable",
                    true,
                    true,
                ));
            };
            let schema = core
                .structured_output_schema
                .as_ref()
                .expect("structured output schema");
            let mut state = lock(&core.invocation);
            if state.max_retries_exceeded() {
                return Ok(output_result(
                    STRUCTURED_OUTPUT_MAX_RETRIES_ERROR,
                    true,
                    true,
                ));
            }
            if state.structured_output.is_some() {
                return Ok(output_result(STRUCTURED_OUTPUT_SUCCESS_TEXT, false, true));
            }
            let errors = collect_json_schema_errors(schema, &params);
            if errors.is_empty() && check_json_schema(schema, &params) {
                state.structured_output = Some(params);
                return Ok(output_result(STRUCTURED_OUTPUT_SUCCESS_TEXT, false, true));
            }
            state.invalid_attempts += 1;
            let issues = if errors.is_empty() {
                "root: Unknown validation error".into()
            } else {
                errors
                    .iter()
                    .map(|error| format!("{}: {}", format_validation_path(error), error.message))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            Ok(output_result(
                format!("Output does not match required schema: {issues}"),
                true,
                state.max_retries_exceeded(),
            ))
        })
    }
}

fn output_result(
    text: impl Into<String>,
    is_error: bool,
    terminate: bool,
) -> AgentToolResult<JsonValue> {
    AgentToolResult {
        content: vec![text_content(text)],
        details: JsonValue::Null,
        structured_content: None,
        usage: None,
        is_error: is_error.then_some(true),
        terminate: terminate.then_some(true),
    }
}
