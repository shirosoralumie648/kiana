//! Session costs, elapsed time and line counts backed by persisted tool evidence.

use kiana_agent_core::types::AgentMessage;
use kiana_ai::model_catalog::js_date_parse;
use kiana_ai::types::Message;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::session_manager::SessionEntry;
use crate::usage_totals::{
    UsageTotals, add_usage_to_totals, create_usage_totals, get_usage_cost_breakdown,
};

/// Usage and cost totals attributed to one model in a session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCostEntry {
    pub model: String,
    pub cost_usd: f64,
    pub tokens: f64,
}

/// Aggregated session costs and the contributing per-model entries.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostSummary {
    pub total_cost_usd: f64,
    pub api_duration_ms: f64,
    pub wall_duration_ms: f64,
    pub lines_added: u64,
    pub lines_removed: u64,
    pub lines_unknown_tools: u64,
    pub models: Vec<ModelCostEntry>,
}

impl CostSummary {
    /// Wall time spans the first recorded event through the last event or API completion.
    pub fn from_entries(entries: &[SessionEntry]) -> Self {
        let mut summary = Self {
            total_cost_usd: session_usage_totals(entries).cost,
            models: model_cost_entries(entries),
            ..Self::default()
        };
        let mut start = f64::INFINITY;
        let mut end = f64::NEG_INFINITY;
        for entry in entries {
            if let Some((entry_start, entry_end)) = entry_time_span(entry) {
                start = start.min(entry_start);
                end = end.max(entry_end);
            }
            if let Some(assistant) = entry.message().and_then(AgentMessage::as_assistant) {
                summary.api_duration_ms += assistant.duration_ms.unwrap_or_default();
            }
            match entry.message() {
                Some(AgentMessage::Standard(Message::ToolResult(result))) => {
                    summary.count_tool_patch(&result.tool_name, result.details.as_ref());
                }
                Some(AgentMessage::Custom(message))
                    if message.get("role").and_then(Value::as_str) == Some("toolResult") =>
                {
                    if let Some(name) = message.get("toolName").and_then(Value::as_str) {
                        summary.count_tool_patch(name, message.get("details"));
                    }
                }
                _ => {}
            }
        }
        summary.wall_duration_ms = (end - start).max(0.0);
        summary
    }

    /// Serializes the cost summary using the shared JSON formatter.
    pub fn to_json_string(&self) -> String {
        kiana_json::js_object::stringify(
            &serde_json::to_value(self).expect("cost summary contains only JSON values"),
        )
    }

    fn count_tool_patch(&mut self, tool: &str, details: Option<&Value>) {
        if !matches!(tool, "edit" | "write") {
            return;
        }
        let patch = details
            .filter(|details| !patch_truncated(details))
            .and_then(|details| details.get("patch"))
            .and_then(Value::as_str);
        let Some(patch) = patch else {
            self.lines_unknown_tools += 1;
            return;
        };
        let mut in_hunk = false;
        for line in patch.lines() {
            if line.starts_with("@@ ") {
                in_hunk = true;
            } else if line.starts_with("diff --git ") {
                in_hunk = false;
            } else if !in_hunk && (line.starts_with("+++") || line.starts_with("---")) {
                continue;
            } else if line.starts_with('+') {
                self.lines_added += 1;
            } else if line.starts_with('-') {
                self.lines_removed += 1;
            }
        }
    }
}

fn patch_truncated(details: &Value) -> bool {
    ["truncated", "patchTruncated"]
        .into_iter()
        .any(|field| details.get(field).and_then(Value::as_bool) == Some(true))
        || details.get("truncation").is_some_and(|value| match value {
            Value::Object(fields) => {
                fields.get("truncated").and_then(Value::as_bool) != Some(false)
            }
            Value::Bool(truncated) => *truncated,
            _ => false,
        })
}

/// Match SessionStats' typed accumulation in file order. Per-model totals use the
/// breakdown helper's rules for legacy raw entries and cost ordering.
pub(crate) fn session_usage_totals(entries: &[SessionEntry]) -> UsageTotals {
    let mut totals = create_usage_totals();
    for entry in entries {
        let usage = match entry {
            SessionEntry::Usage(entry) => Some(&entry.usage),
            SessionEntry::BranchSummary(entry) => entry.usage.as_ref(),
            SessionEntry::Compaction(entry) => entry.usage.as_ref(),
            SessionEntry::Message(entry) => match entry.message.as_standard() {
                Some(Message::Assistant(message)) => Some(&message.usage),
                Some(Message::ToolResult(message)) => message.usage.as_ref(),
                _ => None,
            },
            _ => None,
        };
        if let Some(usage) = usage {
            add_usage_to_totals(&mut totals, usage);
        }
    }
    totals
}

pub(crate) fn model_cost_entries(entries: &[SessionEntry]) -> Vec<ModelCostEntry> {
    get_usage_cost_breakdown(entries)
        .into_iter()
        .map(|entry| ModelCostEntry {
            model: entry.key,
            cost_usd: entry.cost,
            tokens: entry.tokens,
        })
        .collect()
}

pub(crate) fn total_tokens(totals: UsageTotals) -> u64 {
    totals
        .input
        .saturating_add(totals.output)
        .saturating_add(totals.cache_read)
        .saturating_add(totals.cache_write)
}

pub(crate) fn entry_time_span(entry: &SessionEntry) -> Option<(f64, f64)> {
    let message = entry.message();
    let timestamp = message
        .and_then(AgentMessage::timestamp)
        .map(|timestamp| timestamp as f64)
        .or_else(|| entry.timestamp().and_then(js_date_parse))?;
    let duration = message
        .and_then(AgentMessage::as_assistant)
        .and_then(|assistant| assistant.duration_ms)
        .filter(|duration| duration.is_finite() && *duration > 0.0)
        .unwrap_or_default();
    Some((timestamp, timestamp + duration))
}
