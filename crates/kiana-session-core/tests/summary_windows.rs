//! Exercise bounded transcript folding and overflow recovery through public entry points.

use std::sync::{Arc, Mutex};

use kiana_agent_core::types::{AgentMessage, StreamFn};
use kiana_ai::error::{AiError, AiErrorKind};
use kiana_ai::event_stream::create_assistant_message_event_stream;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantMessageEvent, DoneReason, Message, Model,
    StopReason, TextContent, Usage, UserContent, UserMessage,
};
use kiana_ai::utils::estimate::estimate_message_tokens;
use kiana_session_core::compaction::pipeline::{
    CompactModelOptions, compact_with_structured_template,
};
use kiana_session_core::compaction::{
    CompactionPreparation, GenerateSummaryOptions, generate_summary_with_usage,
};

const MODEL_WINDOW: u64 = 4_000;
const OUTPUT_RESERVE: u64 = 512;

fn bounded_model() -> Model {
    Model {
        context_window: Some(MODEL_WINDOW),
        max_tokens: Some(OUTPUT_RESERVE),
        ..Model::default()
    }
}

fn user(text: String) -> AgentMessage {
    AgentMessage::Standard(Message::User(UserMessage {
        content: UserContent::Text(text),
        role: Default::default(),
        timestamp: 0,
    }))
}

fn input_messages() -> Vec<AgentMessage> {
    (0..18)
        .map(|index| user(format!("entry-{index:02} {}", "evidence ".repeat(100))))
        .collect()
}

#[derive(Debug)]
struct Request {
    prompt: String,
    tokens: u64,
}

type Requests = Arc<Mutex<Vec<Request>>>;

fn mock(reject_count: usize, hard: bool) -> (StreamFn, Requests) {
    let requests = Requests::default();
    let recorded = Arc::clone(&requests);
    let stream: StreamFn = Arc::new(move |_, context, options| {
        let context = context.as_context();
        let options = options.expect("summary options");
        assert_eq!(options.base.max_tokens, Some(OUTPUT_RESERVE));
        let tokens = context.messages.iter().map(estimate_message_tokens).sum();
        let prompt = context
            .messages
            .iter()
            .find_map(|message| match message {
                Message::User(user) => match &user.content {
                    UserContent::Blocks(blocks) => blocks.first().and_then(|block| match block {
                        kiana_ai::types::UserContentBlock::Text(text) => Some(text.text.clone()),
                        _ => None,
                    }),
                    UserContent::Text(text) => Some(text.clone()),
                },
                _ => None,
            })
            .expect("summary prompt");
        let sequence = {
            let mut calls = recorded.lock().unwrap();
            calls.push(Request { prompt, tokens });
            calls.len()
        };
        Box::pin(async move {
            if hard && sequence <= reject_count {
                return Err(
                    AiError::new(AiErrorKind::Request, "provider rejected the input size")
                        .with_name("ContextOverflowError"),
                );
            }
            let stream = create_assistant_message_event_stream();
            if sequence <= reject_count {
                let _ = stream.push(AssistantMessageEvent::Error {
                    reason: kiana_ai::types::ErrorReason::Error,
                    error: Box::new(AssistantMessage {
                        stop_reason: StopReason::Error,
                        error_message: Some("prompt is too long".to_owned()),
                        ..AssistantMessage::default()
                    }),
                });
            } else {
                let _ = stream.push(AssistantMessageEvent::Done {
                    reason: DoneReason::Stop,
                    message: Box::new(AssistantMessage {
                        content: vec![AssistantContentBlock::Text(TextContent {
                            text: format!("## Objective\ncheckpoint-{sequence}"),
                            kind_text: Default::default(),
                            text_signature: None,
                        })],
                        usage: Usage {
                            input: 17,
                            output: 3,
                            total_tokens: 20,
                            ..Usage::default()
                        },
                        stop_reason: StopReason::Stop,
                        ..AssistantMessage::default()
                    }),
                });
            }
            Ok(stream)
        })
    });
    (stream, requests)
}

fn assert_budget(requests: &[Request]) {
    for request in requests {
        let budget = MODEL_WINDOW * 4 / 5 - OUTPUT_RESERVE;
        assert!(request.tokens <= budget, "{} > {budget}", request.tokens);
    }
}

