//! Maintainer-reviewed first-discovery example for an opt-in, read-only trial.
//! No server text, live values or user history is ever used as an example.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use kiana_ext_api::types::ToolInfo;
use serde_json::Value;
use tokio::sync::Mutex as AsyncMutex;

use super::tool::ToolSearchTools;
use crate::builtins::mcp::contract::normalize_schema;

/// Only a trusted host can opt in, pin the reviewed service version and allocate space.
/// Production hosts have no trial by default. Expiry and byte budget apply per search.
#[derive(Clone, Copy)]
pub struct ReviewedExampleTrial {
    /// Service alias verified by the host.
    pub service: &'static str,
    /// Version of the reviewed tool contract, including units and semantics.
    pub version: u64,
    /// Inclusive last instant approved for this trial, in Unix milliseconds.
    pub valid_until_ms: u64,
    /// Remaining model-visible UTF-8 bytes reserved for examples.
    pub budget_bytes: usize,
}

/// The normalized contract from the last example shown for one tool in this definition.
#[derive(Clone)]
pub(super) struct ShownReviewedExample {
    service: &'static str,
    version: u64,
    input: Value,
    output: Value,
}

/// Outcome of checking whether a reviewed example still matches the live contract.
enum ReviewedExample {
    Current {
        text: String,
        shown: ShownReviewedExample,
    },
    Invalidated(String),
    NotShown,
}

const INVALIDATED_TEXT: &str = "\n  Previous reviewed output example is no longer valid because the tool contract changed. Use IDs from the live result, not the old example.";

fn take_budget(trial: &mut ReviewedExampleTrial, bytes: usize) -> bool {
    let Some(remaining) = trial.budget_bytes.checked_sub(bytes) else {
        return false;
    };
    trial.budget_bytes = remaining;
    true
}

fn invalidated(trial: &mut ReviewedExampleTrial) -> ReviewedExample {
    if take_budget(trial, INVALIDATED_TEXT.len()) {
        ReviewedExample::Invalidated(INVALIDATED_TEXT.to_owned())
    } else {
        ReviewedExample::NotShown
    }
}

/// Per-definition state of reviewed contracts that were actually shown to the model.
///
/// Each tool gets its own async gate so overlapping discoveries of the same tool are
/// serialized: only one caller can observe the shown record, emit the one-time
/// invalidation hint, and clear it.
type ReviewedExampleSlot = Arc<AsyncMutex<Option<ShownReviewedExample>>>;

#[derive(Default)]
pub(super) struct ShownReviewedExamples {
    slots: Mutex<HashMap<String, ReviewedExampleSlot>>,
}

impl ShownReviewedExamples {
    fn slot(&self, tool_name: &str) -> ReviewedExampleSlot {
        let mut slots = self.slots.lock().unwrap_or_else(|error| error.into_inner());
        slots
            .entry(tool_name.to_owned())
            .or_insert_with(|| Arc::new(AsyncMutex::new(None)))
            .clone()
    }
}

/// Review a candidate and update the session-local record of its last shown example.
pub(super) async fn review_and_record(
    tools: &dyn ToolSearchTools,
    candidate: &ToolInfo,
    trial: &mut ReviewedExampleTrial,
    tool_name: &str,
    shown_examples: &ShownReviewedExamples,
) -> Option<String> {
    let slot = shown_examples.slot(tool_name);
    let mut shown = slot.lock().await;
    match reviewed(tools, candidate, trial, shown.as_ref()).await {
        ReviewedExample::Current {
            text,
            shown: current,
        } => {
            *shown = Some(current);
            Some(text)
        }
        ReviewedExample::Invalidated(text) => {
            *shown = None;
            Some(text)
        }
        ReviewedExample::NotShown => None,
    }
}

fn normalized_schema(value: &Value) -> Value {
    let mut normalized = value.clone();
    normalize_schema(&mut normalized);
    normalized
}

async fn reviewed(
    tools: &dyn ToolSearchTools,
    candidate: &ToolInfo,
    trial: &mut ReviewedExampleTrial,
    previously_shown: Option<&ShownReviewedExample>,
) -> ReviewedExample {
    let now = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(now) => now,
        Err(_) => return ReviewedExample::NotShown,
    };
    if trial.budget_bytes == 0
        || now.as_millis() > u128::from(trial.valid_until_ms)
        || candidate.name != "mcp__ci__builds"
        || candidate
            .annotations
            .as_ref()
            .and_then(|annotations| annotations.read_only_hint)
            != Some(true)
    {
        return ReviewedExample::NotShown;
    }
    if let Some(previous) = previously_shown
        && previous.service == trial.service
        && previous.version != trial.version
    {
        return invalidated(trial);
    }
    let contract: Value = match serde_json::from_str(include_str!("builds_v1.json")) {
        Ok(contract) => contract,
        Err(_) => return ReviewedExample::NotShown,
    };
    if contract["service"] != trial.service
        || contract["version"] != trial.version
        || contract["name"] != candidate.name
    {
        return ReviewedExample::NotShown;
    }
    let input = normalized_schema(&candidate.parameters);
    if previously_shown
        .is_some_and(|previous| previous.service == trial.service && input != previous.input)
    {
        return invalidated(trial);
    }
    if input != normalized_schema(&contract["input"]) {
        return ReviewedExample::NotShown;
    }
    let schema = match tools.output_schema(&candidate.name).await {
        Some(schema) => schema,
        None => return ReviewedExample::NotShown,
    };
    let output = output_schema(&schema).map(normalized_schema);
    if previously_shown.is_some_and(|previous| {
        previous.service == trial.service && output.as_ref() != Some(&previous.output)
    }) {
        return invalidated(trial);
    }
    let Some(output) = output else {
        return ReviewedExample::NotShown;
    };
    if output != normalized_schema(&contract["output"]) {
        return ReviewedExample::NotShown;
    }
    let example = &contract["example"];
    if !kiana_ai::utils::validation::check_json_schema(&output, example) {
        return ReviewedExample::NotShown;
    }
    let text = format!(
        "\n  Reviewed output example v{} (use IDs from the live result): {}",
        trial.version,
        kiana_json::stringify(example)
    );
    if text.len() > 512 || !take_budget(trial, text.len()) {
        return ReviewedExample::NotShown;
    }
    ReviewedExample::Current {
        text,
        shown: ShownReviewedExample {
            service: trial.service,
            version: trial.version,
            input,
            output,
        },
    }
}

fn output_schema(schema: &Value) -> Option<&Value> {
    schema.pointer("/properties/structuredContent")
}
