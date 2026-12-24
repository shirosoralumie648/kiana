//! Maintainer-reviewed first-discovery example for an opt-in, read-only trial.
//! No server text, live values or user history is ever used as an example.

use std::collections::HashMap;
use std::sync::Mutex;

use kiana_ext_api::types::ToolInfo;
use serde_json::Value;

use super::tool::ToolSearchTools;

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

/// The reviewed contract from the last example shown for one tool in this definition.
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
pub(super) type ShownReviewedExamples = Mutex<HashMap<String, ShownReviewedExample>>;

/// Review a candidate and update the session-local record of its last shown example.
pub(super) async fn review_and_record(
    tools: &dyn ToolSearchTools,
    candidate: &ToolInfo,
    trial: &mut ReviewedExampleTrial,
    tool_name: &str,
    shown_examples: &ShownReviewedExamples,
) -> Option<String> {
    let previous = {
        let shown = shown_examples
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        shown.get(tool_name).cloned()
    };
    match reviewed(tools, candidate, trial, previous.as_ref()).await {
        ReviewedExample::Current { text, shown } => {
            shown_examples
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(tool_name.to_owned(), shown);
            Some(text)
        }
        ReviewedExample::Invalidated(text) => {
            shown_examples
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(tool_name);
            Some(text)
        }
        ReviewedExample::NotShown => None,
    }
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
    if previously_shown.is_some_and(|previous| {
        previous.service == trial.service && candidate.parameters != previous.input
    }) {
        return invalidated(trial);
    }
    if candidate.parameters != contract["input"] {
        return ReviewedExample::NotShown;
    }
    let schema = match tools.output_schema(&candidate.name).await {
        Some(schema) => schema,
        None => return ReviewedExample::NotShown,
    };
    let output = output_schema(&schema);
    if previously_shown.is_some_and(|previous| {
        previous.service == trial.service && output != Some(&previous.output)
    }) {
        return invalidated(trial);
    }
    let Some(output) = output else {
        return ReviewedExample::NotShown;
    };
    let example = &contract["example"];
    if output != &contract["output"]
        || !kiana_ai::utils::validation::check_json_schema(output, example)
    {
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
            input: candidate.parameters.clone(),
            output: output.clone(),
        },
    }
}

fn output_schema(schema: &Value) -> Option<&Value> {
    schema.pointer("/properties/structuredContent")
}
