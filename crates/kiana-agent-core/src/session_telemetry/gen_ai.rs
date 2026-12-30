//! OpenTelemetry GenAI 语义约定的字段映射（集中在本文件）。
//!
//! 对照版本：`open-telemetry/semantic-conventions-genai` 的 2026-12-23 版
//! （Development 阶段，字段仍可能调整）。升级约定时先改这里，再同步本文件末尾的
//! 逐字段测试；其它模块只引用这里的常量与构造函数，不直接拼 `gen_ai.*` 字段名。
//!
//! Kiana 自己的扩展字段（约定里没有或尚未标准化的）也放在这里并注明来源：
//! - `kiana.conversation.parent_id`：子代理会话指向父会话；
//! - `kiana.work.id` / `kiana.work.run_id`：Work 请求的工单编号与运行编号
//!   （沿用 `subagent/work_store.rs` 提交 span 的命名；普通会话不写）；
//! - `kiana.api.ttft_ms`：首 token 延迟的旧属性，保留一个版本做过渡，计划下个版本移除。

use kiana_ai::types::Usage;
use kiana_telemetry::{AttributeValue, SpanAttributes};

use super::{ApiCallRecord, ToolCallRecord};

/// 本文件对照的 GenAI 语义约定版本。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const CONVENTION_VERSION: &str = "2026-12-23";

// -- GenAI span 属性名（2026-12-23 版） ---------------------------------------

pub(crate) const OPERATION_NAME: &str = "gen_ai.operation.name";
pub(crate) const AGENT_NAME: &str = "gen_ai.agent.name";
pub(crate) const PROVIDER_NAME: &str = "gen_ai.provider.name";
pub(crate) const REQUEST_MODEL: &str = "gen_ai.request.model";
pub(crate) const RESPONSE_MODEL: &str = "gen_ai.response.model";
/// 结束原因数组（字符串数组）。
pub(crate) const RESPONSE_FINISH_REASONS: &str = "gen_ai.response.finish_reasons";
/// 输入 token 总数，**含**缓存命中与缓存写入（`input + cache_read + cache_write`）。
pub(crate) const USAGE_INPUT_TOKENS: &str = "gen_ai.usage.input_tokens";
pub(crate) const USAGE_OUTPUT_TOKENS: &str = "gen_ai.usage.output_tokens";
pub(crate) const USAGE_CACHE_READ_INPUT_TOKENS: &str = "gen_ai.usage.cache_read.input_tokens";
/// 缓存写入输入 token（旧名 `gen_ai.usage.cache_creation.input_tokens` 已按约定改名）。
pub(crate) const USAGE_CACHE_WRITE_INPUT_TOKENS: &str = "gen_ai.usage.cache_write.input_tokens";
/// 推理 token（`output` 的子集）。
pub(crate) const USAGE_REASONING_OUTPUT_TOKENS: &str = "gen_ai.usage.reasoning.output_tokens";
pub(crate) const CONVERSATION_ID: &str = "gen_ai.conversation.id";
pub(crate) const TOOL_NAME: &str = "gen_ai.tool.name";
pub(crate) const TOOL_CALL_ID: &str = "gen_ai.tool.call.id";

// 内容捕获属性。
pub(crate) const SYSTEM_INSTRUCTIONS: &str = "gen_ai.system.instructions";
pub(crate) const SYSTEM_INSTRUCTIONS_SHA256: &str = "gen_ai.system.instructions.sha256";
pub(crate) const TOOL_DEFINITIONS: &str = "gen_ai.tool.definitions";
pub(crate) const TOOL_DEFINITIONS_SHA256: &str = "gen_ai.tool.definitions.sha256";
pub(crate) const INPUT_MESSAGES: &str = "gen_ai.input.messages";
pub(crate) const OUTPUT_MESSAGES: &str = "gen_ai.output.messages";
pub(crate) const TOOL_CALL_ARGUMENTS: &str = "gen_ai.tool.call.arguments";
pub(crate) const TOOL_CALL_RESULT: &str = "gen_ai.tool.call.result";

/// 错误类型（约定通用属性）。
pub(crate) const ERROR_TYPE: &str = "error.type";

// -- Kiana 扩展属性 ----------------------------------------------------------

