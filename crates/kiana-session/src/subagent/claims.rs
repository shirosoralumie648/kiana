//! Structured handoffs and deterministic conflict detection for overlapping Worker scopes.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimRecord {
    pub worker_id: String,
    /// Canonical repository-relative scope shared by all Workers in a delegation.
    pub scope_path: String,
    pub symbol: String,
    /// One normalized value or proposition per scope and symbol.
    pub assertion: String,
    /// Hash of the source baseline for this scope and symbol, using a shared digest format.
    pub evidence_hash: String,
    /// Time at which the Worker observed its source baseline.
    pub timestamp_ms: u64,
    pub confidence: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlapPolicy {
    #[default]
    Optional,
    /// Flag each scope and symbol that lacks a second independent Worker observation.
    Required,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimGroup {
    pub scope_path: String,
    pub symbol: String,
    pub claims: Vec<ClaimRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimConflictKind {
    ContradictoryAssertion,
    /// Different source fingerprints observed at different times, requiring baseline verification.
    StaleBaseline {
        older_worker_id: String,
    },
    /// Different source fingerprints observed at the same time, with no recency tie-breaker.
    DifferentBaseline,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimConflict {
    pub left: ClaimRecord,
    pub right: ClaimRecord,
    pub kinds: Vec<ClaimConflictKind>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConflictReport {
    /// Agreed or, under Optional overlap, independent claims that can all be retained.
    pub merged: Vec<ClaimGroup>,
    pub conflicts: Vec<ClaimConflict>,
    pub missing_overlap: Vec<ClaimGroup>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ClaimConflictAggregator {
    overlap_policy: OverlapPolicy,
}

impl ClaimConflictAggregator {
    pub fn new(overlap_policy: OverlapPolicy) -> Self {
        Self { overlap_policy }
    }

    /// Keep each Worker's latest observations, then compare claims only across Workers.
    /// Preserve the original observations so the caller can verify and arbitrate disagreements.
    pub fn aggregate(&self, claims: &[ClaimRecord]) -> ConflictReport {
        let mut groups = BTreeMap::<_, BTreeMap<_, Vec<&ClaimRecord>>>::new();
        for claim in claims {
            let worker = groups
                .entry((&claim.scope_path, &claim.symbol))
                .or_default()
                .entry(&claim.worker_id)
                .or_default();
            if let Some(current) = worker.first() {
                match claim.timestamp_ms.cmp(&current.timestamp_ms) {
                    Ordering::Greater => worker.clear(),
                    Ordering::Equal if !worker.contains(&claim) => {}
                    Ordering::Equal | Ordering::Less => continue,
                }
            }
            worker.push(claim);
        }

        let mut report = ConflictReport::default();
        for ((scope_path, symbol), workers) in groups {
            let has_overlap = workers.len() > 1;
            let claims: Vec<_> = workers.into_values().flatten().cloned().collect();
            let conflicts_before = report.conflicts.len();
            retain_conflicts(&claims, &mut report.conflicts);
            if report.conflicts.len() != conflicts_before {
                continue;
            }
            let group = ClaimGroup {
                scope_path: scope_path.clone(),
                symbol: symbol.clone(),
                claims,
            };
            if self.overlap_policy == OverlapPolicy::Required && !has_overlap {
                report.missing_overlap.push(group);
            } else {
                report.merged.push(group);
            }
        }
        report
    }
}

fn retain_conflicts(claims: &[ClaimRecord], conflicts: &mut Vec<ClaimConflict>) {
    for (index, left) in claims.iter().enumerate() {
        for right in &claims[index + 1..] {
            if left.worker_id == right.worker_id {
                continue;
            }
            let mut kinds = Vec::new();
            if left.assertion != right.assertion {
                kinds.push(ClaimConflictKind::ContradictoryAssertion);
            }
            if left.evidence_hash != right.evidence_hash {
                let older = match left.timestamp_ms.cmp(&right.timestamp_ms) {
                    Ordering::Less => Some(left),
                    Ordering::Greater => Some(right),
                    Ordering::Equal => None,
                };
                kinds.push(match older {
                    Some(claim) => ClaimConflictKind::StaleBaseline {
                        older_worker_id: claim.worker_id.clone(),
                    },
                    None => ClaimConflictKind::DifferentBaseline,
                });
            }
            if !kinds.is_empty() {
                conflicts.push(ClaimConflict {
                    left: left.clone(),
                    right: right.clone(),
                    kinds,
                });
            }
        }
    }
}
