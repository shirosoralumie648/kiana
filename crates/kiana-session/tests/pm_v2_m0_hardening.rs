use crate::common;

use std::sync::{Arc, Mutex};

use common::{Harness, HarnessOptions, create_harness, run, settings_from_json};
use kiana_agent_core::types::{AgentMessage, StreamFn};
use kiana_ai::event_stream::create_assistant_message_event_stream;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxModelDefinition, faux_assistant_message, faux_tool_call,
};
use kiana_ai::types::{
    AssistantMessageEvent, DoneReason, Message, ModelThinkingLevel, StopReason, TextContent,
    TextKind, ThinkingLevel, ToolResultMessage, UserContentBlock,
};
use kiana_session::agent_definition::{AgentDefinition, AgentEffort, builtin_agent_definitions};
use kiana_session::agent_session::PromptOptions;
use kiana_session::subagent::{SubagentRunOptions, SubagentTerminal, run_subagent};
use kiana_session_core::compaction::estimate_tool_result_tokens;
use kiana_session_core::compaction::pruning::{
    DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS, DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS,
};
use kiana_session_core::session_manager::{ContextEditEntry, SessionEntry, SessionManager};
use serde_json::json;

fn completed_stream(
    model: kiana_ai::types::Model,
) -> kiana_ai::event_stream::AssistantMessageEventStream {
    let mut message = faux_assistant_message("finished", Default::default());
    message.api = model.api;
    message.provider = model.provider;
    message.model = model.id;
    let stream = create_assistant_message_event_stream();
    let _ = stream.push(AssistantMessageEvent::Done {
        reason: DoneReason::Stop,
        message: Box::new(message.clone()),
    });
    stream.end(message);
    stream
}

fn reasoning_probe() -> (StreamFn, Arc<Mutex<Vec<Option<ThinkingLevel>>>>) {
    let observed = Arc::new(Mutex::new(Vec::new()));
    let capture = Arc::clone(&observed);
    let stream: StreamFn = Arc::new(move |model, _, options| {
        capture
            .lock()
            .unwrap()
            .push(options.and_then(|options| options.reasoning));
        Box::pin(async move { Ok(completed_stream(model)) })
    });
    (stream, observed)
}

async fn thinking_harness(stream_fn: StreamFn) -> Harness {
    let harness = create_harness(HarnessOptions {
        models: Some(vec![FauxModelDefinition {
            id: "pm-v2-reasoning-fixture".to_owned(),
            reasoning: Some(true),
            ..Default::default()
        }]),
        stream_fn: Some(stream_fn),
        ..Default::default()
    })
    .await;
    harness
        .session
        .set_thinking_level(ModelThinkingLevel::High, Default::default());
    assert_eq!(harness.session.thinking_level(), ModelThinkingLevel::High);
    harness
}

fn general_purpose() -> AgentDefinition {
    builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.name == "general-purpose")
        .unwrap()
}

