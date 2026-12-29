//! GenAI 语义约定映射的逐字段测试。

use super::*;
use crate::run_collector::ToolStatus;
use kiana_ai::types::UsageCost;

fn usage(input: u64, output: u64, cache_read: u64, cache_write: u64) -> Usage {
    Usage {
        input,
        output,
        cache_read,
        cache_write,
        cache_write1h: None,
        reasoning: None,
        total_tokens: input + output + cache_read + cache_write,
        cost: UsageCost::default(),
        cache_read_evidence: None,
        web_search_requests: 0,
    }
}

fn record(usage: Usage) -> ApiCallRecord {
    ApiCallRecord {
        provider: "anthropic".into(),
        model: "claude-sonnet-5-6".into(),
        response_model: None,
        duration_ms: 12.0,
        ttft_ms: None,
        ttfm_ms: None,
        usage,
        cost_source: None,
        stop_reason: None,
        error_type: None,
        error_message: None,
    }
}

#[test]
fn convention_version_is_pinned() {
    assert_eq!(CONVENTION_VERSION, "2026-12-23");
}

#[test]
fn input_tokens_include_cache_read_and_cache_write() {
    // 验收用例：净输入 100、缓存命中 900 → input_tokens=1000、cache_read=900。
    let attributes = api_call_attributes(&record(usage(100, 20, 900, 0)));
    assert_eq!(
        attributes.get(USAGE_INPUT_TOKENS),
        Some(&AttributeValue::Number(1000.0))
    );
    assert_eq!(
        attributes.get(USAGE_CACHE_READ_INPUT_TOKENS),
        Some(&AttributeValue::Number(900.0))
    );
    assert_eq!(
        attributes.get(USAGE_CACHE_WRITE_INPUT_TOKENS),
        Some(&AttributeValue::Number(0.0))
    );
}

#[test]
fn cache_write_uses_the_renamed_field() {
    let attributes = api_call_attributes(&record(usage(100, 20, 900, 50)));
    assert_eq!(
        attributes.get(USAGE_INPUT_TOKENS),
        Some(&AttributeValue::Number(1050.0))
    );
    assert_eq!(
        attributes.get(USAGE_CACHE_WRITE_INPUT_TOKENS),
        Some(&AttributeValue::Number(50.0))
    );
    assert!(!attributes.contains_key("gen_ai.usage.cache_creation.input_tokens"));
}

#[test]
fn finish_reasons_is_a_string_array() {
    let mut call = record(usage(1, 1, 0, 0));
    call.stop_reason = Some("tool_use".into());
    let attributes = api_call_attributes(&call);
    assert_eq!(
        attributes.get(RESPONSE_FINISH_REASONS),
        Some(&AttributeValue::StringArray(vec!["tool_use".into()]))
    );

    let attributes = api_call_attributes(&record(usage(1, 1, 0, 0)));
    assert!(!attributes.contains_key(RESPONSE_FINISH_REASONS));
}

#[test]
fn reasoning_tokens_are_written_only_when_reported() {
    let mut with_reasoning = record(usage(10, 40, 0, 0));
    with_reasoning.usage.reasoning = Some(25);
    let attributes = api_call_attributes(&with_reasoning);
    assert_eq!(
        attributes.get(USAGE_REASONING_OUTPUT_TOKENS),
        Some(&AttributeValue::Number(25.0))
    );
    assert_eq!(
        attributes.get(USAGE_OUTPUT_TOKENS),
        Some(&AttributeValue::Number(40.0))
    );

    let attributes = api_call_attributes(&record(usage(10, 40, 0, 0)));
    assert!(!attributes.contains_key(USAGE_REASONING_OUTPUT_TOKENS));
}

#[test]
fn model_fields_and_legacy_ttft_attribute_are_preserved() {
    let mut record = record(usage(10, 5, 0, 0));
    record.response_model = Some("claude-sonnet-5-6-20261201".into());
    record.ttft_ms = Some(18.5);
    record.ttfm_ms = Some(42.0);
    record.cost_source = Some("canonical".into());
    record.error_type = Some("api_error".into());
    let attributes = api_call_attributes(&record);
    assert_eq!(
        attributes.get(OPERATION_NAME),
        Some(&AttributeValue::String("chat".into()))
    );
    assert_eq!(
        attributes.get(PROVIDER_NAME),
        Some(&AttributeValue::String("anthropic".into()))
    );
    assert_eq!(
        attributes.get(REQUEST_MODEL),
        Some(&AttributeValue::String("claude-sonnet-5-6".into()))
    );
    assert_eq!(
        attributes.get(RESPONSE_MODEL),
        Some(&AttributeValue::String("claude-sonnet-5-6-20261201".into()))
    );
    assert_eq!(
        attributes.get(LEGACY_TTFT_MS),
        Some(&AttributeValue::Number(18.5))
    );
    assert_eq!(
        attributes.get(ERROR_TYPE),
        Some(&AttributeValue::String("api_error".into()))
    );
}

