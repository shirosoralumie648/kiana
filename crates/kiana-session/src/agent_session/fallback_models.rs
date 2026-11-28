//! Shared model fallback policy used by session and durable generation.

use std::collections::{BTreeSet, VecDeque};

use kiana_ai::auth::types::AuthOperationOptions;
use kiana_ai::models::Models;
use kiana_ai::types::{AssistantContentBlock, AssistantMessage, Message, Model, StopReason};
use kiana_ai::utils::abort::AbortScope;
use serde::{Deserialize, Serialize};

use super::AgentMessage;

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

pub(crate) fn count_overloads(previous: u32, message: &AssistantMessage) -> u32 {
    if message.stop_reason == StopReason::Error
        && is_overload_error(message.error_message.as_deref())
    {
        previous.saturating_add(1)
    } else {
        0
    }
}

/// A message whose provider-bound content can be removed from a request copy.
pub(crate) trait SignatureBlocks {
    /// Remove provider-bound content and return the number of removed blocks.
    fn strip_signature_blocks(&mut self) -> usize;
}

impl SignatureBlocks for Message {
    fn strip_signature_blocks(&mut self) -> usize {
        let Message::Assistant(message) = self else {
            return 0;
        };
        let original = message.content.len();
        // Anthropic and Bedrock represent redacted thinking with the same variant.
        message
            .content
            .retain(|block| !matches!(block, AssistantContentBlock::Thinking(_)));
        original - message.content.len()
    }
}

/// Remove provider-bound blocks from assistant messages in a request copy.
pub fn strip_signature_blocks(messages: &mut [AgentMessage]) -> usize {
    messages
        .iter_mut()
        .map(SignatureBlocks::strip_signature_blocks)
        .sum()
}

pub(crate) fn model_key(provider: &str, id: &str) -> String {
    format!("{provider}/{id}")
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub(crate) struct FallbackChain {
    remaining: VecDeque<String>,
    seen: BTreeSet<String>,
}

impl FallbackChain {
    pub(crate) fn new(references: Vec<String>, provider: &str, id: &str) -> Self {
        Self {
            remaining: references.into(),
            seen: BTreeSet::from([model_key(provider, id)]),
        }
    }

    pub(crate) fn skip(&mut self, provider: &str, id: &str) -> bool {
        self.seen.insert(model_key(provider, id))
    }

    pub(crate) async fn next(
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

pub(crate) const FALLBACK_SWITCH_EVENT: &str = "fallback_model_switched";

#[derive(Debug, Clone, Serialize)]
pub(crate) struct FallbackSwitch {
    #[serde(rename = "type")]
    kind: &'static str,
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) reason: String,
    pub(crate) attempts: u32,
    pub(crate) warning: String,
}

impl FallbackSwitch {
    pub(crate) fn new(from: &Model, to: &Model) -> Self {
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
