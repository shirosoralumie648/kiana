//! Shared model fallback policy used by session and durable generation.

use std::collections::{BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::auth::types::AuthOperationOptions;
use crate::models::Models;
use crate::types::{AssistantContentBlock, AssistantMessage, Message, Model, StopReason};
use crate::utils::abort::AbortScope;

/// Number of consecutive overload responses before trying another model.
pub const MAX_OVERLOADED_ATTEMPTS: u32 = 3;

/// Recognize HTTP 529 and overload bodies, including errors without an HTTP status.
pub fn is_overload_error(error_message: Option<&str>) -> bool {
    let Some(message) = error_message else {
        return false;
    };
    let message = message.trim().to_ascii_lowercase();
    // Accept the provider HTTP/JSON status forms without treating durations like "529 ms"
    // in transport errors as HTTP statuses.
    let mut previous = "";
    let status = message
        .split(|character: char| character.is_whitespace() || "():,{}[]\"".contains(character))
        .filter(|word| !word.is_empty())
        .find_map(|word| {
            let prefix = std::mem::replace(&mut previous, word);
            if word.len() == 3
                && (matches!(
                    prefix,
                    "" | "error" | "status" | "code" | "statuscode" | "status_code" | "http"
                ) || prefix.starts_with("http/"))
            {
                return word
                    .parse::<u16>()
                    .ok()
                    .filter(|status| (400..=599).contains(status));
            }
            None
        });
    match status {
        Some(529) => true,
        Some(429 | 503) => false,
        _ => message.contains("overloaded"),
    }
}

/// Update the length of the consecutive overload streak.
pub fn count_overloads(previous: u32, message: &AssistantMessage) -> u32 {
    if message.stop_reason == StopReason::Error
        && is_overload_error(message.error_message.as_deref())
    {
        previous.saturating_add(1)
    } else {
        0
    }
}

/// Remove provider-bound blocks from a request copy and return the number removed.
pub fn strip_signature_blocks(messages: &mut [Message]) -> usize {
    messages
        .iter_mut()
        .filter_map(|message| match message {
            Message::Assistant(message) => Some(message),
            _ => None,
        })
        .map(|message| {
            let original = message.content.len();
            // Anthropic and Bedrock represent redacted thinking with the same variant.
            message
                .content
                .retain(|block| !matches!(block, AssistantContentBlock::Thinking(_)));
            original - message.content.len()
        })
        .sum()
}

fn model_key(provider: &str, id: &str) -> String {
    format!("{provider}/{id}")
}

/// Ordered fallback candidates and the models already visited by this request.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct FallbackChain {
    remaining: VecDeque<String>,
    seen: BTreeSet<String>,
}

impl FallbackChain {
    pub fn new(references: Vec<String>, provider: &str, id: &str) -> Self {
        Self {
            remaining: references.into(),
            seen: BTreeSet::from([model_key(provider, id)]),
        }
    }

    /// Mark a model as visited and return `true` on its first visit.
    pub fn skip(&mut self, provider: &str, id: &str) -> bool {
        self.seen.insert(model_key(provider, id))
    }

    /// Find the next unvisited model with usable credentials.
    pub async fn next(
        &mut self,
        models: &dyn Models,
        find: impl Fn(&str) -> Option<Model>,
        signal: &AbortScope,
        mut warn: impl FnMut(String),
    ) -> Option<Model> {
        while let Some(reference) = self.remaining.pop_front() {
            if signal.is_aborted() {
                break;
            }
            let Some(model) = find(&reference) else {
                warn(format!("Unknown fallback model: {reference}"));
                continue;
            };
            if !self.skip(&model.provider, &model.id) {
                continue;
            }
            let auth = models.check_auth(
                &model.provider,
                AuthOperationOptions {
                    signal: Some(signal.clone()),
                },
            );
            let available = tokio::select! {
                biased;
                () = signal.cancelled() => return None,
                auth = auth => matches!(auth, Ok(Some(_))),
            };
            if available {
                return Some(model);
            }
            warn(format!(
                "Skipping fallback model {}: no credentials for {}",
                model_key(&model.provider, &model.id),
                model.provider
            ));
        }
        None
    }
}

pub const FALLBACK_SWITCH_EVENT: &str = "fallback_model_switched";

/// Event data recorded when a fallback model replaces an overloaded model.
#[derive(Debug, Clone, Serialize)]
pub struct FallbackSwitch {
    #[serde(rename = "type")]
    kind: &'static str,
    pub from: String,
    pub to: String,
    pub reason: String,
    pub attempts: u32,
    pub warning: String,
}

impl FallbackSwitch {
    pub fn new(from: &Model, to: &Model) -> Self {
        Self {
            kind: FALLBACK_SWITCH_EVENT,
            from: model_key(&from.provider, &from.id),
            to: model_key(&to.provider, &to.id),
            reason: "overloaded".to_owned(),
            attempts: MAX_OVERLOADED_ATTEMPTS,
            warning: format!(
                "Switched to {} due to high demand for {}",
                to.name, from.name
            ),
        }
    }
}
