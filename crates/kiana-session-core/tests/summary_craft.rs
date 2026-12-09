use std::sync::{Arc, Mutex};

use kiana_agent_core::types::{AgentMessage, StreamFn};
use kiana_ai::event_stream::create_assistant_message_event_stream;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantMessageEvent, DoneReason, ImageContent,
    Message, StopReason, TextContent, ToolCall, ToolResultMessage, UserContent, UserContentBlock,
    UserMessage,
};
use kiana_session_core::compaction::CompactionPreparation;
use kiana_session_core::compaction::fallback::{FallbackConfig, build_fallback_result};
use kiana_session_core::compaction::pipeline::{
    CompactModelOptions, compact_with_structured_template,
};
use kiana_session_core::compaction::structured_summary::StructuredSummary;

const REQUEST: &str = "请生成两份中文测试报告";
const OBJECTIVE: &str = "生成第二份测试报告";
const HANDLE: &str = "artifact://report-1";
const TOOL_OUTCOME: &str = "核对完成：第二份报告待生成";

fn user(text: String) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        role: Default::default(),
        content: UserContent::Text(text),
        timestamp: 42,
    }))
}

fn prepare(
    messages_to_summarize: Vec<AgentMessage>,
    previous_summary: Option<String>,
) -> CompactionPreparation {
    CompactionPreparation {
        first_kept_entry_id: "tail".to_owned(),
        messages_to_summarize,
        turn_prefix_messages: Vec::new(),
        is_split_turn: false,
        tokens_before: 4_000,
        previous_summary,
        file_ops: Default::default(),
        settings: Default::default(),
    }
}

fn with_bulky_output() -> Vec<AgentMessage> {
    let request = AgentMessage::Standard(Message::User(UserMessage {
        role: Default::default(),
        content: UserContent::Blocks(vec![
            UserContentBlock::Text(TextContent {
                text: REQUEST.to_owned(),
                ..Default::default()
            }),
            UserContentBlock::Image(ImageContent {
                data: "never-copy-inline-image-data".to_owned(),
                mime_type: "image/png".to_owned(),
                ..Default::default()
            }),
        ]),
        timestamp: 42,
    }));
    let call = AgentMessage::Standard(Message::Assistant(AssistantMessage {
        content: vec![AssistantContentBlock::ToolCall(ToolCall {
            name: "test_report".to_owned(),
            id: "call_reports".to_owned(),
            ..Default::default()
        })],
        ..Default::default()
    }));
    let result = AgentMessage::Standard(Message::ToolResult(ToolResultMessage {
        role: Default::default(),
        tool_call_id: "call_reports".to_owned(),
        tool_name: "test_report".to_owned(),
        content: vec![UserContentBlock::Text(TextContent {
            text: format!(
                "生成第一份测试报告\n{}\n{HANDLE}，audio://notes file:///tmp/first.xml\n{}\n{TOOL_OUTCOME}",
                "待折叠的原始输出".repeat(400),
                "待折叠的原始输出".repeat(400)
            ),
            ..Default::default()
        })],
        details: Some(serde_json::json!({"attachment": "attachment://report-preview"})),
        usage: None,
        nested_calls: None,
        is_error: false,
        timestamp: 44,
        duration_ms: None,
    }));
    vec![request, call, result]
}

fn summarizer(reply: String) -> (CompactModelOptions, Arc<Mutex<Vec<String>>>) {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let capture = Arc::clone(&recorded);
    let stream_fn: StreamFn = Arc::new(move |_, context, _| {
        let user = context
            .as_context()
            .messages
            .iter()
            .find_map(|message| {
                if let Message::User(user) = message {
                    Some(user)
                } else {
                    None
                }
            })
            .expect("wrapped compaction input");
        let prompt = kiana_ai::utils::text::content_text_user_content(&user.content, "\n");
        capture.lock().unwrap().push(prompt);
        let reply = reply.clone();
        Box::pin(async move {
            let stream = create_assistant_message_event_stream();
            let _ = stream.push(AssistantMessageEvent::Done {
                reason: DoneReason::Stop,
                message: Box::new(AssistantMessage {
                    content: vec![AssistantContentBlock::Text(TextContent {
                        text: reply,
                        ..Default::default()
                    })],
                    stop_reason: StopReason::Stop,
                    ..Default::default()
                }),
            });
            Ok(stream)
        })
    });
    (
        CompactModelOptions {
            stream_fn: Some(stream_fn),
            ..Default::default()
        },
        recorded,
    )
}

