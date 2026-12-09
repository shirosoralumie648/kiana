//! Projections of the scoped prompt context published to daemon clients.

use std::sync::{Arc, Mutex};

use kiana_agent_core::{Agent, AgentContext, AgentMessage};
use kiana_ai::types::{Model, Usage};
use kiana_ai::utils::estimate::estimate_text_tokens;
use kiana_ai::utils::text::content_text_system;
use kiana_ai::utils::transcript::get_current_system_message;
use kiana_session::cockpit_projection::{
    CacheLedgerSnapshot, ContextBucket, ContextControls, ContextXRay, SystemPromptLayer,
};
use kiana_session_core::messages::convert_to_llm;
use serde::Serialize;

use crate::event_feed::{EventChannel, EventFeed};
use crate::lock_unpoisoned;

#[derive(Default)]
pub(super) struct ContextFeed {
    revision: u64,
    pending: Option<ContextXRay>,
    latest: Option<PublishedContext>,
}

struct PublishedContext {
    view: ContextXRay,
    prompt: [String; 7],
    output_language: Option<OutputLanguage>,
}

#[derive(Serialize)]
struct ScopedContext<'a> {
    space_id: &'a str,
    context_revision: u64,
    window_limit: u64,
    total_tokens: u64,
    cache_hit_ratio: f64,
    buckets: &'a [ContextBucket; 5],
    system_prompt_layers: [PromptLayer<'a>; 7],
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_ledger: Option<CacheLedgerSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_language: Option<&'a OutputLanguage>,
}

#[derive(Serialize)]
struct PromptLayer<'a> {
    #[serde(flatten)]
    layer: &'a SystemPromptLayer,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_prompt: Option<&'a str>,
}

#[derive(Serialize)]
struct OutputLanguage {
    tokens: u64,
}

impl ContextFeed {
    pub(super) fn bind(
        context: &Arc<Mutex<Self>>,
        controls: ContextControls,
        agent: &Agent,
        space_id: String,
        feed: EventFeed,
        read_pinned: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) {
        let prepared = Arc::clone(context);
        controls.bind(agent, read_pinned, move |view| {
            lock_unpoisoned(&prepared).prepare(view);
        });

        // Bind after controls and session transforms so the displayed text comes from the
        // request after extensions, prompt ordering, and force-prompt overrides.
        let previous = agent.transform_context();
        let context = Arc::clone(context);
        agent.set_transform_context(Some(Arc::new(move |messages, signal| {
            let previous = previous.clone();
            let context = Arc::clone(&context);
            let space_id = space_id.clone();
            let feed = feed.clone();
            Box::pin(async move {
                let messages = match previous {
                    Some(transform) => transform(messages, signal.clone()).await,
                    None => messages,
                };
                if signal.as_ref().is_none_or(|signal| !signal.is_cancelled()) {
                    lock_unpoisoned(&context).publish_prepared(&messages, &space_id, &feed);
                }
                messages
            })
        })));
    }

    pub(super) fn prepare(&mut self, view: ContextXRay) {
        self.pending = Some(view);
        self.latest = None;
    }

    pub(super) fn publish_prepared(
        &mut self,
        messages: &[AgentMessage],
        space_id: &str,
        feed: &EventFeed,
    ) {
        let Some(mut view) = self.pending.take() else {
            return;
        };
        self.revision = self.revision.saturating_add(1);
        view.context_revision = self.revision;
        let context = PublishedContext::new(view, messages);
        context.publish(space_id, feed);
        self.latest = Some(context);
    }

    pub(super) fn finish(&mut self, usage: &Usage, space_id: &str, feed: &EventFeed) {
        if let Some(latest) = &mut self.latest {
            let previous_ratio = latest.view.cache_hit_ratio;
            let previous_ledger = latest.view.cache_ledger;
            latest.view.apply_usage(usage);
            if (latest.view.cache_hit_ratio - previous_ratio).abs() > f64::EPSILON
                || latest.view.cache_ledger != previous_ledger
            {
                latest.publish(space_id, feed);
            }
        }
    }
}

impl PublishedContext {
    fn new(mut view: ContextXRay, messages: &[AgentMessage]) -> Self {
        let system_messages: Vec<_> = messages
            .iter()
            .filter(|message| message.role() == "system")
            .cloned()
            .collect();
        let systems = convert_to_llm(&system_messages);
        let system = get_current_system_message(&systems);
        // Use the core layer assignments on the finalized system messages and preserve the
        // tracked request and context buckets from request preparation.
        let finalized = ContextXRay::from_request(
            &AgentContext {
                messages: systems.into_iter().map(AgentMessage::Standard).collect(),
                tools: None,
            },
            &Model::default(),
        );
        view.system_prompt_layers = finalized.system_prompt_layers;
        let mut prompt: [Vec<&str>; 7] = Default::default();
        let mut output_language = None;
        let preamble = system
            .as_ref()
            .map(|system| content_text_system(&system.content, "\n"));
        if let Some(text) = preamble.as_deref().filter(|text| !text.is_empty()) {
            prompt[2].push(text);
        }
        if let Some(sections) = system.as_ref().and_then(|system| system.sections.as_ref()) {
            for (name, text) in sections {
                let Some(text) = text.as_deref().filter(|text| !text.is_empty()) else {
                    continue;
                };
                if let Some(layer) = view
                    .system_prompt_layers
                    .iter()
                    .position(|layer| layer.sections.contains(name))
                {
                    prompt[layer].push(text);
                }
                if name == "output_language" {
                    output_language = Some(OutputLanguage {
                        tokens: estimate_text_tokens(text),
                    });
                }
            }
        }
        Self {
            view,
            prompt: prompt.map(|parts| parts.join("\n\n")),
            output_language,
        }
    }

    fn publish(&self, space_id: &str, feed: &EventFeed) {
        let view = &self.view;
        let _ = feed.publish(
            EventChannel::Durable,
            "cockpit.context_xray",
            &ScopedContext {
                space_id,
                context_revision: view.context_revision,
                window_limit: view.window_limit,
                total_tokens: view.total_tokens,
                cache_hit_ratio: view.cache_hit_ratio,
                buckets: &view.buckets,
                system_prompt_layers: std::array::from_fn(|index| {
                    let raw = self.prompt[index].as_str();
                    PromptLayer {
                        layer: &view.system_prompt_layers[index],
                        raw_prompt: (!raw.is_empty()).then_some(raw),
                    }
                }),
                cache_ledger: view.cache_ledger,
                output_language: self.output_language.as_ref(),
            },
        );
    }
}

#[cfg(test)]
#[path = "context_feed/tests.rs"]
mod tests;
