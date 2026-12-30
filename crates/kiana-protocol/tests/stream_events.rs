use kiana_protocol::ProtocolErrorCode;
use kiana_protocol::event::{
    AssistantStreamEvent, CondensationEvent, CondensationPhase, StreamEvent, SubagentEventKind,
    WorkEventKind,
};
use kiana_protocol::jsonl::serialize_json_line;
use serde::Deserialize;
use serde_json::{Value, json};

fn round_trip(line: &str) -> StreamEvent {
    let decoded: StreamEvent = serde_json::from_str(line)
        .unwrap_or_else(|_| panic!("input line must decode to StreamEvent"));
    let encoded = serialize_json_line(
        &serde_json::to_value(&decoded)
            .unwrap_or_else(|_| panic!("decoded StreamEvent must serialize to JSON")),
    );
    assert_eq!(
        serde_json::from_str::<Value>(&encoded)
            .unwrap_or_else(|_| panic!("encoded event line must be valid JSON")),
        serde_json::from_str::<Value>(line)
            .unwrap_or_else(|_| panic!("input event line must be valid JSON"))
    );
    assert_eq!(
        serde_json::from_str::<StreamEvent>(&encoded)
            .unwrap_or_else(|_| panic!("encoded line must decode back to StreamEvent")),
        decoded
    );
    decoded
}

