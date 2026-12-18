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
use kiana_session::projections::{ContextProjection, ExecutionIdentity, build_context_projection};
use kiana_session_core::messages::convert_to_llm;
use serde::Serialize;
use serde_json::{Value, json};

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

    /// Returns the latest pre-flight `ContextXRay` combined with live [`ContextControls`]
    /// so `GET /api/v1/spaces/:id/context` can render immediately on panel open without
    /// waiting for the first model turn.
    #[allow(dead_code)]
    pub(super) fn snapshot(&self, space_id: &str, controls: &ContextControls) -> Value {
        let selection = controls.selection();
        let pinned_files: Vec<String> = selection.pins.into_iter().collect();
        let excluded_memory: Vec<String> = selection.excluded_memory.into_iter().collect();
        if let Some(latest) = &self.latest {
            let mut value = serde_json::to_value(latest.scoped(space_id)).unwrap_or_else(|_| {
                json!({
                    "space_id": space_id,
                    "context_revision": self.revision,
                })
            });
            value["available"] = json!(true);
            value["pinned_files"] = json!(pinned_files);
            value["excluded_memory"] = json!(excluded_memory);
            return value;
        }
        let buckets: Vec<Value> = ["rules", "plan", "memory", "files", "history"]
            .into_iter()
            .map(|kind| json!({"kind": kind, "tokens": 0, "items": []}))
            .collect();
        let layers: Vec<Value> = (0..7)
            .map(|index| {
                json!({
                    "layer": index + 1,
                    "cache": if index < 3 { "CACHED_PREFIX" } else { "DYNAMIC_SUFFIX" },
                    "tokens": 0,
                    "sections": [],
                })
            })
            .collect();
        json!({
            "space_id": space_id,
            "available": false,
            "context_revision": self.revision,
            "window_limit": 0,
            "total_tokens": 0,
            "cache_hit_ratio": 0.0,
            "buckets": buckets,
            "system_prompt_layers": layers,
            "pinned_files": pinned_files,
            "excluded_memory": excluded_memory,
        })
    }

    /// Returns a canonical [`ContextProjection`] for the current space and controls.
    #[allow(dead_code)]
    pub(super) fn snapshot_projection(
        &self,
        space_id: &str,
        session_id: Option<&str>,
        controls: &ContextControls,
    ) -> ContextProjection {
        let mut identity = ExecutionIdentity::new().with_space_id(space_id);
        if let Some(session_id) = session_id {
            identity = identity.with_session_id(session_id);
        }
        let selection = controls.selection();
        match &self.latest {
            Some(latest) => build_context_projection(
                identity,
                Some(&latest.view),
                Some(&latest.prompt),
                &selection,
            ),
            None => build_context_projection(identity, None, None, &selection),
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

    fn scoped<'a>(&'a self, space_id: &'a str) -> ScopedContext<'a> {
        let view = &self.view;
        ScopedContext {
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
        }
    }

    fn publish(&self, space_id: &str, feed: &EventFeed) {
        let _ = feed.publish(
            EventChannel::Durable,
            "cockpit.context_xray",
            &self.scoped(space_id),
        );
    }
}

#[cfg(test)]
#[path = "context_feed/tests.rs"]
mod tests;

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn snapshot_returns_controls_immediately_before_first_turn_and_xray_after() {
        let controls = ContextControls::default();
        controls.set_pin("README.md".into(), true).unwrap();
        controls
            .set_memory_excluded("mem-alpha-1".into(), true)
            .unwrap();
        let mut context = ContextFeed::default();

        let initial = context.snapshot("space-1", &controls);
        assert_eq!(initial["space_id"], "space-1");
        assert_eq!(initial["available"], false);
        assert_eq!(initial["pinned_files"], json!(["README.md"]));
        assert_eq!(initial["excluded_memory"], json!(["mem-alpha-1"]));
        assert_eq!(initial["buckets"].as_array().unwrap().len(), 5);
        assert_eq!(initial["system_prompt_layers"].as_array().unwrap().len(), 7);

        let initial_proj = context.snapshot_projection("space-1", Some("sess-1"), &controls);
        assert!(!initial_proj.available);
        assert_eq!(initial_proj.pinned_files, vec!["README.md"]);
        assert_eq!(initial_proj.excluded_memory, vec!["mem-alpha-1"]);

        let feed = EventFeed::new();
        let view = ContextXRay::from_request(
            &AgentContext {
                messages: Vec::new(),
                tools: None,
            },
            &Model::default(),
        );
        context.prepare(view);
        context.publish_prepared(&[], "space-1", &feed);

        let after = context.snapshot("space-1", &controls);
        assert_eq!(after["available"], true);
        assert_eq!(after["context_revision"], 1);
        assert_eq!(after["pinned_files"], json!(["README.md"]));
        assert_eq!(after["excluded_memory"], json!(["mem-alpha-1"]));

        let after_proj = context.snapshot_projection("space-1", Some("sess-1"), &controls);
        assert!(after_proj.available);
        assert_eq!(after_proj.context_revision, 1);
        assert_eq!(after_proj.identity.space_id.as_deref(), Some("space-1"));
        assert_eq!(after_proj.identity.session_id.as_deref(), Some("sess-1"));
    }
}
