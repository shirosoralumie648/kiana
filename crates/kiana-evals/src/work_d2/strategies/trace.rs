//! Deterministic admission and bounded plugin review for archived observations.

use std::collections::BTreeMap;

use kiana_session::work_d0::{ObservationId, WorkUid};
use tokio_util::sync::CancellationToken;

use crate::work_d2::invalidation::RestoredObservation;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TraceMode {
    #[default]
    Disabled,
    Plugin {
        token_budget: u64,
    },
}

/// 已通过 Work、唯一 ID 和恢复预算检查的历史候选。
#[derive(Debug)]
pub struct DeterministicTraceAdmission<'a> {
    candidates: Vec<&'a RestoredObservation>,
}

impl<'a> DeterministicTraceAdmission<'a> {
    pub fn new(work: &WorkUid, candidates: &'a [RestoredObservation], restore_budget: u64) -> Self {
        let mut by_id = BTreeMap::new();
        for candidate in candidates {
            if candidate.work() == work {
                by_id
                    .entry(candidate.observation_id())
                    .and_modify(|known: &mut Option<&RestoredObservation>| {
                        if *known != Some(candidate) {
                            *known = None;
                        }
                    })
                    .or_insert(Some(candidate));
            }
        }
        let mut remaining = restore_budget;
        let candidates = by_id
            .into_values()
            .flatten()
            .filter(|candidate| {
                let Some(next) = remaining.checked_sub(candidate.tokens()) else {
                    return false;
                };
                remaining = next;
                true
            })
            .collect();
        Self { candidates }
    }

    pub fn candidates(&self) -> &[&'a RestoredObservation] {
        &self.candidates
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceProposal {
    pub observation_id: ObservationId,
    pub rationale: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceReview {
    pub proposals: Vec<TraceProposal>,
    /// 插件独立计量的总 token 数。
    pub tokens: u64,
}

#[allow(clippy::double_must_use)]
#[async_trait::async_trait(?Send)]
pub trait TracePlugin {
    /// 只复查已准入候选，调用提供者前须确保其请求和回复预算在上限内。
    async fn review(
        &self,
        candidates: &[&RestoredObservation],
        token_budget: u64,
        cancel: &CancellationToken,
    ) -> Option<TraceReview>;
}

#[derive(Debug, Default)]
pub struct TraceHook {
    pub mode: TraceMode,
}

#[derive(Debug)]
pub struct TraceOutcome<'a> {
    pub admission: DeterministicTraceAdmission<'a>,
    pub review: Option<TraceReview>,
}

impl TraceHook {
    /// 插件提案独立于确定性准入，取消或预算不足时直接使用原准入结果。
    pub async fn review<'a>(
        &self,
        admission: DeterministicTraceAdmission<'a>,
        plugin: Option<&dyn TracePlugin>,
        cancel: &CancellationToken,
    ) -> TraceOutcome<'a> {
        let mut outcome = TraceOutcome {
            admission,
            review: None,
        };
        let (TraceMode::Plugin { token_budget }, Some(plugin)) = (self.mode, plugin) else {
            return outcome;
        };
        let candidates = outcome.admission.candidates();
        if token_budget == 0 || candidates.is_empty() || cancel.is_cancelled() {
            return outcome;
        }
        let response = tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            result = plugin.review(candidates, token_budget, cancel) => result,
        };
        if let Some(review) = response
            && !cancel.is_cancelled()
            && review.tokens <= token_budget
            && review.proposals.iter().all(|proposal| {
                candidates
                    .binary_search_by(|candidate| {
                        candidate.observation_id().cmp(&proposal.observation_id)
                    })
                    .is_ok()
            })
        {
            outcome.review = Some(review);
        }
        outcome
    }
}
