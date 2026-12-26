//! 模型与工具 span 的内容属性：系统提示、工具定义、输入/输出消息、工具参数与结果。
//!
//! 只有内容捕获开启时才写入。正文先脱敏、再按 [`ContentCapture`] 的字符上限截断，
//! 发生截断时写入 `truncated=true`。系统提示和工具定义只在首次或内容变化时写全文，
//! 未变化时只写 SHA-256 哈希，方便定位缓存前缀断点。

use kiana_ai::types::{AssistantMessage, Context, Message, Tool, TranscriptContext};
use kiana_ai::utils::transcript::{get_current_system_prompt, get_current_tools};
use kiana_telemetry::{AttributeValue, ContentCapture, SpanAttributes};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::lifecycle::LifecycleState;

const SYSTEM_INSTRUCTIONS_KEY: &str = "gen_ai.system.instructions";
const SYSTEM_INSTRUCTIONS_HASH_KEY: &str = "gen_ai.system.instructions.sha256";
const TOOL_DEFINITIONS_KEY: &str = "gen_ai.tool.definitions";
const TOOL_DEFINITIONS_HASH_KEY: &str = "gen_ai.tool.definitions.sha256";
const INPUT_MESSAGES_KEY: &str = "gen_ai.input.messages";
const OUTPUT_MESSAGES_KEY: &str = "gen_ai.output.messages";
const TOOL_ARGUMENTS_KEY: &str = "gen_ai.tool.call.arguments";
const TOOL_RESULT_KEY: &str = "gen_ai.tool.call.result";
const TRUNCATED_KEY: &str = "truncated";

/// 模型请求开始时写入的内容属性（系统提示、工具定义、输入消息）。
pub(crate) fn api_start_attributes(
    capture: ContentCapture,
    context: &TranscriptContext,
    state: &mut LifecycleState,
) -> SpanAttributes {
    let mut attributes = SpanAttributes::new();
    if !capture.is_enabled() {
        return attributes;
    }
    let context = context.as_context();
    let system_prompt = system_prompt_text(context);
    insert_hashed_content(
        capture,
        &mut attributes,
        SYSTEM_INSTRUCTIONS_KEY,
        SYSTEM_INSTRUCTIONS_HASH_KEY,
        &system_prompt,
        &mut state.system_prompt_hash,
    );
    let tools = current_tools(context);
    if !tools.is_empty() {
        let tools_text = stringify(&serde_json::to_value(&tools).unwrap_or(Value::Null));
        insert_hashed_content(
            capture,
            &mut attributes,
            TOOL_DEFINITIONS_KEY,
            TOOL_DEFINITIONS_HASH_KEY,
            &tools_text,
            &mut state.tool_definitions_hash,
        );
    }
    let input: Vec<&Message> = context
        .messages
        .iter()
        .filter(|message| !matches!(message, Message::System(_)))
        .collect();
    if !input.is_empty() {
        let input_text = stringify(&serde_json::to_value(&input).unwrap_or(Value::Null));
        insert_content(capture, &mut attributes, INPUT_MESSAGES_KEY, &input_text);
    }
    attributes
}

/// 模型请求结束时写入的输出消息。
pub(crate) fn api_output_attributes(
    capture: ContentCapture,
    assistant: &AssistantMessage,
) -> SpanAttributes {
    let mut attributes = SpanAttributes::new();
    if !capture.is_enabled() {
        return attributes;
    }
    let output = json!([{ "role": "assistant", "content": &assistant.content }]);
    insert_content(
        capture,
        &mut attributes,
        OUTPUT_MESSAGES_KEY,
        &stringify(&output),
    );
    attributes
}

/// 工具开始执行时的参数属性。
pub(crate) fn tool_arguments_attributes(capture: ContentCapture, args: &Value) -> SpanAttributes {
    let mut attributes = SpanAttributes::new();
    if capture.is_enabled() {
        insert_content(
            capture,
            &mut attributes,
            TOOL_ARGUMENTS_KEY,
            &stringify(args),
        );
    }
    attributes
}

/// 工具结束时的结果属性（失败结果同样写入，正文仍会脱敏）。
pub(crate) fn tool_result_attributes(capture: ContentCapture, result: &Value) -> SpanAttributes {
    let mut attributes = SpanAttributes::new();
    if capture.is_enabled() {
        insert_content(
            capture,
            &mut attributes,
            TOOL_RESULT_KEY,
            &stringify(result),
        );
    }
    attributes
}

fn system_prompt_text(context: &Context) -> String {
    let prompt = get_current_system_prompt(&context.messages);
    if !prompt.is_empty() {
        return prompt;
    }
    context.system_prompt.clone().unwrap_or_default()
}

fn current_tools(context: &Context) -> Vec<Tool> {
    let tools = get_current_tools(&context.messages);
    if !tools.is_empty() {
        return tools;
    }
    context.tools.clone().unwrap_or_default()
}

fn stringify(value: &Value) -> String {
    kiana_json::stringify_native(value)
}

fn insert_content(capture: ContentCapture, attributes: &mut SpanAttributes, key: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    let scrubbed = capture.scrub(text);
    if let Some((prefix, truncated)) = capture.capture(&scrubbed) {
        attributes.insert(key.to_string(), AttributeValue::String(prefix.to_owned()));
        if truncated {
            attributes.insert(TRUNCATED_KEY.to_string(), AttributeValue::Boolean(true));
        }
    }
}

fn insert_hashed_content(
    capture: ContentCapture,
    attributes: &mut SpanAttributes,
    key: &str,
    hash_key: &str,
    text: &str,
    last_hash: &mut Option<String>,
) {
    if text.is_empty() {
        return;
    }
    let hash = sha256_hex(text);
    attributes.insert(hash_key.to_string(), AttributeValue::String(hash.clone()));
    if last_hash.as_deref() == Some(hash.as_str()) {
        return;
    }
    insert_content(capture, attributes, key, text);
    *last_hash = Some(hash);
}

fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hex::encode(hasher.finalize())
}
