use std::collections::BTreeSet;

use serde::Serialize;

use super::RecallReport;
use crate::sync_layers::MemoryLayer;

/// Structured result for a collapsible recall badge.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct RecallReceipt {
    pub recalled: Vec<RecallReceiptItem>,
    /// Layer/id keys of recalled topics, suitable for deduping request-context delivery.
    pub dedup: BTreeSet<(MemoryLayer, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecallReceiptItem {
    pub id: String,
    pub title: String,
    pub layer: MemoryLayer,
    pub relevance: u16,
    pub stale: bool,
    /// 查询命中旧名称时记录该旧名称。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_alias: Option<String>,
}

impl RecallReport {
    /// Convert the delivered selection into a UI receipt, without exposing memory bodies.
    pub fn receipt(&self) -> RecallReceipt {
        RecallReceipt {
            recalled: self
                .selected
                .iter()
                .map(|entry| RecallReceiptItem {
                    id: entry.id.clone(),
                    title: entry.name.clone(),
                    layer: entry.layer,
                    relevance: entry.relevance,
                    stale: entry.requires_reverification,
                    matched_alias: entry.matched_alias.clone(),
                })
                .collect(),
            dedup: self
                .selected
                .iter()
                .map(|entry| (entry.layer, entry.id.clone()))
                .collect(),
        }
    }
}
