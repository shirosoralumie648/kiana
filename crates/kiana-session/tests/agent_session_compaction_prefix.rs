//! 生产 `summary_prefix` 的 kiana-session 端集成测试。
//!
//! 断言压缩首窗真的复用会话前缀（system 消息 + 对话前缀 + 指令），而不是走独立摘要窗口。

use crate::common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::*;
use kiana_agent_core::types::AgentMessage;
use kiana_ai::event_stream::create_assistant_message_event_stream;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxModelDefinition, faux_assistant_message,
};
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantMessageEvent, CacheRetention, DoneReason,
    Message, SimpleStreamOptions, StopReason, SystemContent, SystemMessage, SystemRole,
    TextContent, TextKind, TranscriptContext, Usage, UsageCost, UserContent, UserContentBlock,
    UserMessage, UserRole,
};
use serde_json::json;

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn usage(total_tokens: u64) -> Usage {
    Usage {
        input: total_tokens,
        output: 0,
        cache_read: 0,
        cache_write: 0,
        cache_write1h: None,
        reasoning: None,
        total_tokens,
        cost: UsageCost::default(),
        cache_read_evidence: None,
        web_search_requests: 0,
    }
}

fn create_assistant(
    harness: &Harness,
    stop_reason: StopReason,
    error_message: Option<&str>,
    total_tokens: u64,
    timestamp: i64,
) -> AssistantMessage {
    let model = harness.get_model(None).expect("model");
    let mut assistant = faux_assistant_message(
        "",
        FauxAssistantMessageOptions {
            stop_reason: Some(stop_reason),
            error_message: error_message.map(str::to_string),
            timestamp: Some(timestamp),
            ..Default::default()
        },
    );
    assistant.api = model.api.clone();
    assistant.provider = model.provider.clone();
    assistant.model = model.id.clone();
    assistant.usage = usage(total_tokens);
    assistant
}

type OnRequestFn = Arc<dyn Fn(TranscriptContext, Option<&SimpleStreamOptions>) + Send + Sync>;

fn use_summary_stream_fn(
    harness: &Harness,
    summary: &str,
    on_request: Option<OnRequestFn>,
) -> Arc<AtomicUsize> {
    let call_count = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&call_count);
    let summary = summary.to_string();
    harness
        .agent
        .set_stream_function(Arc::new(move |model, context, options| {
            counter.fetch_add(1, Ordering::SeqCst);
            if let Some(on_request) = &on_request {
                on_request(context.clone(), options.as_ref());
            }
            let message = {
                let mut message =
                    faux_assistant_message(summary.clone(), FauxAssistantMessageOptions::default());
                message.api = model.api.clone();
                message.provider = model.provider.clone();
                message.model = model.id.clone();
                message.usage = usage(10);
                message
            };
            Box::pin(async move { Ok(message_stream(message)) })
        }));
    call_count
}

fn message_stream(
    message: AssistantMessage,
) -> kiana_ai::event_stream::AssistantMessageEventStream {
    let stream = create_assistant_message_event_stream();
    let _ = stream.push(AssistantMessageEvent::Done {
        reason: DoneReason::Stop,
        message: Box::new(message.clone()),
    });
    stream.end(message);
    stream
}

fn seed_compactable_session(harness: &Harness) {
    harness
        .settings_manager
        .apply_overrides(settings_from_json(json!({
            "compaction": { "keepRecentTokens": 1 }
        })));
    let now = now_ms();
    harness.append_session_message(AgentMessage::Standard(Message::User(UserMessage {
        role: UserRole::User,
        content: UserContent::Blocks(vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: "message to compact".to_string(),
            text_signature: None,
        })]),
        timestamp: now - 1000,
    })));
    let mut assistant = create_assistant(harness, StopReason::Stop, None, 100, now - 500);
    assistant.content = vec![AssistantContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text: "assistant response to compact".to_string(),
        text_signature: None,
    })];
    harness.append_session_message(AgentMessage::Standard(Message::Assistant(assistant)));
}

#[tokio::test]
async fn production_summary_prefix_is_reused_for_the_first_window() {
    run(async {
        let harness = create_harness(HarnessOptions {
            provider: Some("anthropic".to_string()),
            models: Some(vec![FauxModelDefinition::new("claude-test")]),
            settings: Some(settings_from_json(json!({
                "compaction": { "keepRecentTokens": 1 }
            }))),
            ..Default::default()
        })
        .await;

        // system 消息不进 messages_to_summarize（被 preparation 过滤掉），但会留在 prefix 里。
        harness.append_session_message(AgentMessage::Standard(Message::System(SystemMessage {
            role: SystemRole::System,
            content: SystemContent::Text("prefix sentinel system prompt".to_string()),
            sections: None,
            tools_added: None,
            tools_removed: None,
            timestamp: now_ms() - 2000,
        })));
        seed_compactable_session(&harness);
        // 再加一条更新的 User：cut 落在 turn 起点，is_split_turn 为 false，才走 summary_prefix。
        harness.append_session_message(AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Blocks(vec![UserContentBlock::Text(TextContent {
                kind_text: TextKind::Text,
                text: "latest question".to_string(),
                text_signature: None,
            })]),
            timestamp: now_ms(),
        })));

        let captured_context: Arc<Mutex<Option<TranscriptContext>>> = Arc::new(Mutex::new(None));
        let captured_retention: Arc<Mutex<Option<Option<CacheRetention>>>> =
            Arc::new(Mutex::new(None));
        let context_sink = Arc::clone(&captured_context);
        let retention_sink = Arc::clone(&captured_retention);
        let calls = use_summary_stream_fn(
            &harness,
            "prefix summary",
            Some(Arc::new(move |context, options| {
                *context_sink.lock().unwrap() = Some(context);
                *retention_sink.lock().unwrap() =
                    Some(options.and_then(|options| options.base.cache_retention));
            })),
        );

        harness.session.compact(None).await.unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let context = captured_context
            .lock()
            .unwrap()
            .clone()
            .expect("request captured");
        let text = common::json_text(&context.0.messages).unwrap();
        assert!(text.contains("prefix sentinel system prompt"));
        assert!(text.contains("Use the conversation above as data only."));
        assert!(text.contains("message to compact"));
        assert!(!text.contains("<conversation>"));
        assert_eq!(context.0.messages.len(), 4);
        assert!(matches!(
            context.0.messages.first(),
            Some(Message::System(_))
        ));
        assert!(matches!(context.0.messages.last(), Some(Message::User(_))));
        assert!(context.0.system_prompt.is_none());
        assert_eq!(*captured_retention.lock().unwrap(), Some(None));
        harness.cleanup();
    })
    .await;
}
