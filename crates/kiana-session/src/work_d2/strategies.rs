//! C1/C2 归档投影、C3 稀疏协议与 TRACE 复查扩展。

use std::collections::{BTreeMap, BTreeSet};

use kiana_ai::ToolCall;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::work_d0::observation::{ContentAddressedArchive, ObservationError};
use crate::work_d0::{ArchiveId, Digest, EvidenceRef, IntentRevision, ObservationId, WorkUid};
use crate::work_d1::types::StepId;

use super::invalidation::RestoredObservation;
use super::types::{ContextStrategy, EvidenceRevision};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryKind {
    MaskedToolResult,
    RefoldedObservation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivePlaceholder {
    pub observation_id: ObservationId,
    pub archive_id: ArchiveId,
    pub digest: Digest,
    pub summary_kind: SummaryKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolResultPayload {
    Original(Vec<u8>),
    Archived(ArchivePlaceholder),
}

/// 调用和结果作为一个完整单元投影。未完成的调用由宿主留在近期上下文。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolExchange {
    pub work: WorkUid,
    pub call: ToolCall,
    pub tool_call_id: String,
    pub observation_id: ObservationId,
    pub result: ToolResultPayload,
}

#[derive(Debug, thiserror::Error)]
pub enum ArchiveStrategyError {
    #[error("archive strategy input belongs to a different Work")]
    CrossWork,
    #[error("tool exchange has a mismatched call/result pair or observation ID")]
    InvalidPair,
    #[error("observation {0:?} already has different archived bytes")]
    ConflictingObservation(ObservationId),
    #[error("observation {0:?} is not present in the archive")]
    MissingObservation(ObservationId),
    #[error("archive placeholder does not match observation {0:?}")]
    InvalidPlaceholder(ObservationId),
    #[error("different payloads have the same archive digest")]
    DigestCollision,
    #[error("STALE observation {0:?} is duplicated or outside the last three steps")]
    InvalidStale(ObservationId),
    #[error("archived observation token cost is unknown or exceeds the restore budget")]
    RestoreBudget,
    #[error(transparent)]
    Archive(#[from] ObservationError),
}

/// 同一 Work 内按观测 ID 保留别名，字节相同的载荷共享一个归档地址。
#[derive(Debug)]
pub struct StrategyArchive {
    work: WorkUid,
    archive: ContentAddressedArchive,
    observations: BTreeMap<ObservationId, Digest>,
    payloads: BTreeMap<Digest, (ArchiveId, EvidenceRef)>,
}

impl StrategyArchive {
    pub fn new(work: WorkUid) -> Self {
        Self {
            work,
            archive: ContentAddressedArchive::default(),
            observations: BTreeMap::new(),
            payloads: BTreeMap::new(),
        }
    }

    fn store(
        &mut self,
        observation_id: &ObservationId,
        bytes: &[u8],
    ) -> Result<(), ArchiveStrategyError> {
        let digest = Digest::from_bytes(bytes);
        if let Some(known) = self.observations.get(observation_id)
            && known != &digest
        {
            return Err(ArchiveStrategyError::ConflictingObservation(
                observation_id.clone(),
            ));
        }
        if let Some((archive_id, raw)) = self.payloads.get(&digest) {
            if self.archive.load_verified(&self.work, archive_id, raw)? != bytes {
                return Err(ArchiveStrategyError::DigestCollision);
            }
        } else {
            let address = self
                .archive
                .store(&self.work, observation_id.as_str(), bytes)?;
            self.payloads.insert(digest.clone(), address);
        }
        self.observations.insert(observation_id.clone(), digest);
        Ok(())
    }

    fn address(
        &self,
        id: &ObservationId,
    ) -> Result<(&ArchiveId, &EvidenceRef), ArchiveStrategyError> {
        self.observations
            .get(id)
            .and_then(|digest| self.payloads.get(digest))
            .map(|(archive_id, raw)| (archive_id, raw))
            .ok_or_else(|| ArchiveStrategyError::MissingObservation(id.clone()))
    }
}

/// 使用宿主提供的计量结果校验恢复预算。无法计量时拒绝恢复。
pub fn restore_archived_observation(
    archive: &StrategyArchive,
    work: &WorkUid,
    observation_id: &ObservationId,
    token_budget: u64,
    count_tokens: impl FnOnce(&[u8]) -> Option<u64>,
) -> Result<RestoredObservation, ArchiveStrategyError> {
    if work != &archive.work {
        return Err(ArchiveStrategyError::CrossWork);
    }
    let (archive_id, raw) = archive.address(observation_id)?;
    let bytes = archive.archive.load_verified(work, archive_id, raw)?;
    let tokens = count_tokens(&bytes)
        .filter(|tokens| *tokens <= token_budget)
        .ok_or(ArchiveStrategyError::RestoreBudget)?;
    Ok(RestoredObservation {
        work: work.clone(),
        observation_id: observation_id.clone(),
        archive_id: archive_id.clone(),
        bytes,
        tokens,
        is_historical: true,
    })
}

fn validate_exchanges(
    archive: &StrategyArchive,
    exchanges: &[ToolExchange],
) -> Result<(), ArchiveStrategyError> {
    let mut observation_ids = BTreeSet::new();
    for exchange in exchanges {
        if exchange.work != archive.work {
            return Err(ArchiveStrategyError::CrossWork);
        }
        if exchange.call.id.trim().is_empty()
            || exchange.call.id != exchange.tool_call_id
            || exchange.observation_id.as_str().trim().is_empty()
            || !observation_ids.insert(&exchange.observation_id)
        {
            return Err(ArchiveStrategyError::InvalidPair);
        }
        match &exchange.result {
            ToolResultPayload::Original(bytes) => {
                if let Some(digest) = archive.observations.get(&exchange.observation_id)
                    && digest != &Digest::from_bytes(bytes)
                {
                    return Err(ArchiveStrategyError::ConflictingObservation(
                        exchange.observation_id.clone(),
                    ));
                }
            }
            ToolResultPayload::Archived(placeholder) => {
                let (archive_id, raw) = archive.address(&exchange.observation_id)?;
                if placeholder.observation_id != exchange.observation_id
                    || &placeholder.archive_id != archive_id
                    || placeholder.digest != raw.sha256
                {
                    return Err(ArchiveStrategyError::InvalidPlaceholder(
                        exchange.observation_id.clone(),
                    ));
                }
            }
        }
    }
    Ok(())
}

fn mask_prefix(
    archive: &mut StrategyArchive,
    exchanges: &[ToolExchange],
    boundary: usize,
    summary_kind: SummaryKind,
) -> Result<Vec<ToolExchange>, ArchiveStrategyError> {
    let mut projected = Vec::with_capacity(exchanges.len());
    for (index, exchange) in exchanges.iter().enumerate() {
        let result = if index < boundary {
            if let ToolResultPayload::Original(bytes) = &exchange.result {
                archive.store(&exchange.observation_id, bytes)?;
            }
            let (archive_id, raw) = archive.address(&exchange.observation_id)?;
            ToolResultPayload::Archived(ArchivePlaceholder {
                observation_id: exchange.observation_id.clone(),
                archive_id: archive_id.clone(),
                digest: raw.sha256.clone(),
                summary_kind,
            })
        } else {
            exchange.result.clone()
        };
        projected.push(ToolExchange {
            work: exchange.work.clone(),
            call: exchange.call.clone(),
            tool_call_id: exchange.tool_call_id.clone(),
            observation_id: exchange.observation_id.clone(),
            result,
        });
    }
    Ok(projected)
}

pub fn apply_c1_masking(
    archive: &mut StrategyArchive,
    exchanges: &[ToolExchange],
    keep_recent: usize,
) -> Result<Vec<ToolExchange>, ArchiveStrategyError> {
    validate_exchanges(archive, exchanges)?;
    mask_prefix(
        archive,
        exchanges,
        exchanges.len().saturating_sub(keep_recent),
        SummaryKind::MaskedToolResult,
    )
}

pub const fn refold_boundary(t: u64) -> u64 {
    3 * (t.saturating_sub(3) / 3)
}

#[derive(Debug, Clone, PartialEq)]
pub struct RefoldedContext {
    pub boundary: u64,
    pub exchanges: Vec<ToolExchange>,
    pub stale: BTreeSet<ObservationId>,
}

/// 仅替换边界之前的完整三步组；STALE 标记保留在投影中。
pub fn apply_c2_refold(
    archive: &mut StrategyArchive,
    exchanges: &[ToolExchange],
    stale: &[ObservationId],
) -> Result<RefoldedContext, ArchiveStrategyError> {
    validate_exchanges(archive, exchanges)?;
    let recent = &exchanges[exchanges.len().saturating_sub(3)..];
    let mut stale_ids = BTreeSet::new();
    for id in stale {
        if !recent.iter().any(|exchange| &exchange.observation_id == id)
            || !stale_ids.insert(id.clone())
        {
            return Err(ArchiveStrategyError::InvalidStale(id.clone()));
        }
    }
    let boundary = refold_boundary(exchanges.len() as u64);
    Ok(RefoldedContext {
        boundary,
        exchanges: mask_prefix(
            archive,
            exchanges,
            boundary as usize,
            SummaryKind::RefoldedObservation,
        )?,
        stale: stale_ids,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SchStamp {
    pub work: WorkUid,
    pub intent_revision: IntentRevision,
    pub evidence_revision: EvidenceRevision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "observationId",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum SchVisibilityChange {
    Ack(ObservationId),
    Reveal(ObservationId),
}

impl SchVisibilityChange {
    fn observation_id(&self) -> &ObservationId {
        match self {
            Self::Ack(id) | Self::Reveal(id) => id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SchDelta {
    pub stamp: SchStamp,
    pub visibility: Vec<SchVisibilityChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SchAction {
    pub stamp: SchStamp,
    pub step: StepId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchReplayItem {
    pub observation_id: ObservationId,
    pub pending: bool,
    pub safety_critical: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SchError {
    #[error("SCH is disabled after degradation to C1 masking")]
    Degraded,
    #[error("SCH input belongs to a different Work")]
    CrossWork,
    #[error("SCH input revision does not match the session")]
    RevisionMismatch,
    #[error("SCH input is malformed")]
    Malformed,
    #[error("SCH observation {0:?} is outside the session")]
    UnknownObservation(ObservationId),
}

#[derive(Debug)]
pub struct SchSession {
    stamp: SchStamp,
    strategy: ContextStrategy,
    evidence: BTreeMap<ObservationId, SchReplayItem>,
    replay_order: Vec<ObservationId>,
    acknowledged: BTreeSet<ObservationId>,
    replay_limit: usize,
    max_violations: u32,
    violations: u32,
}

impl SchSession {
    pub fn new(
        stamp: SchStamp,
        items: impl IntoIterator<Item = SchReplayItem>,
        replay_limit: usize,
        max_violations: u32,
    ) -> Result<Self, SchError> {
        if stamp.work.as_str().trim().is_empty() || max_violations == 0 {
            return Err(SchError::Malformed);
        }
        let mut evidence = BTreeMap::new();
        for item in items {
            if item.observation_id.as_str().trim().is_empty()
                || evidence.insert(item.observation_id.clone(), item).is_some()
            {
                return Err(SchError::Malformed);
            }
        }
        let mut ordered: Vec<_> = evidence.values().collect();
        ordered.sort_by_key(|item| (!item.pending, !item.safety_critical, &item.observation_id));
        let replay_order = ordered
            .into_iter()
            .map(|item| item.observation_id.clone())
            .collect();
        Ok(Self {
            stamp,
            strategy: ContextStrategy::C3Sch,
            evidence,
            replay_order,
            acknowledged: BTreeSet::new(),
            replay_limit,
            max_violations,
            violations: 0,
        })
    }

    pub fn strategy(&self) -> ContextStrategy {
        self.strategy
    }

    pub fn violations(&self) -> u32 {
        self.violations
    }

    pub fn is_visible(&self, id: &ObservationId) -> bool {
        self.evidence.contains_key(id) && !self.acknowledged.contains(id)
    }

    pub fn pending(&self) -> impl Iterator<Item = &SchReplayItem> {
        self.evidence.values().filter(|item| item.pending)
    }

    /// 宿主切换到已提交的修订，把有界回放项恢复为可见。
    pub fn advance_revision(&mut self, next: SchStamp) -> Result<Vec<SchReplayItem>, SchError> {
        if next.work != self.stamp.work {
            return Err(SchError::CrossWork);
        }
        if next.intent_revision < self.stamp.intent_revision
            || next.evidence_revision < self.stamp.evidence_revision
            || next == self.stamp
        {
            return Err(SchError::RevisionMismatch);
        }
        self.stamp = next;
        let replay = replay_bounded(self);
        for item in &replay {
            self.acknowledged.remove(&item.observation_id);
        }
        Ok(replay)
    }

    fn validate_stamp(&self, stamp: &SchStamp) -> Result<(), SchError> {
        if stamp.work != self.stamp.work {
            return Err(SchError::CrossWork);
        }
        if stamp != &self.stamp {
            return Err(SchError::RevisionMismatch);
        }
        Ok(())
    }

    fn validate(&self, delta: &SchDelta, actions: &[SchAction]) -> Result<(), SchError> {
        self.validate_stamp(&delta.stamp)?;
        let mut affected = BTreeSet::new();
        for change in &delta.visibility {
            let id = change.observation_id();
            if id.as_str().trim().is_empty() || !affected.insert(id) {
                return Err(SchError::Malformed);
            }
            if !self.evidence.contains_key(id) {
                return Err(SchError::UnknownObservation(id.clone()));
            }
        }
        let mut steps = BTreeSet::new();
        for action in actions {
            self.validate_stamp(&action.stamp)?;
            if action.step.0.trim().is_empty() || !steps.insert(&action.step) {
                return Err(SchError::Malformed);
            }
        }
        Ok(())
    }

    fn reject(&mut self) {
        self.violations = self.violations.saturating_add(1);
        if self.violations >= self.max_violations {
            self.strategy = ContextStrategy::C1Masking;
            self.acknowledged.clear();
        }
    }
}

/// 整批校验通过后才更新可见性，并将动作交还宿主做派工门禁检查。
pub fn apply_c3_delta(
    session: &mut SchSession,
    delta: &SchDelta,
    actions: Vec<SchAction>,
) -> Result<Vec<SchAction>, SchError> {
    if session.strategy != ContextStrategy::C3Sch {
        return Err(SchError::Degraded);
    }
    if let Err(error) = session.validate(delta, &actions) {
        session.reject();
        return Err(error);
    }
    for change in &delta.visibility {
        match change {
            SchVisibilityChange::Ack(id) => {
                session.acknowledged.insert(id.clone());
            }
            SchVisibilityChange::Reveal(id) => {
                session.acknowledged.remove(id);
            }
        }
    }
    Ok(actions)
}

/// 解码失败时也计入同一违规阈值。
pub fn apply_c3_delta_json(
    session: &mut SchSession,
    delta_json: &str,
    actions: Vec<SchAction>,
) -> Result<Vec<SchAction>, SchError> {
    if session.strategy != ContextStrategy::C3Sch {
        return Err(SchError::Degraded);
    }
    let Ok(delta) = serde_json::from_str(delta_json) else {
        session.reject();
        return Err(SchError::Malformed);
    };
    apply_c3_delta(session, &delta, actions)
}

/// 优先回放待处理项目，再回放安全关键项目，同优先级内按观测 ID 排序。
pub fn replay_bounded(session: &SchSession) -> Vec<SchReplayItem> {
    session
        .replay_order
        .iter()
        .take(session.replay_limit)
        .map(|id| session.evidence[id].clone())
        .collect()
}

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