/// 子代理会话的父会话编号。
pub(crate) const CONVERSATION_PARENT_ID: &str = "kiana.conversation.parent_id";
/// Work 请求的工单编号；普通会话不写。
pub(crate) const WORK_ID: &str = "kiana.work.id";
/// Work 请求的运行编号；普通会话不写。
pub(crate) const WORK_RUN_ID: &str = "kiana.work.run_id";
/// 首 token 延迟（毫秒）。保留一个版本做过渡，计划在下个版本移除；
/// 新查询请用指标 `gen_ai.client.inference.time_to_first_chunk`（单位毫秒）。
pub(crate) const LEGACY_TTFT_MS: &str = "kiana.api.ttft_ms";

/// `gen_ai.client.inference.time_to_first_chunk` 直方图的单位。
pub(crate) const TIME_TO_FIRST_CHUNK_UNIT: &str = "ms";

/// 输入 token 总数：净输入 + 缓存命中 + 缓存写入。
pub(crate) fn total_input_tokens(usage: &Usage) -> u64 {
    usage
        .input
        .saturating_add(usage.cache_read)
        .saturating_add(usage.cache_write)
}

/// `invoke_agent` 根 span 的属性。
pub(crate) fn invoke_agent_attributes(agent_name: &str) -> SpanAttributes {
    let mut attributes = SpanAttributes::new();
    attributes.insert(
        OPERATION_NAME.into(),
        AttributeValue::String("invoke_agent".into()),
    );
    attributes.insert(
        AGENT_NAME.into(),
        AttributeValue::String(agent_name.to_string()),
    );
    attributes
}

/// 一轮的 span（`kiana.session.turn`）属性。
pub(crate) fn turn_attributes(turn_index: u64, model: &str) -> SpanAttributes {
    let mut attributes = SpanAttributes::new();
    attributes.insert(
        OPERATION_NAME.into(),
        AttributeValue::String("session_turn".into()),
    );
    attributes.insert(
        "kiana.turn.index".into(),
        AttributeValue::Number(turn_index as f64),
    );
    if !model.is_empty() {
        attributes.insert(
            REQUEST_MODEL.into(),
            AttributeValue::String(model.to_string()),
        );
    }
    attributes
}

/// 模型请求开始时 `chat <model>` span 的属性。
pub(crate) fn chat_start_attributes(provider: &str, model: &str) -> SpanAttributes {
    let mut attributes = SpanAttributes::new();
    attributes.insert(OPERATION_NAME.into(), AttributeValue::String("chat".into()));
    attributes.insert(
        PROVIDER_NAME.into(),
        AttributeValue::String(provider.to_string()),
    );
    attributes.insert(
        REQUEST_MODEL.into(),
        AttributeValue::String(model.to_string()),
    );
    attributes
}

/// 模型请求结束时补到 `chat <model>` span 上的属性。
pub(crate) fn api_call_attributes(record: &ApiCallRecord) -> SpanAttributes {
    let mut attributes = chat_start_attributes(&record.provider, &record.model);
    if let Some(response_model) = &record.response_model {
        attributes.insert(
            RESPONSE_MODEL.into(),
            AttributeValue::String(response_model.clone()),
        );
    }
    if let Some(stop_reason) = &record.stop_reason {
        attributes.insert(
            RESPONSE_FINISH_REASONS.into(),
            AttributeValue::StringArray(vec![stop_reason.clone()]),
        );
    }
    attributes.insert(
        USAGE_INPUT_TOKENS.into(),
        AttributeValue::Number(total_input_tokens(&record.usage) as f64),
    );
    attributes.insert(
        USAGE_OUTPUT_TOKENS.into(),
        AttributeValue::Number(record.usage.output as f64),
    );
    if let Some(reasoning) = record.usage.reasoning {
        attributes.insert(
            USAGE_REASONING_OUTPUT_TOKENS.into(),
            AttributeValue::Number(reasoning as f64),
        );
    }
    attributes.insert(
        USAGE_CACHE_READ_INPUT_TOKENS.into(),
        AttributeValue::Number(record.usage.cache_read as f64),
    );
    attributes.insert(
        USAGE_CACHE_WRITE_INPUT_TOKENS.into(),
        AttributeValue::Number(record.usage.cache_write as f64),
    );
    attributes.insert(
        "kiana.api.duration_ms".into(),
        AttributeValue::Number(record.duration_ms),
    );
    if let Some(cost_source) = &record.cost_source {
        attributes.insert(
            "kiana.cost.source".into(),
            AttributeValue::String(cost_source.clone()),
        );
    }
    if let Some(ttft) = record.ttft_ms {
        // 过渡保留一个版本；新查询用 gen_ai.client.inference.time_to_first_chunk。
        attributes.insert(LEGACY_TTFT_MS.into(), AttributeValue::Number(ttft));
    }
    if let Some(ttfm) = record.ttfm_ms {
        attributes.insert("kiana.api.ttfm_ms".into(), AttributeValue::Number(ttfm));
    }
    if let Some(error_type) = &record.error_type {
        attributes.insert(
            ERROR_TYPE.into(),
            AttributeValue::String(error_type.clone()),
        );
    }
    attributes
}

