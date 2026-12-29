//! Cross-client context and cache projection views.

use super::*;

// ============================================================================
// 5. ContextProjection
// ============================================================================

/// Round-trippable cache miss counter for [`ContextProjection`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CacheMissCountView {
    pub requests: u64,
    pub tokens: u64,
}

impl From<CacheMissCount> for CacheMissCountView {
    fn from(value: CacheMissCount) -> Self {
        Self {
            requests: value.requests,
            tokens: value.tokens,
        }
    }
}

/// Round-trippable cache ledger view for [`ContextProjection`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CacheLedgerView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_reason: Option<String>,
    pub normal_suffix_growth: CacheMissCountView,
    pub compaction_repay: CacheMissCountView,
    pub upstream_ttl_expired: CacheMissCountView,
    pub model_or_prefix_changed: CacheMissCountView,
    pub provider_miss: CacheMissCountView,
}

impl From<CacheLedgerSnapshot> for CacheLedgerView {
    fn from(value: CacheLedgerSnapshot) -> Self {
        Self {
            latest_reason: value.latest_reason.map(|reason| match reason {
                CacheMissReason::NormalSuffixGrowth => "normal_suffix_growth".to_owned(),
                CacheMissReason::CompactionRepay => "compaction_repay".to_owned(),
                CacheMissReason::UpstreamTtlExpired => "upstream_ttl_expired".to_owned(),
                CacheMissReason::ModelOrPrefixChanged => "model_or_prefix_changed".to_owned(),
                CacheMissReason::ProviderMiss => "provider_miss".to_owned(),
            }),
            normal_suffix_growth: value.normal_suffix_growth.into(),
            compaction_repay: value.compaction_repay.into(),
            upstream_ttl_expired: value.upstream_ttl_expired.into(),
            model_or_prefix_changed: value.model_or_prefix_changed.into(),
            provider_miss: value.provider_miss.into(),
        }
    }
}

/// One attributed item inside a [`ContextBucketView`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ContextItemView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excludable: Option<bool>,
}

/// One of the 5 token buckets in [`ContextProjection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ContextBucketView {
    pub kind: String,
    pub tokens: u64,
    #[serde(default)]
    pub items: Vec<ContextItemView>,
}

/// One of the 7 layered system-prompt sections in [`ContextProjection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SystemPromptLayerView {
    pub layer: usize,
    pub cache: String,
    pub tokens: u64,
    #[serde(default)]
    pub sections: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_prompt: Option<String>,
}

/// Projection #5: Pre-flight `ContextXRay` buckets, 7 layered system prompt sections,
/// cache ledger, and active `ContextControls` (pinned files & excluded memories).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ContextProjection {
    pub identity: ExecutionIdentity,
    pub context_revision: u64,
    /// `false` until the first model request populates pre-flight context (honest unavailability).
    pub available: bool,
    pub window_limit: u64,
    pub total_tokens: u64,
    pub cache_hit_ratio: f64,
    #[serde(default)]
    pub buckets: Vec<ContextBucketView>,
    #[serde(default)]
    pub system_prompt_layers: Vec<SystemPromptLayerView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_ledger: Option<CacheLedgerView>,
    #[serde(default)]
    pub pinned_files: Vec<String>,
    #[serde(default)]
    pub excluded_memory: Vec<String>,
}

impl ContextProjection {
    pub fn to_canonical_json(&self) -> Result<String, serde_json::Error> {
        to_canonical_json(self)
    }
}
