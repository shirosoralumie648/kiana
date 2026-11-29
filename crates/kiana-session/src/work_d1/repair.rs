//! WP-D1 的 ALAS 局部修复、暂存校验和回执对账。

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::Serialize;

use crate::work_d0::ledger::{LedgerChange, LedgerRequest, WorkWriter};
use crate::work_d0::{
    CommitError, CommitReceipt, Digest, IntentRevision, WorkRevision, WorkUid,
    canonical_json_digest, canonical_json_string,
};

use super::types::{
    ArtifactId, AttemptKey, Generation, PathScope, PlanRevision, ReservationId, StepId,
    WorkspaceDigest,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptedArtifact {
    pub path: String,
    pub digest: Digest,
}

/// 宿主从权威计划图提供的步骤记录，仅列出必须重新计算的依赖。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairStep {
    pub required_dependencies: BTreeSet<StepId>,
    pub writes: PathScope,
    pub accepted_artifacts: BTreeMap<ArtifactId, AcceptedArtifact>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairClosure {
    pub affected: BTreeSet<StepId>,
    pub protected: BTreeMap<ArtifactId, Digest>,
}

/// 沿下游必需依赖与写写冲突求不动点。只有闭包外的验收工件进入保护集合。
pub fn compute_repair_closure(
    steps: &BTreeMap<StepId, RepairStep>,
    seeds: &BTreeSet<StepId>,
) -> Result<RepairClosure, RepairError> {
    let mut affected = seeds.clone();
    let mut pending: VecDeque<_> = seeds.iter().cloned().collect();

    while let Some(id) = pending.pop_front() {
        let step = steps
            .get(&id)
            .ok_or_else(|| RepairError::UnknownStep(id.clone()))?;
        for (candidate, record) in steps {
            if affected.contains(candidate) {
                continue;
            }
            if record.required_dependencies.contains(&id)
                || (!record.writes.is_empty()
                    && !step.writes.is_empty()
                    && record.writes.overlaps(&step.writes))
            {
                affected.insert(candidate.clone());
                pending.push_back(candidate.clone());
            }
        }
    }

    let mut protected = BTreeMap::new();
    for (id, step) in steps {
        if !affected.contains(id) {
            for (artifact, accepted) in &step.accepted_artifacts {
                if protected
                    .insert(artifact.clone(), accepted.digest.clone())
                    .is_some()
                {
                    return Err(RepairError::DuplicateArtifact(artifact.clone()));
                }
            }
        }
    }
    Ok(RepairClosure {
        affected,
        protected,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairFence {
    pub plan: PlanRevision,
    pub intent: IntentRevision,
    pub workspace: WorkspaceDigest,
    pub generation: Generation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairDraft {
    pub expected: RepairFence,
    pub affected: BTreeSet<StepId>,
    pub protected: BTreeMap<ArtifactId, Digest>,
    pub write_scope: PathScope,
    pub reservation: ReservationId,
    pub repair_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedWrite {
    pub step: StepId,
    /// 由宿主对暂存字节计算摘要。空值表示删除该文件。
    pub digest: Option<Digest>,
}

/// 独立暂存区产生的变更集，路径键使用规范化的工作区相对文件路径。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedRepair {
    pub step_updates: BTreeMap<StepId, RepairStep>,
    pub writes: BTreeMap<String, StagedWrite>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedRepair {
    work: WorkUid,
    draft: RepairDraft,
    staged: StagedRepair,
    next: RepairFence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairCommitOutcome {
    pub receipt: CommitReceipt,
    pub already_committed: bool,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum RepairError {
    #[error("unknown repair step {0:?}")]
    UnknownStep(StepId),
    #[error("multiple producers for artifact {0}")]
    DuplicateArtifact(ArtifactId),
    #[error("invalid repair draft: {0}")]
    InvalidDraft(&'static str),
    #[error("repair step {step:?} exceeded its write scope at {path:?}")]
    WriteScopeViolation { step: StepId, path: Option<String> },
    #[error("protected artifact {artifact} was modified or lost")]
    ProtectedArtifactModified { artifact: ArtifactId },
    #[error("repair budget reservation {reservation:?} is unavailable")]
    BudgetExhausted { reservation: ReservationId },
    #[error("repair fence drift: expected {expected:?}, actual {actual:?}")]
    FenceDrift {
        expected: Box<RepairFence>,
        actual: Box<RepairFence>,
    },
    #[error("repair ID {0:?} already belongs to a different commit")]
    RepairIdConflict(String),
    #[error(transparent)]
    Writer(#[from] CommitError),
}

/// 每个 Work 的宿主独占此投影，提交期间持有同一个可变借用。
pub struct RepairState {
    request: LedgerRequest,
    fence: RepairFence,
    steps: BTreeMap<StepId, RepairStep>,
    workspace: BTreeMap<String, Digest>,
    reservations: BTreeSet<ReservationId>,
    commits: BTreeMap<String, (VerifiedRepair, CommitReceipt)>,
    receipts: ReceiptLedger,
}

impl RepairState {
    pub fn new(
        request: LedgerRequest,
        fence: RepairFence,
        steps: BTreeMap<StepId, RepairStep>,
        workspace: BTreeMap<String, Digest>,
        reservations: BTreeSet<ReservationId>,
    ) -> Self {
        Self {
            request,
            fence,
            steps,
            workspace,
            reservations,
            commits: BTreeMap::new(),
            receipts: ReceiptLedger::default(),
        }
    }

    pub fn fence(&self) -> &RepairFence {
        &self.fence
    }

    pub fn steps(&self) -> &BTreeMap<StepId, RepairStep> {
        &self.steps
    }

    pub fn workspace(&self) -> &BTreeMap<String, Digest> {
        &self.workspace
    }

    /// 从宿主刷新当前权威快照。同一修订或摘要只能标识同一份内容。
    pub fn refresh(
        &mut self,
        revision: WorkRevision,
        fence: RepairFence,
        steps: BTreeMap<StepId, RepairStep>,
        workspace: BTreeMap<String, Digest>,
    ) {
        self.request.expected = revision;
        self.fence = fence;
        self.steps = steps;
        self.workspace = workspace;
    }

    pub fn revoke_reservation(&mut self, reservation: &ReservationId) {
        self.reservations.remove(reservation);
    }

    pub fn receipts(&mut self) -> &mut ReceiptLedger {
        &mut self.receipts
    }

    fn check_fence(&self, expected: &RepairFence) -> Result<(), RepairError> {
        if self.fence != *expected {
            return Err(RepairError::FenceDrift {
                expected: Box::new(expected.clone()),
                actual: Box::new(self.fence.clone()),
            });
        }
        Ok(())
    }

    fn check_reservation(&self, reservation: &ReservationId) -> Result<(), RepairError> {
        if !self.reservations.contains(reservation) {
            return Err(RepairError::BudgetExhausted {
                reservation: reservation.clone(),
            });
        }
        Ok(())
    }
}

/// 校验隔离暂存区的变更。旧尝试键和在线状态均不会交给暂存区。
pub fn verify_repair_draft(
    state: &RepairState,
    seeds: &BTreeSet<StepId>,
    draft: RepairDraft,
    staged: StagedRepair,
) -> Result<VerifiedRepair, RepairError> {
    state.check_fence(&draft.expected)?;
    if draft.repair_id.trim().is_empty() || seeds.is_empty() {
        return Err(RepairError::InvalidDraft("missing repair ID or seeds"));
    }
    let closure = compute_repair_closure(&state.steps, seeds)?;
    if draft.affected != closure.affected {
        return Err(RepairError::InvalidDraft(
            "affected steps differ from the minimal closure",
        ));
    }
    for artifact in closure.protected.keys().chain(draft.protected.keys()) {
        if draft.protected.get(artifact) != closure.protected.get(artifact) {
            return Err(RepairError::ProtectedArtifactModified {
                artifact: artifact.clone(),
            });
        }
    }

    for (id, update) in &staged.step_updates {
        if !draft.affected.contains(id) || !scope_within(&update.writes, &state.steps[id].writes) {
            return Err(RepairError::WriteScopeViolation {
                step: id.clone(),
                path: None,
            });
        }
        for artifact in update.accepted_artifacts.keys() {
            if draft.protected.contains_key(artifact) {
                return Err(RepairError::ProtectedArtifactModified {
                    artifact: artifact.clone(),
                });
            }
        }
    }

    let mut workspace = state.workspace.clone();
    for (path, write) in &staged.writes {
        if !draft.affected.contains(&write.step)
            || !draft.write_scope.contains_path(path)
            || !state.steps[&write.step].writes.contains_path(path)
            || !is_canonical_path(path)
        {
            return Err(RepairError::WriteScopeViolation {
                step: write.step.clone(),
                path: Some(path.clone()),
            });
        }
        apply_workspace_write(&mut workspace, path, write);
    }

    let mut steps = BTreeMap::new();
    for (id, record) in &state.steps {
        if !draft.affected.contains(id) {
            for (artifact, accepted) in &record.accepted_artifacts {
                if workspace.get(&accepted.path) != Some(&accepted.digest)
                    || staged.writes.keys().any(|path| {
                        is_descendant(path, &accepted.path) || is_descendant(&accepted.path, path)
                    })
                {
                    return Err(RepairError::ProtectedArtifactModified {
                        artifact: artifact.clone(),
                    });
                }
            }
        }
        steps.insert(id, staged.step_updates.get(id).unwrap_or(record));
    }
    validate_graph(&steps)?;
    state.check_reservation(&draft.reservation)?;

    let mut next = draft.expected.clone();
    next.plan = next
        .plan
        .next()
        .ok_or(RepairError::InvalidDraft("plan revision exhausted"))?;
    next.generation = next
        .generation
        .next()
        .ok_or(RepairError::InvalidDraft("generation exhausted"))?;
    if workspace != state.workspace {
        next.workspace = WorkspaceDigest(canonical_json_digest(&encode_value(&workspace)?));
    }

    // 持久化的修订和代次必须能通过 JSON 数字无损往返。
    const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
    if [next.plan.0, next.intent.0, next.generation.0]
        .into_iter()
        .any(|value| value > MAX_SAFE_INTEGER)
    {
        return Err(RepairError::InvalidDraft(
            "repair fence exceeds the JSON safe integer range",
        ));
    }
    Ok(VerifiedRepair {
        work: state.request.work_uid.clone(),
        draft,
        staged,
        next,
    })
}

fn is_canonical_path(path: &str) -> bool {
    matches!(
        PathScope::from_paths([path]),
        Ok(PathScope::Paths { entries }) if entries.contains(path)
    )
}

fn is_descendant(path: &str, parent: &str) -> bool {
    path.strip_prefix(parent)
        .is_some_and(|suffix| suffix.starts_with('/'))
}

fn scope_within(candidate: &PathScope, authorized: &PathScope) -> bool {
    candidate == authorized
        || match candidate {
            PathScope::Empty => true,
            PathScope::Paths { entries } => entries
                .iter()
                .all(|path| is_canonical_path(path) && authorized.contains_path(path)),
            PathScope::Unknown => false,
        }
}

fn validate_graph(steps: &BTreeMap<&StepId, &RepairStep>) -> Result<(), RepairError> {
    let mut artifacts = BTreeSet::new();
    let mut downstream = BTreeMap::<&StepId, Vec<&StepId>>::new();
    let mut waiting = BTreeMap::<&StepId, usize>::new();
    let mut ready = VecDeque::new();
    for (&id, step) in steps {
        for artifact in step.accepted_artifacts.keys() {
            if !artifacts.insert(artifact) {
                return Err(RepairError::DuplicateArtifact(artifact.clone()));
            }
        }
        for dependency in &step.required_dependencies {
            if !steps.contains_key(dependency) {
                return Err(RepairError::UnknownStep(dependency.clone()));
            }
            downstream.entry(dependency).or_default().push(id);
        }
        if step.required_dependencies.is_empty() {
            ready.push_back(id);
        } else {
            waiting.insert(id, step.required_dependencies.len());
        }
    }
    while let Some(id) = ready.pop_front() {
        for &dependent in downstream.remove(id).as_deref().unwrap_or_default() {
            let remaining = waiting.get_mut(dependent).expect("dependent is waiting");
            *remaining -= 1;
            if *remaining == 0 {
                waiting.remove(dependent);
                ready.push_back(dependent);
            }
        }
    }
    if !waiting.is_empty() {
        return Err(RepairError::InvalidDraft(
            "repaired graph contains a dependency cycle",
        ));
    }
    Ok(())
}

fn apply_workspace_write(
    workspace: &mut BTreeMap<String, Digest>,
    path: &str,
    write: &StagedWrite,
) {
    match &write.digest {
        Some(digest) => {
            workspace.insert(path.to_owned(), digest.clone());
        }
        None => {
            workspace.remove(path);
        }
    }
}

fn encode_value(value: &impl Serialize) -> Result<serde_json::Value, RepairError> {
    serde_json::to_value(value)
        .map_err(|error| CommitError::InvalidChange(error.to_string()).into())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RepairEvent<'a> {
    kind: &'static str,
    draft: &'a RepairDraft,
    staged: &'a StagedRepair,
    next: &'a RepairFence,
}

/// 持有宿主状态的独占借用，同时校验四道 fence，并经 D0 写入口一次提交。
/// 账本拒绝时暂存变更、预算预留和旧尝试均不会被此操作修改。
pub fn commit_repair(
    state: &mut RepairState,
    writer: &mut dyn WorkWriter,
    repair: VerifiedRepair,
) -> Result<RepairCommitOutcome, RepairError> {
    if repair.work != state.request.work_uid {
        return Err(RepairError::InvalidDraft(
            "repair belongs to a different work",
        ));
    }
    if let Some((committed, receipt)) = state.commits.get(&repair.draft.repair_id) {
        if committed != &repair {
            return Err(RepairError::RepairIdConflict(repair.draft.repair_id));
        }
        return Ok(RepairCommitOutcome {
            receipt: receipt.clone(),
            already_committed: true,
        });
    }
    state.check_fence(&repair.draft.expected)?;
    state.check_reservation(&repair.draft.reservation)?;
    let event = canonical_json_string(&encode_value(&RepairEvent {
        kind: "repair_committed",
        draft: &repair.draft,
        staged: &repair.staged,
        next: &repair.next,
    })?);
    let receipt = writer.commit(
        state.request.expected,
        LedgerChange::RecordAuditEvent {
            request: state.request.clone(),
            event,
        },
    )?;

    state.steps.extend(repair.staged.step_updates.clone());
    for (path, write) in &repair.staged.writes {
        apply_workspace_write(&mut state.workspace, path, write);
    }
    for step in &repair.draft.affected {
        state.receipts.retire_step(step);
    }
    state.fence = repair.next.clone();
    state.reservations.remove(&repair.draft.reservation);
    state.request.expected = receipt.revision;
    state
        .commits
        .insert(repair.draft.repair_id.clone(), (repair, receipt.clone()));
    Ok(RepairCommitOutcome {
        receipt,
        already_committed: false,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptReceipt {
    pub attempt_key: AttemptKey,
    pub terminal_seq: u64,
    pub effect_key: String,
    pub outcome: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LateReceiptReason {
    InactiveAttempt,
    NonMonotonicSequence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LateReceiptAudit {
    pub receipt: AttemptReceipt,
    pub reason: LateReceiptReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptDisposition {
    Advanced,
    Audited(LateReceiptReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectStatus {
    Applied,
    NotApplied,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectReconciliation {
    Confirmed { already_applied: bool },
    EscalateUnknown,
}

/// 每个 Work 独立维护当前尝试、终态序号、仅追加审计和已确认的效果键。
#[derive(Debug, Default)]
pub struct ReceiptLedger {
    active: BTreeMap<StepId, AttemptKey>,
    retired: BTreeSet<AttemptKey>,
    latest: BTreeMap<StepId, AttemptReceipt>,
    late_receipts_audit: Vec<LateReceiptAudit>,
    applied_effects: BTreeSet<String>,
}

impl ReceiptLedger {
    /// 宿主登记当前尝试，已经隔离的尝试不能重新激活。
    pub fn activate(&mut self, key: AttemptKey) -> bool {
        if self.retired.contains(&key) {
            return false;
        }
        if self.active.get(&key.step) != Some(&key) {
            self.retire_step(&key.step);
            self.active.insert(key.step.clone(), key);
        }
        true
    }

    /// 宿主可在启动暂存执行前隔离已失败的尝试。
    pub fn isolate_attempt(&mut self, key: &AttemptKey) {
        self.retired.insert(key.clone());
        if self.active.get(&key.step) == Some(key) {
            self.active.remove(&key.step);
        }
    }

    fn retire_step(&mut self, step: &StepId) {
        if let Some(key) = self.active.remove(step) {
            self.retired.insert(key);
        }
    }

    pub fn active_attempt(&self, step: &StepId) -> Option<&AttemptKey> {
        self.active.get(step)
    }

    pub fn latest_receipt(&self, step: &StepId) -> Option<&AttemptReceipt> {
        self.latest.get(step)
    }

    pub fn late_receipts_audit(&self) -> &[LateReceiptAudit] {
        &self.late_receipts_audit
    }

    pub fn record_receipt(&mut self, receipt: AttemptReceipt) -> ReceiptDisposition {
        let key = &receipt.attempt_key;
        let reason = if self.active.get(&key.step) != Some(key) {
            LateReceiptReason::InactiveAttempt
        } else if self.latest.get(&key.step).is_some_and(|previous| {
            previous.attempt_key == *key && previous.terminal_seq >= receipt.terminal_seq
        }) {
            LateReceiptReason::NonMonotonicSequence
        } else {
            self.latest.insert(key.step.clone(), receipt);
            return ReceiptDisposition::Advanced;
        };
        self.late_receipts_audit
            .push(LateReceiptAudit { receipt, reason });
        ReceiptDisposition::Audited(reason)
    }

    /// 只有权威查询明确未应用时才执行。查询不明确或执行失败时由宿主升级对账。
    pub fn reconcile_effect<E>(
        &mut self,
        key: &str,
        observe: impl FnOnce() -> EffectStatus,
        apply: impl FnOnce() -> Result<(), E>,
    ) -> EffectReconciliation {
        use EffectReconciliation::{Confirmed, EscalateUnknown};

        if key.trim().is_empty() {
            return EscalateUnknown;
        }
        if self.applied_effects.contains(key) {
            return Confirmed {
                already_applied: true,
            };
        }
        let already_applied = match observe() {
            EffectStatus::Applied => true,
            EffectStatus::NotApplied if apply().is_ok() => false,
            EffectStatus::NotApplied | EffectStatus::Unknown => return EscalateUnknown,
        };
        self.applied_effects.insert(key.to_owned());
        Confirmed { already_applied }
    }
}