/// 工具调用开始时的属性。
pub(crate) fn tool_initial_attributes(tool_name: &str, tool_call_id: &str) -> SpanAttributes {
    let mut attributes = SpanAttributes::new();
    attributes.insert(
        OPERATION_NAME.into(),
        AttributeValue::String("execute_tool".into()),
    );
    attributes.insert(
        TOOL_NAME.into(),
        AttributeValue::String(tool_name.to_string()),
    );
    attributes.insert(
        TOOL_CALL_ID.into(),
        AttributeValue::String(tool_call_id.to_string()),
    );
    attributes.insert(
        "kiana.tool.kind".into(),
        AttributeValue::String(kiana_telemetry::names::tool_kind(tool_name).to_string()),
    );
    attributes
}

/// 工具调用结束时的属性。
pub(crate) fn tool_call_attributes(record: &ToolCallRecord, kind: &str) -> SpanAttributes {
    let mut attributes = SpanAttributes::new();
    attributes.insert(
        OPERATION_NAME.into(),
        AttributeValue::String("execute_tool".into()),
    );
    attributes.insert(
        TOOL_NAME.into(),
        AttributeValue::String(record.tool_name.clone()),
    );
    attributes.insert(
        TOOL_CALL_ID.into(),
        AttributeValue::String(record.tool_call_id.clone()),
    );
    attributes.insert(
        "kiana.tool.kind".into(),
        AttributeValue::String(kind.to_string()),
    );
    attributes.insert(
        "kiana.tool.status".into(),
        AttributeValue::String(record.status.as_str().to_string()),
    );
    attributes.insert(
        "kiana.tool.duration_ms".into(),
        AttributeValue::Number(record.duration_ms),
    );
    if let Some(error_type) = &record.error_type {
        attributes.insert(
            "kiana.tool.error_type".into(),
            AttributeValue::String(error_type.clone()),
        );
        attributes.insert(
            ERROR_TYPE.into(),
            AttributeValue::String(error_type.clone()),
        );
    }
    attributes
}

/// 往每个 span 注入会话与 Work 上下文；已有同名属性时不覆盖。
///
/// - `gen_ai.conversation.id`：当前会话编号（顶层会话是 session id，子代理是子会话 id）；
/// - `kiana.conversation.parent_id`：仅子代理会话写，指向父会话；
/// - `kiana.work.id` / `kiana.work.run_id`：仅 Work 请求写，普通会话不写。
pub(crate) fn insert_context_attributes(
    attributes: &mut SpanAttributes,
    conversation_id: Option<&str>,
    parent_conversation_id: Option<&str>,
    work: Option<(&str, &str)>,
) {
    if let Some(conversation_id) = conversation_id {
        attributes
            .entry(CONVERSATION_ID.to_string())
            .or_insert_with(|| AttributeValue::String(conversation_id.to_string()));
    }
    if let Some(parent_conversation_id) = parent_conversation_id {
        attributes
            .entry(CONVERSATION_PARENT_ID.to_string())
            .or_insert_with(|| AttributeValue::String(parent_conversation_id.to_string()));
    }
    if let Some((work_id, run_id)) = work {
        attributes
            .entry(WORK_ID.to_string())
            .or_insert_with(|| AttributeValue::String(work_id.to_string()));
        attributes
            .entry(WORK_RUN_ID.to_string())
            .or_insert_with(|| AttributeValue::String(run_id.to_string()));
    }
}

#[cfg(test)]
mod tests;
