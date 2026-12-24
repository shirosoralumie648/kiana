//! Local-model experiments on the real branch-summary and compaction paths.

use crate::common;
#[path = "compaction_replay/branch.rs"]
mod compaction_replay_branch;
#[path = "compaction_replay/update.rs"]
mod compaction_replay_update;
#[path = "compaction_replay/window.rs"]
mod compaction_replay_window;

use std::sync::{Arc, Mutex};

use kiana_agent_core::types::{AgentMessage, StreamFn};
use kiana_ai::compat::stream_simple;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Context, JsonObject, Message, Model,
    ModelInputModality, StopReason, ToolCall, ToolCallKind,
};
use kiana_ai::utils::retry::RetryPolicy;
use kiana_ai::utils::text::content_text_assistant;
use kiana_ai::utils::transcript::normalize_context;
use kiana_session_core::compaction::complete_summarization;
use kiana_session_core::messages::convert_to_llm;
use kiana_session_core::session_manager::SessionManager;

const WINDOW: u64 = 1800;

fn model() -> Model {
    let alias = std::env::var("KIANA_EVAL_MODEL").expect("set KIANA_EVAL_MODEL");
    let port: u16 = std::env::var("KIANA_EVAL_PORT")
        .expect("set KIANA_EVAL_PORT")
        .parse()
        .expect("invalid KIANA_EVAL_PORT");
    assert!(!alias.trim().is_empty() && port > 0);
    Model {
        name: alias.clone(),
        id: alias,
        api: "openai-completions".into(),
        provider: "eval-loopback".into(),
        base_url: format!("http://127.0.0.1:{port}/v1"),
        context_window: Some(WINDOW),
        max_tokens: Some(360),
        input: vec![ModelInputModality::Text],
        ..Default::default()
    }
}

type ModelReceipts = Arc<Mutex<Vec<AssistantMessage>>>;

fn measured_stream(limit: u64, receipts: Option<ModelReceipts>) -> StreamFn {
    configured_stream(limit, receipts, None)
}

fn configured_stream(
    limit: u64,
    receipts: Option<ModelReceipts>,
    choices: Option<Vec<String>>,
) -> StreamFn {
    Arc::new(move |mut model, context, options| {
        let mut options = options.unwrap_or_default();
        options.base.api_key = Some("local-eval".into());
        options.base.max_tokens = Some(limit);
        options.base.timeout_ms = Some(90_000);
        options.base.max_retries = Some(0);
        options.base.temperature = Some(0.0);
        let mut sampling = JsonObject::from([("seed".into(), 1.into())]);
        if let Some(choices) = &choices {
            sampling.insert(
                "json_schema".into(),
                serde_json::json!({"type": "string", "enum": choices}),
            );
        }
        options.base.sampling_params = Some(sampling);
        // The adapter subtracts a fixed 4 Ki token margin. Keep the replay's
        // effective clamp at WINDOW while the compactor still sees WINDOW.
        model.context_window = Some(WINDOW + 4096);
        let stream = stream_simple(&model, context.as_context(), options);
        let receipts = receipts.clone();
        Box::pin(async move {
            if let Some(receipts) = receipts
                && let Ok(reply) = stream.result().await
            {
                receipts.lock().unwrap().push(reply);
            }
            Ok(stream)
        })
    })
}

fn text(message: &AssistantMessage) -> String {
    content_text_assistant(&message.content, "\n")
}

fn user(session: &mut SessionManager, text: &str) -> String {
    append(session, common::user_message(text, 1))
}

fn append(session: &mut SessionManager, message: AgentMessage) -> String {
    session
        .append_message(message)
        .expect("append fixture message")
}

fn tool_call(name: &str, id: &str, args: JsonObject) -> AgentMessage {
    let AgentMessage::Standard(Message::Assistant(mut message)) = common::assistant_message("", 1)
    else {
        unreachable!();
    };
    message.content = vec![AssistantContentBlock::ToolCall(ToolCall {
        kind_tool_call: ToolCallKind::ToolCall,
        id: id.into(),
        name: name.into(),
        arguments: args,
        thought_signature: None,
        namespace: None,
        arguments_error: None,
    })];
    message.stop_reason = StopReason::ToolUse;
    AgentMessage::Standard(Message::Assistant(message))
}

async fn answer(
    model: &Model,
    messages: Vec<Message>,
    system_prompt: &str,
    choices: Vec<String>,
) -> AssistantMessage {
    let context = normalize_context(&Context {
        messages,
        system_prompt: Some(system_prompt.into()),
        tools: None,
    });
    complete_summarization(
        model,
        context,
        Default::default(),
        Some(configured_stream(96, None, Some(choices))),
        Some(RetryPolicy::default()),
        None,
    )
    .await
    .expect("complete fixture question")
}

fn result(reply: &AssistantMessage) -> Option<String> {
    (reply.stop_reason == StopReason::Stop).then(|| {
        let reply = text(reply);
        serde_json::from_str::<String>(&reply).unwrap_or_else(|_| reply.trim().to_owned())
    })
}

fn projected_messages(session: &SessionManager) -> Vec<Message> {
    convert_to_llm(&session.build_session_context().messages)
}
