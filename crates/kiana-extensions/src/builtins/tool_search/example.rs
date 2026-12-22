//! Maintainer-reviewed first-discovery example for an opt-in, read-only trial.
//! No server text, live values or user history is ever used as an example.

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

pub(super) async fn reviewed(
    tools: &dyn ToolSearchTools,
    candidate: &ToolInfo,
    trial: &mut ReviewedExampleTrial,
) -> Option<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    if trial.budget_bytes == 0
        || now.as_millis() > u128::from(trial.valid_until_ms)
        || candidate.name != "mcp__ci__builds"
        || candidate.annotations.as_ref()?.read_only_hint != Some(true)
    {
        return None;
    }
    let contract: Value = serde_json::from_str(include_str!("builds_v1.json")).ok()?;
    if contract["service"] != trial.service
        || contract["version"] != trial.version
        || contract["name"] != candidate.name
        || contract["input"] != candidate.parameters
    {
        return None;
    }
    let schema = tools.output_schema(&candidate.name).await?;
    let output = schema.pointer("/properties/structuredContent")?;
    let example = &contract["example"];
    if output != &contract["output"]
        || !kiana_ai::utils::validation::check_json_schema(output, example)
    {
        return None;
    }
    let text = format!(
        "\n  Reviewed output example v{} (use IDs from the live result): {}",
        trial.version,
        kiana_json::stringify(example)
    );
    if text.len() > 512 {
        return None;
    }
    trial.budget_bytes = trial.budget_bytes.checked_sub(text.len())?;
    Some(text)
}