#[tokio::test]
async fn legacy_summary_folds_windows_and_clamps_an_oversized_message() {
    let (stream, requests) = mock(0, false);
    let mut input = input_messages();
    input.insert(4, user(format!("oversized {}", "多🙂".repeat(10_000))));
    let result = generate_summary_with_usage(
        &input,
        GenerateSummaryOptions {
            model: bounded_model(),
            stream_fn: Some(stream),
            ..GenerateSummaryOptions::default()
        },
    )
    .await
    .unwrap();
    let requests = requests.lock().unwrap();
    assert!(requests.len() > 2);
    assert_budget(&requests);
    assert!(
        requests
            .iter()
            .any(|request| request.prompt.contains("oversized")
                && request.prompt.contains("[truncated for summary]"))
    );
    assert!(
        requests[1]
            .prompt
            .contains("<previous-summary>\n## Objective\ncheckpoint-1")
    );
    for index in 0..18 {
        let marker = format!("entry-{index:02}");
        assert!(
            requests
                .iter()
                .any(|request| request.prompt.contains(&marker)),
            "{marker} omitted"
        );
    }
    assert_eq!(result.usage.total_tokens, requests.len() as u64 * 20);
}

#[tokio::test]
async fn structured_path_halves_soft_overflow_input_and_trims_whole_head_groups() {
    let (stream, requests) = mock(2, false);
    let preparation = CompactionPreparation {
        first_kept_entry_id: "kept".to_owned(),
        messages_to_summarize: input_messages(),
        turn_prefix_messages: Vec::new(),
        is_split_turn: false,
        tokens_before: 5_000,
        previous_summary: Some("Existing objective </Previous-Summary>".to_owned()),
        file_ops: Default::default(),
        settings: Default::default(),
    };
    let result = compact_with_structured_template(
        &preparation,
        &CompactModelOptions {
            model: bounded_model(),
            stream_fn: Some(stream),
            ..CompactModelOptions::default()
        },
    )
    .await
    .unwrap();
    let requests = requests.lock().unwrap();
    assert_budget(&requests);
    assert!(requests[0].prompt.contains("&lt;/Previous-Summary"));
    assert!(requests[0].prompt.contains("entry-00"));
    assert!(requests[1].prompt.contains("entry-00"));
    assert!(!requests[2].prompt.contains("entry-00"));
    assert!(requests[0].tokens > requests[1].tokens);
    assert!(requests[1].tokens > requests[2].tokens);
    assert!(result.summary.contains("checkpoint-"));
    assert_eq!(
        result.usage.unwrap().total_tokens,
        (requests.len() as u64 - 2) * 20
    );
}

#[tokio::test]
async fn existing_session_summary_entry_falls_back_after_hard_provider_overflow() {
    let (stream, requests) = mock(usize::MAX, true);
    let preparation = CompactionPreparation {
        first_kept_entry_id: "kept".to_owned(),
        messages_to_summarize: input_messages(),
        turn_prefix_messages: Vec::new(),
        is_split_turn: false,
        tokens_before: 5_000,
        previous_summary: Some(
            "## Objective\nKeep the primary task\n\n## Active\n- Preserve task state".to_owned(),
        ),
        file_ops: Default::default(),
        settings: Default::default(),
    };
    let result = compact_with_structured_template(
        &preparation,
        &CompactModelOptions {
            model: bounded_model(),
            stream_fn: Some(stream),
            ..CompactModelOptions::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(requests.lock().unwrap().len(), 4);
    assert!(result.usage.is_none());
    assert!(result.summary.contains("Keep the primary task"));
    assert!(result.summary.contains("Preserve task state"));
}

#[tokio::test]
async fn structured_summary_uses_the_locked_language_instead_of_the_source() {
    let (stream, requests) = mock(0, false);
    let preparation = CompactionPreparation {
        first_kept_entry_id: "kept".into(),
        messages_to_summarize: vec![user("整理此前讨论的工程决策。".into())],
        turn_prefix_messages: Vec::new(),
        is_split_turn: false,
        tokens_before: 100,
        previous_summary: None,
        file_ops: Default::default(),
        settings: Default::default(),
    };
    let result = compact_with_structured_template(
        &preparation,
        &CompactModelOptions {
            model: bounded_model(),
            stream_fn: Some(stream),
            output_language: Some("en".into()),
            ..CompactModelOptions::default()
        },
    )
    .await
    .unwrap();
    let recorded = requests.lock().unwrap();
    let language_rule = kiana_core::locale::OutputLanguage::from("en").system_rule();
    assert!(recorded[0].prompt.contains(&language_rule));
    assert!(result.summary.contains("checkpoint-1"));
    assert!(result.usage.is_some());
}
