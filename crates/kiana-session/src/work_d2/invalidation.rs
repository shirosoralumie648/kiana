//! 意图依赖失效、派工门禁与历史观测边界。

use std::collections::{BTreeMap, BTreeSet};

use crate::work_d0::extensions::StepId;
use crate::work_d0::intent::{GoalContract, IntentChange, IntentEdit, VersionedClause};
use crate::work_d0::observation::Observation;
use crate::work_d0::{ArchiveId, ClauseId, Digest, IntentRevision, ObservationId, WorkUid};
use crate::work_d1_shared::PathScope;

use super::types::{ContextEpoch, DependencyChange, InvalidReason};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PlanInputId(pub StepId);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CompiledViewId(pub Digest);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum IntentDependent {
    Observation(ObservationId),
    PlanInput(PlanInputId),
    CompiledView(CompiledViewId),
}

/// 宿主在意图合约提交成功后，用该次编辑和收据修订号构造。
#[derive(Debug, Clone)]
pub struct CommittedEdit {
    pub work: WorkUid,
    pub change: IntentChange,
    pub revision: IntentRevision,
}

impl CommittedEdit {
    fn retired_clause(&self) -> Option<(&ClauseId, InvalidReason)> {
        match &self.change.edit {
            IntentEdit::Delete { target } => Some((target, InvalidReason::IntentClauseDeleted)),
            IntentEdit::Replace { target, .. } => {
                Some((target, InvalidReason::IntentClauseReplaced))
            }
            IntentEdit::Add { .. } => None,
        }
    }

    fn needs_scope_recheck(&self) -> bool {
        matches!(
            self.change.edit,
            IntentEdit::Add { .. }
                | IntentEdit::Replace {
                    next: VersionedClause::MustNot { .. },
                    ..
                }
        )
    }