#[tokio::test]
async fn chinese_summary_keeps_source_evidence_and_retires_superseded_objectives() {
    let first = prepare(with_bulky_output(), None);
    let (options, captured) = summarizer(format!(
        "## Objective\n生成测试报告\n## Open objectives\n- {OBJECTIVE}\n## Details\n- [msg:42/1] “{REQUEST}”"
    ));
    let first = compact_with_structured_template(&first, &options)
        .await
        .unwrap();
    assert!(first.summary.starts_with("TASK AS OF THIS BLOCK\n"));
    assert!(first.summary.contains("生成测试报告"));
    {
        let calls = captured.lock().unwrap();
        let prompt = &calls[0];
        for text in [
            "Keep Chinese conversations",
            "there is no anchor, paraphrase",
            "Do not reactivate completed",
            "[Source msg:42/1]",
            REQUEST,
            "test_report returned",
            TOOL_OUTCOME,
            "attachment://report-preview",
        ] {
            assert!(prompt.contains(text), "missing {text}");
        }
        assert!(!prompt.contains("never-copy-inline-image-data"));
    }

    let second = prepare(
        vec![user("先检查第一份报告".to_owned())],
        Some(first.summary),
    );
    let (options, _) = summarizer("## Objective\n检查第一份报告".to_owned());
    let second = compact_with_structured_template(&second, &options)
        .await
        .unwrap();
    let checkpoint = StructuredSummary::parse(&second.summary).unwrap();
    assert_eq!(checkpoint.open_objectives, [OBJECTIVE]);
    assert_eq!(checkpoint.media_handles.len(), 5);

    let third = prepare(
        vec![user("取消第二份报告".to_owned())],
        Some(second.summary),
    );
    let (options, _) = summarizer(format!(
        "## Objective\n检查第一份报告\n## Completed\n- Cancelled: {OBJECTIVE}"
    ));
    let third = compact_with_structured_template(&third, &options)
        .await
        .unwrap();
    let checkpoint = StructuredSummary::parse(&third.summary).unwrap();
    assert!(checkpoint.open_objectives.is_empty());
    assert!(!checkpoint.unfinished().contains(&OBJECTIVE));
}

#[tokio::test]
async fn wholly_translated_summary_recovers_in_chinese_without_compacting_to_english() {
    let mut messages = with_bulky_output();
    let (options, _) = summarizer("## Objective\nProduce two test reports".to_owned());
    let preparation = prepare(messages.clone(), None);
    let summary = compact_with_structured_template(&preparation, &options)
        .await
        .unwrap();
    assert!(summary.usage.is_none());
    assert!(summary.summary.contains(REQUEST));
    assert!(!summary.summary.contains("Produce two test reports"));

    messages.push(user("Use this English phrase in the report.".to_owned()));
    let multilingual = prepare(messages, None);
    assert!(
        compact_with_structured_template(&multilingual, &options)
            .await
            .unwrap()
            .usage
            .is_some()
    );
}

#[tokio::test]
async fn recovering_handles_preserves_unstructured_summary_prose() {
    let preparation = prepare(with_bulky_output(), None);
    let (options, _) = summarizer("第一份报告已完成".to_owned());
    let first = compact_with_structured_template(&preparation, &options)
        .await
        .unwrap();
    let follow_up = prepare(
        vec![user("请校对第一份报告".to_owned())],
        Some(first.summary),
    );
    let (options, _) = summarizer("报告已校对".to_owned());
    let second = compact_with_structured_template(&follow_up, &options)
        .await
        .unwrap();
    let summary = StructuredSummary::parse(&second.summary).unwrap();
    assert_eq!(summary.details, ["第一份报告已完成", "报告已校对"]);
    assert!(summary.media_handles.iter().any(|handle| handle == HANDLE));
}

#[test]
fn chinese_fallback_marks_history_anchors_quotes_and_carries_recovery_evidence() {
    let preparation = prepare(with_bulky_output(), None);
    let config = FallbackConfig::default();
    let first = build_fallback_result(&preparation, &config).unwrap();
    assert!(first.result.summary.starts_with("TASK AS OF THIS BLOCK\n"));
    assert!(
        !first
            .result
            .summary
            .contains("Deterministic no-LLM fallback")
    );
    assert!(
        !first
            .result
            .summary
            .contains("never-copy-inline-image-data")
    );
    let summary = StructuredSummary::parse(&first.result.summary).unwrap();
    let anchored_request = format!("[msg:42/1] “{REQUEST}”");
    assert_eq!(summary.objective, anchored_request);
    assert_eq!(
        summary.open_objectives,
        [format!("[msg:42/1] 当时的请求，待确认: “{REQUEST}”")]
    );
    assert_eq!(
        summary.media_handles,
        [
            "msg:42/1/image:2 (image/png)",
            HANDLE,
            "audio://notes",
            "file:///tmp/first.xml",
            "attachment://report-preview",
        ]
    );
    assert!(summary.details.iter().any(|line| {
        line.contains("test_report 输出")
            && line.contains("生成第一份测试报告")
            && line.contains(TOOL_OUTCOME)
    }));

    let next = prepare(
        vec![user("继续检查。".repeat(500))],
        Some(first.result.summary),
    );
    let second = build_fallback_result(&next, &config).unwrap();
    let carried = StructuredSummary::parse(&second.result.summary).unwrap();
    assert_eq!(carried.open_objectives[0], summary.open_objectives[0]);
    assert_eq!(carried.media_handles, summary.media_handles);
}