#[test]
fn session_run_and_turn_events_use_the_existing_wire_tags() {
    assert!(matches!(
        round_trip(r#"{"type":"session","version":3,"id":"s","timestamp":"2026-11-08T10:50:03.993Z","cwd":"/repo"}"#),
        StreamEvent::SessionHeader { id, .. } if id == "s"
    ));
    assert!(matches!(
        round_trip(r#"{"type":"agent_start"}"#),
        StreamEvent::RunStart { .. }
    ));
    assert!(matches!(
        round_trip(r#"{"type":"agent_end","messages":[],"willRetry":false}"#),
        StreamEvent::RunEnd {
            will_retry: false,
            ..
        }
    ));
    assert!(matches!(
        round_trip(r#"{"type":"agent_settled","aborted":true}"#),
        StreamEvent::RunSettled { aborted: true, .. }
    ));
    assert!(matches!(
        round_trip(r#"{"type":"turn_start","query_id":"q"}"#),
        StreamEvent::TurnStart { context } if context.query_id.as_deref() == Some("q")
    ));
    assert!(matches!(
        round_trip(r#"{"type":"turn_end","message":{"role":"assistant"},"toolResults":[]}"#),
        StreamEvent::TurnEnd { tool_results, .. } if tool_results.is_empty()
    ));
}

#[test]
fn text_and_thinking_deltas_round_trip_standalone_and_inside_message_update() {
    assert!(matches!(
        round_trip(r#"{"type":"text_delta","delta":"中文\n","query_id":"q","timestamp_ms":2}"#),
        StreamEvent::TextDelta { delta, context } if delta == "中文\n" && context.timestamp_ms == Some(2)
    ));
    assert!(matches!(
        round_trip(r#"{"type":"thinking_delta","delta":"thinking","subagent_run_id":"r"}"#),
        StreamEvent::ThinkingDelta { delta, context }
            if delta == "thinking" && context.subagent_run_id.as_deref() == Some("r")
    ));
    assert!(matches!(
        round_trip(r#"{"type":"message_update","usage":{"cost":{"total":1}},"assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"text"}}"#),
        StreamEvent::MessageUpdate {
            assistant_message_event: AssistantStreamEvent::TextDelta { content_index: 0, delta, .. }, ..
        } if delta == "text"
    ));
    assert!(matches!(
        round_trip(r#"{"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":1,"delta":"thought"}}"#),
        StreamEvent::MessageUpdate {
            assistant_message_event: AssistantStreamEvent::ThinkingDelta { content_index: 1, delta, .. }, ..
        } if delta == "thought"
    ));
}

#[test]
fn message_update_preserves_cache_read_evidence() {
    let event = round_trip(concat!(
        r#"{"type":"message_update","usage":{"cacheRead":0,"cacheReadEvidence":{"reportedRead":0,"reportedPrompt":1000,"reportedRequests":1,"unreportedRequests":1,"legacyUnknown":true}},"#,
        r#""assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"text"}}"#,
    ));
    assert!(
        matches!(event, StreamEvent::MessageUpdate { usage: Some(usage), .. }
        if usage["cacheReadEvidence"]["reportedRequests"] == 1
            && usage["cacheReadEvidence"]["legacyUnknown"] == true)
    );
}

#[test]
fn tool_subagent_usage_and_work_events_round_trip() {
    assert!(matches!(
        round_trip(r#"{"type":"tool_execution_start","toolCallId":"t","toolName":"read","args":{"path":"x"},"parentToolCallId":"p"}"#),
        StreamEvent::ToolStart { tool_name, .. } if tool_name == "read"
    ));
    assert!(matches!(
        round_trip(
            r#"{"type":"tool_execution_update","toolCallId":"t","toolName":"read","args":{},"partialResult":{"chunk":"a"},"elapsedMs":20}"#
        ),
        StreamEvent::ToolProgress {
            elapsed_ms: Some(20),
            ..
        }
    ));
    assert!(matches!(
        round_trip(
            r#"{"type":"tool_execution_end","toolCallId":"t","toolName":"read","result":null,"isError":false,"durationMs":20.5}"#
        ),
        StreamEvent::ToolEnd {
            is_error: false,
            ..
        }
    ));
    assert!(matches!(
        round_trip(
            r#"{"type":"subagent_event","runId":"sub","kind":"progress","elapsedMs":30,"message":"working"}"#
        ),
        StreamEvent::SubagentEvent {
            kind: SubagentEventKind::Progress { elapsed_ms: 30, .. },
            ..
        }
    ));
    assert!(matches!(
        round_trip(r#"{"type":"usage_update","provider":"local","model":"fake","usage":{"input":1,"output":2,"cacheRead":0,"cacheWrite":0,"totalTokens":3,"cost":0.1}}"#),
        StreamEvent::UsageUpdate { usage, .. } if usage.total_tokens == 3
    ));
    assert!(matches!(
        round_trip(r#"{"type":"work_event","protocol":1,"seq":2,"atMs":1700000000000,"workId":42,"runId":"run-42","planId":"plan-一","kind":"started","profile":"review"}"#),
        StreamEvent::WorkEvent { event, .. }
            if event.work_id == 42 && matches!(&event.kind, WorkEventKind::Started { profile } if profile == "review")
    ));
}

#[test]
fn init_and_retry_events_expose_version_and_structured_error() {
    assert!(matches!(
        round_trip(concat!(
            r#"{"type":"system_init","protocol_version":"1.0","supported_versions":{"min":"1.0","max":"1.0"},"#,
            r#""capabilities":{"multimodal_input":false,"work_events":true,"subagent_events":false,"structured_output":true,"experimental":false},"#,
            r#""max_line_bytes":1024,"query_id":"q"}"#,
        )),
        StreamEvent::SystemInit { initialize, context, metadata }
            if initialize.protocol_version == "1.0"
                && initialize.capabilities.work_events
                && context.query_id.as_deref() == Some("q")
                && metadata.session_id.is_none()
    ));
    assert!(matches!(
        round_trip(concat!(
            r#"{"type":"api_retry","attempt":1,"maxAttempts":3,"willRetry":true,"#,
            r#""error":{"code":"rate_limited","message":"Try later","retryable":true,"retry_after_ms":1000,"http_status":429}}"#,
        )),
        StreamEvent::ApiRetry { error, will_retry: true, .. }
            if error.code == ProtocolErrorCode::RateLimited && error.retry_after_ms == Some(1000)
    ));
}

#[test]
fn handshake_and_cancellation_events_carry_session_context_and_request_id() {
    assert!(matches!(
        round_trip(concat!(
            r#"{"type":"system_init","protocol_version":"1.0","supported_versions":{"min":"1.0","max":"1.0"},"#,
            r#""capabilities":{"multimodal_input":false,"work_events":true,"subagent_events":false,"structured_output":true,"experimental":false},"#,
            r#""max_line_bytes":1024,"session_id":"s","cwd":"/repo","model":"fake","permission_mode":"ask","tools":["read"],"kiana_version":"1.0.0"}"#,
        )),
        StreamEvent::SystemInit { metadata, .. }
            if metadata.session_id.as_deref() == Some("s")
                && metadata.tools.as_deref().is_some_and(|tools| tools == ["read"])
    ));
    let canonical =
        round_trip(r#"{"type":"control_cancel_request","request_id":"req_0","query_id":"q"}"#);
    assert!(matches!(
        &canonical,
        StreamEvent::ControlCancelRequest { request_id, .. } if request_id == "req_0"
    ));
    assert_eq!(
        serde_json::from_str::<StreamEvent>(
            r#"{"type":"control_cancel_request","requestId":"req_0","queryId":"q"}"#
        )
        .expect("cancellation events must accept requestId and queryId"),
        canonical
    );
    assert_eq!(
        serde_json::from_str::<StreamEvent>(
            r#"{"type":"control_cancel_request","request_id":"req_0","requestId":"ignored","queryId":"q"}"#
        )
        .expect("cancellation events may carry both canonical and aliased request IDs"),
        canonical
    );
}

#[test]
fn runtime_wire_fixture_decodes_to_known_stream_events() {
    // This fixture includes projected reference cases from rpc-print and the remaining
    // session and assistant event shapes declared by the runtime.
    for line in include_str!("golden/stream_events.jsonl").lines() {
        assert!(
            !matches!(
                round_trip(line),
                StreamEvent::Unknown { .. }
                    | StreamEvent::MessageUpdate {
                        assistant_message_event: AssistantStreamEvent::Unknown { .. },
                        ..
                    }
            ),
            "unmodeled runtime line: {line}"
        );
    }
}

#[test]
fn projected_high_frequency_events_expose_consumer_fields() {
    assert!(matches!(
        round_trip(r#"{"type":"message_update","assistantMessageEvent":{"type":"toolcall_start","contentIndex":2,"id":"call_1","toolName":"read"}}"#),
        StreamEvent::MessageUpdate {
            assistant_message_event: AssistantStreamEvent::ToolCallStart {
                content_index: 2, id, tool_name, ..
            }, ..
        } if id == "call_1" && tool_name == "read"
    ));
    assert!(matches!(
        round_trip(r#"{"type":"permission_requested","toolName":"bash","action":"execute","summary":"[REDACTED]","target":"bash","reason":"ask","approvalId":"p"}"#),
        StreamEvent::PermissionRequested { approval_id: Some(id), summary, .. }
            if id == "p" && summary == "[REDACTED]"
    ));
    assert!(matches!(
        round_trip(
            r#"{"type":"condensation","event":{"phase":"settled","beforeTokens":27,"afterTokens":20,"savedTokens":7,"elapsedMs":3000}}"#
        ),
        StreamEvent::Condensation {
            event: CondensationEvent {
                phase: CondensationPhase::Settled,
                saved_tokens: 7,
                ..
            },
            ..
        }
    ));
}

#[test]
fn future_events_preserve_the_original_object_and_malformed_known_events_fail() {
    let line = r#"{"requestId":"keep","type":"new_event","raw":{"type":"text_delta","args":[null,1,"文本"]},"event_type":"also keep"}"#;
    let StreamEvent::Unknown { event_type, raw } = round_trip(line) else {
        panic!("expected an unknown event");
    };
    assert_eq!(event_type, "new_event");
    assert_eq!(serialize_json_line(&raw), format!("{line}\n"));

    let unknown_nested = r#"{"type":"message_update","assistantMessageEvent":{"type":"future_start","extra":[1,2]}}"#;
    assert!(matches!(
        round_trip(unknown_nested),
        StreamEvent::MessageUpdate {
            assistant_message_event: AssistantStreamEvent::Unknown { event_type, .. }, ..
        } if event_type == "future_start"
    ));

    for malformed in [
        "[]",
        r#"{"type":3}"#,
        r#"{"type":"text_delta","delta":3}"#,
        r#"{"type":"control_cancel_request"}"#,
        r#"{"type":"control_cancel_request","request_id":42,"requestId":"ignored"}"#,
        r#"{"type":"work_event","kind":"started"}"#,
        r#"{"type":"permission_requested","summary":"missing fields"}"#,
        r#"{"type":"message_update","assistantMessageEvent":{"type":0}}"#,
        r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"missing index"}}"#,
        r#"{"type":"message_update","assistantMessageEvent":{"type":"toolcall_start","contentIndex":0,"id":"missing name"}}"#,
    ] {
        assert!(
            serde_json::from_str::<StreamEvent>(malformed).is_err(),
            "{malformed}"
        );
    }

    let wrong_tag = StreamEvent::Unknown {
        event_type: "future".into(),
        raw: json!({"type":"text_delta", "delta":"already typed"}),
    };
    assert!(serde_json::to_value(wrong_tag).is_err());
}

#[test]
fn direct_event_deserialization_requires_string_tags() {
    assert!(StreamEvent::deserialize(json!({"type": 3})).is_err());
    assert!(AssistantStreamEvent::deserialize(json!({"type": 0})).is_err());
}
