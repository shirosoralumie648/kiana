//! One cancellable, bounded secondary request. Use the same approved
//! provider endpoint, exact model ID and existing credential handling.
use super::*;
use crate::context_edits::{ContextManager, ManagerInput};
use kiana_ai::types::{SimpleStreamOptions, StreamOptions};
use kiana_config::models::resolver::find_exact_model_reference_match;
use std::time::{Duration, Instant};

pub(super) struct Outcome {
    pub changes: Vec<Change>,
    pub limit: usize,
    pub usage: Option<ManagerUsage>,
    pub status: &'static str,
}

impl Outcome {
    fn skip(status: &'static str) -> Self {
        Self {
            changes: vec![],
            limit: 0,
            usage: None,
            status,
        }
    }
}

fn resolve(reference: &str, pm: &Model, models: &[Model]) -> Option<Model> {
    let model = find_exact_model_reference_match(reference, models)?;
    (format!("{}/{}", model.provider, model.id) == reference
        && pm.provider == model.provider
        && pm.base_url == model.base_url
        && pm.api == model.api)
        .then_some(model)
}

async fn request(core: &Core, model: &Model, input: &ManagerInput, limit: usize) -> Outcome {
    let signal = core.agent.signal().unwrap_or_default().child_token();
    let _cancel = signal.clone().drop_guard();
    let context = Context {
        system_prompt: Some(input.system.into()),
        messages: vec![Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(input.prompt.clone()),
            timestamp: now_ms(),
        })],
        tools: None,
    };
    let options = SimpleStreamOptions {
        base: StreamOptions {
            max_tokens: Some(512),
            timeout_ms: Some(20_000),
            signal: Some(signal.clone()),
            ..Default::default()
        },
        ..Default::default()
    };
    let start = Instant::now();
    let response = tokio::select! {
        _=signal.cancelled()=>return Outcome::skip("cancelled"),
        result=tokio::time::timeout(Duration::from_secs(20),core.model_runtime.complete_simple(model,&context,options.into()))=>result,
    };
    let elapsed_ms = start.elapsed().as_millis() as u64;
    let Ok(response) = response else {
        return Outcome {
            usage: Some(ManagerUsage {
                elapsed_ms,
                ..Default::default()
            }),
            ..Outcome::skip("timeout")
        };
    };
    let usage = Some(ManagerUsage::from_usage(&response.usage, elapsed_ms));
    if response.stop_reason != StopReason::Stop
        || response
            .content
            .iter()
            .any(|block| matches!(block, AssistantContentBlock::ToolCall(_)))
    {
        return Outcome {
            usage,
            ..Outcome::skip("incomplete")
        };
    }
    match input.parse(&content_text_assistant(&response.content, "")) {
        Ok(changes) => Outcome {
            status: if changes.is_empty() {
                "unchanged"
            } else {
                "proposed"
            },
            changes,
            limit,
            usage,
        },
        Err(_) => Outcome {
            usage,
            ..Outcome::skip("invalid")
        },
    }
}

pub(super) async fn propose(core: &Core, pm: &Model, binding: &Binding, peek: &Peek) -> Outcome {
    let Some(reference) = binding.controls.manager_model.as_deref() else {
        return Outcome::skip("off");
    };
    let tier = binding
        .controls
        .intervention(&format!("{}/{}", pm.provider, pm.id));
    let Some(input) = ContextManager::prepare(
        peek,
        binding.work.as_str(),
        &binding.contract.objective,
        tier,
    ) else {
        return Outcome::skip("no-candidates");
    };
    let Some(model) = resolve(reference, pm, &core.model_runtime.get_models(None)) else {
        return Outcome::skip("model-unavailable");
    };
    request(core, &model, &input, tier.limit()).await
}
