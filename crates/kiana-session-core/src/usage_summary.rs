//! Stable JSON summary for session usage and cache waste.

use serde::Serialize;

use crate::cache_stats::{ModelPriceSource, compute_cache_waste};
use crate::cost_summary::{ModelCostEntry, model_cost_entries, session_usage_totals, total_tokens};
use crate::session_manager::SessionEntry;

/// Token and usage totals accumulated from persisted session entries.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_cost_usd: f64,
    pub cache_waste_cost: f64,
    pub models: Vec<ModelCostEntry>,
    pub budget_remaining: Option<f64>,
}

impl UsageSummary {
    /// Aggregates usage for the supplied session entries and scope.
    pub fn from_entries(
        entries: &[SessionEntry],
        prices: &dyn ModelPriceSource,
        budget_remaining: Option<f64>,
    ) -> Self {
        let totals = session_usage_totals(entries);
        Self {
            total_tokens: total_tokens(totals),
            input_tokens: totals.input,
            output_tokens: totals.output,
            cache_read_tokens: totals.cache_read,
            cache_write_tokens: totals.cache_write,
            total_cost_usd: totals.cost,
            cache_waste_cost: compute_cache_waste(entries, prices).missed_cost,
            models: model_cost_entries(entries),
            budget_remaining,
        }
    }

    /// Serializes the usage summary using the shared JSON formatter.
    pub fn to_json_string(&self) -> String {
        kiana_json::js_object::stringify(
            &serde_json::to_value(self).expect("usage summary contains only JSON values"),
        )
    }
}
