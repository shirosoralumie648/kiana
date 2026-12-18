//! Local evidence from completed inference, independent of exported telemetry.
//! Never retain messages, URLs, headers, error text or raw provider values.
use std::collections::{BTreeSet, HashMap};

use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Model, ModelThinkingLevel, StopReason,
};
use serde::Serialize;

use super::super::{ModelRuntime, Mutex, lock};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelObservations {
    pub successes: u64,
    pub max_observed_input: Option<u64>,
    pub max_observed_output: Option<u64>,
    pub reasoning_seen: bool,
    pub tool_calls_seen: bool,
    /// A successful response does not prove that a requested level was honored.
    pub requested_levels: BTreeSet<ModelThinkingLevel>,
}

impl ModelObservations {
    fn record(&mut self, message: &AssistantMessage) {
        self.successes = self.successes.saturating_add(1);
        let usage = &message.usage;
        let input = usage
            .input
            .saturating_add(usage.cache_read)
            .saturating_add(usage.cache_write);
        if input > 0 {
            self.max_observed_input = self.max_observed_input.max(Some(input));
        }
        if usage.output > 0 {
            self.max_observed_output = self.max_observed_output.max(Some(usage.output));
        }
        self.reasoning_seen |= usage.reasoning.is_some_and(|tokens| tokens > 0)
            || message
                .content
                .iter()
                .any(|block| matches!(block, AssistantContentBlock::Thinking(_)));
        self.tool_calls_seen |= message
            .content
            .iter()
            .any(|block| matches!(block, AssistantContentBlock::ToolCall(_)));
        if let Some(level) = message.thinking_level {
            self.requested_levels.insert(level);
        }
    }
}

type Route = (String, String, String);

fn route(model: &Model) -> Route {
    (model.provider.clone(), model.id.clone(), model.api.clone())
}

#[derive(Default)]
pub(super) struct Observations(Mutex<HashMap<Route, ModelObservations>>);

impl Observations {
    pub(super) fn clear(&self, provider: Option<&str>) {
        lock(&self.0).retain(|(id, _, _), _| provider.is_some_and(|p| id != p));
    }
}

impl ModelRuntime {
    /// Called with the original assistant event before extension replacement.
    pub fn observe_model_response(&self, model: &Model, message: &AssistantMessage) {
        if !matches!(
            message.stop_reason,
            StopReason::Stop | StopReason::Length | StopReason::ToolUse
        ) || model.api.is_empty()
            || message.api != model.api
            || message.provider != model.provider
            || message.model != model.id
        {
            return;
        }
        lock(&self.inner.gateway_catalogs.observations.0)
            .entry(route(model))
            .or_default()
            .record(message);
    }

    /// Observations are local to this runtime and invalidated on credential/config reload.
    pub fn model_observations(&self, model: &Model) -> Option<ModelObservations> {
        lock(&self.inner.gateway_catalogs.observations.0)
            .get(&route(model))
            .cloned()
    }
}