#[tokio::test]
async fn subagent_inherits_parent_thinking_in_the_session_spawn_path() {
    run(async {
        let (stream, observed) = reasoning_probe();
        let harness = thinking_harness(stream).await;
        let result = harness
            .session
            .spawn_subagent(general_purpose(), Default::default(), "inherit", None)
            .await
            .unwrap();
        assert_eq!(result.terminal.terminal, SubagentTerminal::Completed);
        assert_eq!(*observed.lock().unwrap(), [Some(ThinkingLevel::High)]);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn explicit_thinking_precedes_role_and_parent_and_is_clamped_for_child_model() {
    run(async {
        let (stream, observed) = reasoning_probe();
        let harness = thinking_harness(Arc::clone(&stream)).await;
        let mut role = general_purpose();
        role.effort = Some(AgentEffort::Medium);
        for (thinking_level, reasoning) in [
            (None, true),
            (Some(ThinkingLevel::Low), true),
            (Some(ThinkingLevel::Low), false),
        ] {
            let child = harness
                .session
                .prepare_subagent(role.clone(), Default::default())
                .unwrap();
            let mut model = harness.session.model().unwrap();
            model.reasoning = Some(reasoning);
            let result = run_subagent(
                Arc::new(child),
                SubagentRunOptions {
                    model,
                    thinking_level,
                    stream_fn: Some(Arc::clone(&stream)),
                    prompt: "check configured thinking".to_owned(),
                    cancel: None,
                    session_id: None,
                },
            )
            .await
            .unwrap();
            assert_eq!(result.terminal.terminal, SubagentTerminal::Completed);
        }
        assert_eq!(
            *observed.lock().unwrap(),
            [Some(ThinkingLevel::Medium), Some(ThinkingLevel::Low), None]
        );
        harness.cleanup();
    })
    .await;
}

const ROUND_TOKENS: u64 = 30_000;
const OUTPUT_CHARS: usize = ROUND_TOKENS as usize * 4;

fn append_tool_result(harness: &Harness) -> String {
    let call = faux_tool_call("bash", Default::default());
    let tool_call_id = call.id.clone();
    let assistant = faux_assistant_message(
        call,
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    );
    harness.append_session_message(AgentMessage::Standard(Message::Assistant(assistant)));
    harness.append_session_message(AgentMessage::Standard(Message::ToolResult(
        ToolResultMessage {
            role: Default::default(),
            tool_call_id,
            tool_name: "bash".to_owned(),
            content: vec![UserContentBlock::Text(TextContent {
                kind_text: TextKind::Text,
                text: "x".repeat(OUTPUT_CHARS),
                text_signature: None,
            })],
            details: None,
            usage: None,
            nested_calls: None,
            is_error: false,
            timestamp: 0,
            duration_ms: None,
        },
    )))
}

fn context_edits(harness: &Harness) -> Vec<ContextEditEntry> {
    harness
        .session_entries()
        .into_iter()
        .filter_map(|entry| match entry {
            SessionEntry::ContextEdit(edit) => Some(edit),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn request_pruning_waits_for_high_water_then_reaches_low_water_in_one_batch() {
    run(async {
        let observed = Arc::new(Mutex::new(Vec::new()));
        let capture = Arc::clone(&observed);
        let stream: StreamFn = Arc::new(move |model, context, _| {
            let tokens: u64 = context
                .as_context()
                .messages
                .iter()
                .filter_map(|message| match message {
                    Message::ToolResult(result) => Some(estimate_tool_result_tokens(result)),
                    _ => None,
                })
                .sum();
            capture.lock().unwrap().push(tokens);
            Box::pin(async move { Ok(completed_stream(model)) })
        });
        let temp_dir = tempfile::tempdir().unwrap();
        let cwd = temp_dir.path().to_str().unwrap();
        let session_dir = temp_dir.path().join("sessions");
        let session_manager = SessionManager::create(cwd, session_dir.to_str(), None).unwrap();
        let harness = create_harness(HarnessOptions {
            models: Some(vec![FauxModelDefinition {
                id: "pm-v2-pruning-fixture".to_owned(),
                context_window: Some(1_000_000),
                ..Default::default()
            }]),
            settings: Some(settings_from_json(
                json!({"compaction": {"enabled": false}}),
            )),
            stream_fn: Some(stream),
            session_manager: Some(session_manager),
            temp_dir: Some(temp_dir),
            ..Default::default()
        })
        .await;
        // Only a PM may rewrite its projected observations. The direct
        // Agent archives oversized results at ingress and keeps the prefix.
        harness
            .session
            .set_active_work(Some(kiana_session::subagent::WorkId(1)));
        let mut result_ids = Vec::new();
        for round in 1..=5 {
            result_ids.push(append_tool_result(&harness));
            harness
                .session
                .prompt(format!("round {round}"), PromptOptions::default())
                .await
                .unwrap();
            let tokens = *observed.lock().unwrap().last().unwrap();
            let expected_unpruned = round * ROUND_TOKENS;
            let edits = context_edits(&harness);
            if expected_unpruned <= DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS {
                assert!(edits.is_empty(), "round {round} rewrote the prefix");
                assert_eq!(tokens, expected_unpruned);
            } else {
                let targets: Vec<_> = edits.iter().map(|edit| &edit.target_id).collect();
                assert_eq!(targets, result_ids[..4].iter().collect::<Vec<_>>());
                assert!((ROUND_TOKENS..=DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS).contains(&tokens));
            }
        }
        harness
            .session
            .prompt("no new result".to_owned(), PromptOptions::default())
            .await
            .unwrap();
        assert_eq!(context_edits(&harness).len(), 4);
        let observed = observed.lock().unwrap();
        assert_eq!(observed.len(), 6);
        assert_eq!(observed[4], observed[5]);
        harness.cleanup();
    })
    .await;
}
