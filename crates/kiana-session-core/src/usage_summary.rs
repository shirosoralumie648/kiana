//! WP19-S7 单会话用量汇总，输出用量和缓存浪费的稳定 JSON 形状。

use serde::Serialize;

use crate::cache_stats::{
    ColdStartAttribution, ModelPriceSource, PerfectCacheAttribution, compute_cache_waste,
    compute_cold_start_attribution, compute_perfect_cache_attribution,
};
use crate::cost_summary::{ModelCostEntry, model_cost_entries, session_usage_totals, total_tokens};
use crate::session_manager::SessionEntry;
use kiana_ai::types::ModelCostRates;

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
    /// 仅在调用带定价的离线构造入口时提供。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_attribution: Option<CacheAttributionReport>,
}

/// 理想上界与首次切换冷启动假设，分别保留而非替代实际用量。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheAttributionReport {
    pub ideal: PerfectCacheAttribution,
    pub cold_start: ColdStartAttribution,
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
            cache_attribution: None,
        }
    }

    /// 为离线报告附上两种缓存假设；费率按 provider、模型和 prompt 长度查询。
    pub fn from_entries_with_rates(
        entries: &[SessionEntry],
        prices: &dyn ModelPriceSource,
        budget_remaining: Option<f64>,
        mut rates_for: impl FnMut(&str, &str, u64) -> Option<ModelCostRates>,
    ) -> Self {
        let mut report = Self::from_entries(entries, prices, budget_remaining);
        let mut snapshot = std::collections::HashMap::new();
        let mut frozen_rates = |provider: &str, model: &str, prompt: u64| {
            snapshot
                .entry((provider.to_owned(), model.to_owned(), prompt))
                .or_insert_with(|| rates_for(provider, model, prompt))
                .clone()
        };
        report.cache_attribution = Some(CacheAttributionReport {
            ideal: compute_perfect_cache_attribution(entries, &mut frozen_rates),
            cold_start: compute_cold_start_attribution(entries, &mut frozen_rates),
        });
        report
    }

    /// Serializes the usage summary using the shared JSON formatter.
    pub fn to_json_string(&self) -> String {
        kiana_json::js_object::stringify(
            &serde_json::to_value(self).expect("usage summary contains only JSON values"),
        )
    }
}