#[test]
fn invoke_agent_turn_and_chat_start_fields() {
    let attributes = invoke_agent_attributes("kiana");
    assert_eq!(
        attributes.get(OPERATION_NAME),
        Some(&AttributeValue::String("invoke_agent".into()))
    );
    assert_eq!(
        attributes.get(AGENT_NAME),
        Some(&AttributeValue::String("kiana".into()))
    );

    let attributes = turn_attributes(3, "gpt-5");
    assert_eq!(
        attributes.get(OPERATION_NAME),
        Some(&AttributeValue::String("session_turn".into()))
    );
    assert_eq!(
        attributes.get("kiana.turn.index"),
        Some(&AttributeValue::Number(3.0))
    );
    assert_eq!(
        attributes.get(REQUEST_MODEL),
        Some(&AttributeValue::String("gpt-5".into()))
    );
    let attributes = turn_attributes(0, "");
    assert!(!attributes.contains_key(REQUEST_MODEL));

    let attributes = chat_start_attributes("openai", "gpt-5");
    assert_eq!(
        attributes.get(OPERATION_NAME),
        Some(&AttributeValue::String("chat".into()))
    );
    assert_eq!(
        attributes.get(PROVIDER_NAME),
        Some(&AttributeValue::String("openai".into()))
    );
    assert_eq!(
        attributes.get(REQUEST_MODEL),
        Some(&AttributeValue::String("gpt-5".into()))
    );
}

#[test]
fn tool_attributes_cover_start_and_end() {
    let attributes = tool_initial_attributes("bash", "call-1");
    assert_eq!(
        attributes.get(OPERATION_NAME),
        Some(&AttributeValue::String("execute_tool".into()))
    );
    assert_eq!(
        attributes.get(TOOL_NAME),
        Some(&AttributeValue::String("bash".into()))
    );
    assert_eq!(
        attributes.get(TOOL_CALL_ID),
        Some(&AttributeValue::String("call-1".into()))
    );
    assert_eq!(
        attributes.get("kiana.tool.kind"),
        Some(&AttributeValue::String("builtin".into()))
    );

    let record = ToolCallRecord {
        tool_name: "bash".into(),
        tool_call_id: "call-1".into(),
        status: ToolStatus::Error,
        duration_ms: 8.0,
        error_type: Some("tool_failed".into()),
    };
    let attributes = tool_call_attributes(&record, "bash");
    assert_eq!(
        attributes.get(TOOL_NAME),
        Some(&AttributeValue::String("bash".into()))
    );
    assert_eq!(
        attributes.get(ERROR_TYPE),
        Some(&AttributeValue::String("tool_failed".into()))
    );
    assert_eq!(
        attributes.get("kiana.tool.status"),
        Some(&AttributeValue::String("error".into()))
    );
}

#[test]
fn context_attributes_carry_conversation_and_work_ids() {
    let mut attributes = SpanAttributes::new();
    insert_context_attributes(
        &mut attributes,
        Some("child"),
        Some("parent"),
        Some(("42", "run-1")),
    );
    assert_eq!(
        attributes.get(CONVERSATION_ID),
        Some(&AttributeValue::String("child".into()))
    );
    assert_eq!(
        attributes.get(CONVERSATION_PARENT_ID),
        Some(&AttributeValue::String("parent".into()))
    );
    assert_eq!(
        attributes.get(WORK_ID),
        Some(&AttributeValue::String("42".into()))
    );
    assert_eq!(
        attributes.get(WORK_RUN_ID),
        Some(&AttributeValue::String("run-1".into()))
    );
}

#[test]
fn ordinary_sessions_do_not_write_work_attributes() {
    let mut attributes = SpanAttributes::new();
    insert_context_attributes(&mut attributes, Some("main"), None, None);
    assert_eq!(
        attributes.get(CONVERSATION_ID),
        Some(&AttributeValue::String("main".into()))
    );
    assert!(!attributes.contains_key(CONVERSATION_PARENT_ID));
    assert!(!attributes.contains_key(WORK_ID));
    assert!(!attributes.contains_key(WORK_RUN_ID));
}

#[test]
fn existing_context_attributes_are_not_overwritten() {
    let mut attributes = SpanAttributes::new();
    attributes.insert(
        CONVERSATION_ID.into(),
        AttributeValue::String("explicit".into()),
    );
    insert_context_attributes(&mut attributes, Some("main"), None, None);
    assert_eq!(
        attributes.get(CONVERSATION_ID),
        Some(&AttributeValue::String("explicit".into()))
    );
}