    fn introduced_clause(&self) -> Option<&ClauseId> {
        match &self.change.edit {
            IntentEdit::Add { clause } | IntentEdit::Replace { next: clause, .. } => match clause {
                VersionedClause::Clause { id, .. } | VersionedClause::MustNot { id, .. } => {
                    Some(id)
                }
            },
            IntentEdit::Delete { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidationError {
    #[error("intent dependency belongs to a different Work")]
    CrossWork,
    #[error("committed intent edit does not follow the current revision")]
    RevisionMismatch,
    #[error("committed intent edit conflicts with the active or retired clauses")]
    InvalidEdit,
    #[error("intent epoch overflow")]
    EpochOverflow,
    #[error("cannot index a retired intent clause")]
    RetiredClause,
    #[error("cannot index an unknown intent clause")]
    UnknownClause,
    #[error("cannot reuse an evicted observation ID")]
    EvictedObservation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntentEpochChange {
    pub epoch: ContextEpoch,
    pub reason: InvalidReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntentInvalidation {
    pub observations: Vec<DependencyChange>,
    pub invalidated_plan_inputs: BTreeMap<PlanInputId, InvalidReason>,
    pub invalidated_views: BTreeMap<CompiledViewId, InvalidReason>,
    /// 条款原文没有机器可验证的作用域。有纪元变化时，派工必须重新证明作用域。
    pub recheck_dispatch: Option<IntentEpochChange>,
}

/// 每个实例只索引一个 Work。同一依赖项可以关联多条有效条款。
#[derive(Debug)]
pub struct ReverseDeps {
    work: WorkUid,
    revision: IntentRevision,
    intent_epoch: ContextEpoch,
    by_clause: BTreeMap<ClauseId, BTreeSet<IntentDependent>>,
    by_dependent: BTreeMap<IntentDependent, BTreeSet<ClauseId>>,
    active: BTreeSet<ClauseId>,
    retired: BTreeSet<ClauseId>,
    evicted: BTreeSet<ObservationId>,
}

impl ReverseDeps {
    pub fn new(work: WorkUid, contract: &GoalContract, intent_epoch: ContextEpoch) -> Self {
        Self {
            work,
            revision: contract.revision(),
            intent_epoch,
            by_clause: BTreeMap::new(),
            by_dependent: BTreeMap::new(),
            active: contract
                .clauses()
                .keys()
                .chain(contract.must_not().keys())
                .cloned()
                .collect(),
            retired: contract.retired_ids().clone(),
            evicted: BTreeSet::new(),
        }
    }

    pub fn revision(&self) -> IntentRevision {
        self.revision
    }

    pub fn intent_epoch(&self) -> ContextEpoch {
        self.intent_epoch
    }

    pub fn dependents(&self, clause: &ClauseId) -> Option<&BTreeSet<IntentDependent>> {
        self.by_clause.get(clause)
    }

    pub fn clauses(&self, dependent: &IntentDependent) -> Option<&BTreeSet<ClauseId>> {
        self.by_dependent.get(dependent)
    }

    pub fn link(
        &mut self,
        work: &WorkUid,
        clause: ClauseId,
        dependent: IntentDependent,
    ) -> Result<(), InvalidationError> {
        if work != &self.work {
            return Err(InvalidationError::CrossWork);
        }
        if self.retired.contains(&clause) {
            return Err(InvalidationError::RetiredClause);
        }
        if !self.active.contains(&clause) {
            return Err(InvalidationError::UnknownClause);
        }
        if let IntentDependent::Observation(id) = &dependent
            && self.evicted.contains(id)
        {
            return Err(InvalidationError::EvictedObservation);
        }
        self.by_clause
            .entry(clause.clone())
            .or_default()
            .insert(dependent.clone());
        self.by_dependent
            .entry(dependent)
            .or_default()
            .insert(clause);
        Ok(())
    }

    fn validate_edit(&self, edit: &CommittedEdit) -> Result<(), InvalidationError> {
        if edit.work != self.work {
            return Err(InvalidationError::CrossWork);
        }
        if edit.change.expected != self.revision || self.revision.next() != Some(edit.revision) {
            return Err(InvalidationError::RevisionMismatch);
        }
        if edit
            .retired_clause()
            .is_some_and(|(clause, _)| !self.active.contains(clause))
            || edit
                .introduced_clause()
                .is_some_and(|clause| self.active.contains(clause) || self.retired.contains(clause))
        {
            return Err(InvalidationError::InvalidEdit);
        }
        Ok(())
    }

    /// 原子更新修订和双向索引。失效对象在其他条款下的引用也一并移除。
    pub fn apply(&mut self, edit: &CommittedEdit) -> Result<IntentInvalidation, InvalidationError> {
        self.validate_edit(edit)?;
        let recheck_dispatch = if edit.needs_scope_recheck() {
            Some(IntentEpochChange {
                epoch: self
                    .intent_epoch
                    .next()
                    .ok_or(InvalidationError::EpochOverflow)?,
                reason: InvalidReason::IntentEpochChanged,
            })
        } else {
            None
        };
        let mut changes = IntentInvalidation {
            observations: invalidation_delta(self, edit),
            invalidated_plan_inputs: BTreeMap::new(),
            invalidated_views: BTreeMap::new(),
            recheck_dispatch,
        };
        if let Some((clause, reason)) = edit.retired_clause() {
            self.active.remove(clause);
            self.retired.insert(clause.clone());
            for dependent in self.by_clause.remove(clause).unwrap_or_default() {
                self.remove_dependent(&dependent);
                match dependent {
                    IntentDependent::Observation(id) => {
                        self.evicted.insert(id);
                    }
                    IntentDependent::PlanInput(id) => {
                        changes.invalidated_plan_inputs.insert(id, reason);
                    }
                    IntentDependent::CompiledView(id) => {
                        changes.invalidated_views.insert(id, reason);
                    }
                }
            }
        }
        if let Some(clause) = edit.introduced_clause() {
            self.active.insert(clause.clone());
        }
        if let Some(change) = &changes.recheck_dispatch {
            self.intent_epoch = change.epoch;
        }
        self.revision = edit.revision;
        Ok(changes)
    }

    fn remove_dependent(&mut self, dependent: &IntentDependent) {
        for clause in self.by_dependent.remove(dependent).unwrap_or_default() {
            if let Some(dependents) = self.by_clause.get_mut(&clause) {
                dependents.remove(dependent);
                if dependents.is_empty() {
                    self.by_clause.remove(&clause);
                }
            }
        }
    }

    /// 复核拟派工动作的宿主确认修订与其已证明的作用域。
    pub fn check_dispatch_preconditions(
        &self,
        work: &WorkUid,
        checked_revision: IntentRevision,
        scope: &PathScope,
    ) -> Result<(), DispatchEvidenceError> {
        if work != &self.work
            || checked_revision != self.revision
            || scope.is_unknown()
            || scope.validate().is_err()
        {
            return Err(DispatchEvidenceError::UnprovenPreconditions);
        }
        Ok(())
    }
}

/// 预览现行观测淘汰。计划、缓存与纪元的完整影响由应用编辑的回执返回。
pub fn invalidation_delta(index: &ReverseDeps, edit: &CommittedEdit) -> Vec<DependencyChange> {
    if index.validate_edit(edit).is_err() {
        return Vec::new();
    }
    let Some((clause, reason)) = edit.retired_clause() else {
        return Vec::new();
    };
    index
        .dependents(clause)
        .into_iter()
        .flatten()
        .filter_map(|dependent| match dependent {
            IntentDependent::Observation(observation) => Some(DependencyChange::Evict {
                observation: observation.clone(),
                reason,
            }),
            _ => None,
        })
        .collect()
}

/// 经校验的历史原件。构造权保留在归档恢复路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredObservation {
    pub(super) work: WorkUid,
    pub(super) observation_id: ObservationId,
    pub(super) archive_id: ArchiveId,
    pub(super) bytes: Vec<u8>,
    pub(super) tokens: u64,
    pub(super) is_historical: bool,
}

impl RestoredObservation {
    pub fn work(&self) -> &WorkUid {
        &self.work
    }

    pub fn observation_id(&self) -> &ObservationId {
        &self.observation_id
    }

    pub fn archive_id(&self) -> &ArchiveId {
        &self.archive_id
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn tokens(&self) -> u64 {
        self.tokens
    }

    pub const fn is_historical(&self) -> bool {
        self.is_historical
    }
}

/// 派工使用宿主完成对账和权限复核后的观测状态。
#[derive(Debug, Clone, Copy)]
pub enum DispatchEvidence<'a> {
    Current(&'a Observation),
    Historical(&'a RestoredObservation),
    Evicted,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DispatchEvidenceError {
    #[error("required observation {observation:?} is stale or missing for Work {work}")]
    StaleOrMissing {
        work: WorkUid,
        observation: ObservationId,
    },
    #[error("dispatch preconditions have not been proven for the current intent")]
    UnprovenPreconditions,
}

/// 逐项检查必要证据。被淘汰的身份必须由新的授权读取产生的新身份替代。
pub fn check_dispatch_evidence(
    index: &ReverseDeps,
    required: &[ObservationId],
    evidence: &BTreeMap<ObservationId, DispatchEvidence<'_>>,
) -> Result<(), DispatchEvidenceError> {
    for id in required {
        let current = matches!(
            evidence.get(id),
            Some(DispatchEvidence::Current(obs))
                if obs.id == *id && obs.work == index.work
                    && !obs.historical && obs.validate().is_ok()
        );
        if !current || index.evicted.contains(id) {
            return Err(DispatchEvidenceError::StaleOrMissing {
                work: index.work.clone(),
                observation: id.clone(),
            });
        }
    }
    Ok(())
}
