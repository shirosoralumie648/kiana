//! 单 Work 裁决 CAS、跨波次 Incumbent 指针和快照。

use serde::{Deserialize, Serialize};

use crate::work_d0::types::{
    CandidateRevision, CommitError, IntentRevision, WorkRevision, WorkUid, canonical_json_string,
};
use crate::work_d0::verification::{VerificationGap, VerificationOutcome};

use super::types::{
    AcceptanceProjection, ArtifactManifestDigest, FrozenSpecDigest, Incumbent, ReceiptId,
    ValidatedVerdict, VerificationReceipt, VerificationRequest, VerifierProfileDigest,
    WorkspaceDigest,
};

const SNAPSHOT_VERSION: u32 = 1;
pub(super) const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentAcceptanceContext {
    pub work: WorkUid,
    pub candidate: CandidateRevision,
    pub spec: FrozenSpecDigest,
    pub intent: IntentRevision,
    pub base: WorkspaceDigest,
    pub profile: VerifierProfileDigest,
}

impl From<&VerificationRequest> for CurrentAcceptanceContext {
    fn from(request: &VerificationRequest) -> Self {
        Self {
            work: request.work.clone(),
            candidate: request.candidate.clone(),
            spec: request.spec.clone(),
            intent: request.intent,
            base: request.base.clone(),
            profile: request.profile.clone(),
        }
    }
}

impl Incumbent {
    /// 判断该保留候选的回执是否仍适用。当前活跃候选可以是另一个挑战者。
    pub fn is_eligible_for(&self, current: &CurrentAcceptanceContext) -> bool {
        self.work == current.work
            && self.spec == current.spec
            && self.intent == current.intent
            && self.base == current.base
            && self.profile == current.profile
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetainedIncumbent {
    pub incumbent: Incumbent,
    pub rollout_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JudgeProposal {
    pub suggested_winner: Option<CandidateRevision>,
    pub drop_incumbent_request: bool,
    pub ranking: Vec<CandidateRevision>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerdictCommitReceipt {
    pub work_revision: WorkRevision,
    pub receipt: ReceiptId,
    pub projection: AcceptanceProjection,
}

/// Wave 2 启动时固定的提交令牌及可用于独立验收的预算。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveTwoAttempt {
    context: CurrentAcceptanceContext,
    work_revision: WorkRevision,
    incumbent_revision: u64,
    verification_budget: u64,
}

impl WaveTwoAttempt {
    pub fn verification_budget(&self) -> u64 {
        self.verification_budget
    }

    pub fn expected_incumbent_revision(&self) -> u64 {
        self.incumbent_revision
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "value", rename_all = "snake_case")]
enum WaveTwo {
    Reserved(u64),
    Running(WaveTwoAttempt),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    schema_version: u32,
    context: CurrentAcceptanceContext,
    work_revision: WorkRevision,
    projection: AcceptanceProjection,
    historical_receipts: Vec<ValidatedVerdict>,
    incumbent: Option<RetainedIncumbent>,
    incumbent_history: Vec<RetainedIncumbent>,
    judge_proposals: Vec<JudgeProposal>,
    wave_two: Option<WaveTwo>,
}

/// 宿主在同一写入边界内更新上下文、提交裁决并持久化快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncumbentLedger {
    state: Snapshot,
}

impl IncumbentLedger {
    pub fn new(context: CurrentAcceptanceContext, work_revision: WorkRevision) -> Self {
        Self {
            state: Snapshot {
                schema_version: SNAPSHOT_VERSION,
                context,
                work_revision,
                projection: pending_verification(),
                historical_receipts: Vec::new(),
                incumbent: None,
                incumbent_history: Vec::new(),
                judge_proposals: Vec::new(),
                wave_two: None,
            },
        }
    }

    pub fn context(&self) -> &CurrentAcceptanceContext {
        &self.state.context
    }

    pub fn work_revision(&self) -> WorkRevision {
        self.state.work_revision
    }

    pub fn projection(&self) -> &AcceptanceProjection {
        &self.state.projection
    }

    pub fn historical_receipts(&self) -> &[ValidatedVerdict] {
        &self.state.historical_receipts
    }

    pub fn incumbent(&self) -> Option<&RetainedIncumbent> {
        self.state.incumbent.as_ref()
    }

    pub fn incumbent_history(&self) -> &[RetainedIncumbent] {
        &self.state.incumbent_history
    }

    pub fn judge_proposals(&self) -> &[JudgeProposal] {
        &self.state.judge_proposals
    }

    /// 推进权威 Work 修订。冻结输入有变化时，当前候选重新等待验收。
    pub fn advance_context(
        &mut self,
        expected: WorkRevision,
        context: CurrentAcceptanceContext,
    ) -> Result<WorkRevision, CommitError> {
        self.check_revision(expected)?;
        if context.work != self.state.context.work
            || context.intent < self.state.context.intent
            || context.intent.0 > MAX_SAFE_INTEGER
        {
            return Err(CommitError::InvalidTransition(
                "invalid acceptance context update".into(),
            ));
        }
        let revision = next_revision(expected)?;
        if context != self.state.context {
            self.state.context = context;
            self.state.projection = pending_verification();
        }
        self.state.work_revision = revision;
        Ok(revision)
    }

    pub fn apply_judge_proposal(&mut self, proposal: JudgeProposal) {
        self.state.judge_proposals.push(proposal);
    }

    /// 一次更新提交第一波的独立验收、保留候选以及下一波的验收预算。
    pub fn commit_wave_one(
        &mut self,
        current: &CurrentAcceptanceContext,
        expected_work_rev: WorkRevision,
        record: ValidatedVerdict,
        rollout_summary: String,
        verification_budget: u64,
    ) -> Result<VerdictCommitReceipt, CommitError> {
        let revision = self.prepare_verdict(current, expected_work_rev, &record, None)?;
        if self.state.incumbent.is_some() || !(1..=MAX_SAFE_INTEGER).contains(&verification_budget)
        {
            return Err(CommitError::InvalidTransition(
                "wave one requires an empty incumbent slot and a positive verification budget"
                    .into(),
            ));
        }
        let incumbent = retain(&record, 1, rollout_summary)?;
        self.state.incumbent = Some(incumbent);
        self.state.wave_two = Some(WaveTwo::Reserved(verification_budget));
        Ok(self.commit(revision, record))
    }

    /// 启动前将保留的预算交给这个挑战者，提交令牌绑定当前两种修订。
    pub fn start_wave_two(
        &mut self,
        expected_work_rev: WorkRevision,
        required_verification_budget: u64,
    ) -> Result<WaveTwoAttempt, CommitError> {
        self.check_revision(expected_work_rev)?;
        let Some(WaveTwo::Reserved(verification_budget)) = self.state.wave_two else {
            return Err(CommitError::InvalidTransition(
                "wave two has no reserved verification budget".into(),
            ));
        };
        let Some(retained) = self.incumbent() else {
            return Err(CommitError::InvalidTransition(
                "wave two requires an incumbent".into(),
            ));
        };
        let incumbent = &retained.incumbent;
        if required_verification_budget == 0 || required_verification_budget > verification_budget {
            return Err(CommitError::InvalidTransition(
                "insufficient reserved verification budget".into(),
            ));
        }
        if !incumbent.is_eligible_for(self.context())
            || incumbent.candidate == self.context().candidate
        {
            return Err(CommitError::InvalidTransition(
                "wave two requires a distinct challenger under the incumbent's frozen criteria"
                    .into(),
            ));
        }
        let attempt = WaveTwoAttempt {
            context: self.context().clone(),
            work_revision: expected_work_rev,
            incumbent_revision: incumbent.incumbent_revision,
            verification_budget,
        };
        self.state.wave_two = Some(WaveTwo::Running(attempt.clone()));
        Ok(attempt)
    }

    /// 在取消、耗尽或恢复后放弃这次运行，保留当前 Incumbent。
    pub fn abandon_wave_two(&mut self, attempt: &WaveTwoAttempt) -> Result<(), CommitError> {
        self.check_running_wave(attempt)?;
        self.state.wave_two = None;
        Ok(())
    }

    pub fn running_wave_two(&self) -> Option<&WaveTwoAttempt> {
        match &self.state.wave_two {
            Some(WaveTwo::Running(attempt)) => Some(attempt),
            _ => None,
        }
    }

    /// 分数来自冻结 profile 下独立验证的裁决，使用 `VerifiedScore` 的固定比较顺序。
    pub fn finish_wave_two(
        &mut self,
        current: &CurrentAcceptanceContext,
        attempt: &WaveTwoAttempt,
        expected_incumbent_revision: u64,
        record: ValidatedVerdict,
        rollout_summary: String,
    ) -> Result<VerdictCommitReceipt, CommitError> {
        let revision = self.prepare_verdict(current, attempt.work_revision, &record, None)?;
        let incumbent_check = self.check_running_wave(attempt).and_then(|()| {
            let retained = self.incumbent().ok_or_else(|| {
                CommitError::InvalidTransition("wave two requires an incumbent".into())
            })?;
            let incumbent = &retained.incumbent;
            let actual = incumbent.incumbent_revision;
            if expected_incumbent_revision != actual || attempt.incumbent_revision != actual {
                return Err(CommitError::RevisionConflict {
                    expected: WorkRevision(expected_incumbent_revision),
                    actual: WorkRevision(actual),
                });
            }
            if &attempt.context != current || !incumbent.is_eligible_for(current) {
                return Err(CommitError::InvalidTransition(
                    "wave two acceptance context drifted".into(),
                ));
            }
            Ok(incumbent)
        });
        let incumbent = match incumbent_check {
            Ok(incumbent) => incumbent,
            Err(error) => {
                self.archive(record);
                return Err(error);
            }
        };
        let promotion = if matches!(record.projection, AcceptanceProjection::Accepted { .. })
            && record
                .score
                .as_ref()
                .is_some_and(|score| score > &incumbent.score)
        {
            Some(retain(
                &record,
                incumbent.incumbent_revision + 1,
                rollout_summary,
            )?)
        } else {
            None
        };

        if let Some(challenger) = promotion
            && let Some(previous) = self.state.incumbent.replace(challenger)
        {
            self.state.incumbent_history.push(previous);
        }
        self.state.wave_two = None;
        Ok(self.commit(revision, record))
    }

    fn check_running_wave(&self, attempt: &WaveTwoAttempt) -> Result<(), CommitError> {
        if self.running_wave_two() != Some(attempt) {
            return Err(CommitError::InvalidTransition(
                "wave two attempt is no longer active".into(),
            ));
        }
        Ok(())
    }

    fn check_revision(&self, expected: WorkRevision) -> Result<(), CommitError> {
        let actual = self.work_revision();
        if actual != expected {
            return Err(CommitError::RevisionConflict { expected, actual });
        }
        Ok(())
    }

    fn archive(&mut self, record: ValidatedVerdict) {
        if !self.state.historical_receipts.contains(&record) {
            self.state.historical_receipts.push(record);
        }
    }

    fn prepare_verdict(
        &mut self,
        current: &CurrentAcceptanceContext,
        expected: WorkRevision,
        record: &ValidatedVerdict,
        frozen_candidate: Option<(&CurrentAcceptanceContext, &ArtifactManifestDigest)>,
    ) -> Result<WorkRevision, CommitError> {
        validate_verdict(record)?;
        let cas = self.check_revision(expected).and_then(|()| {
            if current != self.context()
                || *current != CurrentAcceptanceContext::from(&record.request)
            {
                return Err(CommitError::InvalidTransition(
                    "acceptance context drifted".into(),
                ));
            }
            if frozen_candidate.is_some_and(|(context, artifacts)| {
                context != current || artifacts != &record.request.artifacts
            }) {
                return Err(CommitError::InvalidTransition(
                    "verdict does not verify the frozen candidate artifacts".into(),
                ));
            }
            Ok(())
        });
        if let Err(error) = cas {
            self.archive(record.clone());
            return Err(error);
        }

        if self
            .historical_receipts()
            .iter()
            .any(|old| old.receipt.id == record.receipt.id)
        {
            return Err(CommitError::InvalidTransition(
                "verdict receipt was already recorded".into(),
            ));
        }
        next_revision(expected)
    }

    fn commit(&mut self, revision: WorkRevision, record: ValidatedVerdict) -> VerdictCommitReceipt {
        self.state.work_revision = revision;
        self.state.projection = record.projection.clone();
        let receipt = VerdictCommitReceipt {
            work_revision: revision,
            receipt: record.receipt.id.clone(),
            projection: record.projection.clone(),
        };
        self.state.historical_receipts.push(record);
        receipt
    }

    pub fn serialize_snapshot(&self) -> Result<String, CommitError> {
        encode_wire(&self.state)
    }

    /// 从同一份快照恢复指针、回执与预留预算。
    pub fn restore_snapshot(bytes: &str) -> Result<Self, CommitError> {
        let wire =
            kiana_json::parse(bytes).map_err(|error| CommitError::Storage(error.to_string()))?;
        let version = wire
            .get("schemaVersion")
            .and_then(serde_json::Value::as_u64)
            .and_then(|version| u32::try_from(version).ok())
            .ok_or_else(|| CommitError::Storage("invalid incumbent snapshot version".into()))?;
        if version != SNAPSHOT_VERSION {
            return Err(CommitError::UnsupportedSchema(version));
        }
        let state: Snapshot = serde_json::from_value(wire)
            .map_err(|error| CommitError::Storage(error.to_string()))?;
        let ledger = Self { state };
        ledger.check_snapshot()?;
        Ok(ledger)
    }

    fn check_snapshot(&self) -> Result<(), CommitError> {
        let invalid = || CommitError::Storage("inconsistent incumbent snapshot".into());
        for record in self.historical_receipts() {
            validate_verdict(record).map_err(|_| invalid())?;
        }
        for (index, retained) in self
            .incumbent_history()
            .iter()
            .chain(self.incumbent())
            .enumerate()
        {
            let incumbent = &retained.incumbent;
            let matches_receipt = self
                .historical_receipts()
                .iter()
                .filter(|record| record.receipt.id == incumbent.receipt)
                .any(|record| {
                    retain(record, index as u64 + 1, retained.rollout_summary.clone())
                        .is_ok_and(|restored| restored == *retained)
                });
            if !matches_receipt || incumbent.work != self.context().work {
                return Err(invalid());
            }
        }
        let valid_wave = match &self.state.wave_two {
            None => true,
            Some(WaveTwo::Reserved(budget)) => {
                self.incumbent().is_some() && (1..=MAX_SAFE_INTEGER).contains(budget)
            }
            Some(WaveTwo::Running(attempt)) => self.incumbent().is_some_and(|retained| {
                let incumbent = &retained.incumbent;
                (1..=MAX_SAFE_INTEGER).contains(&attempt.verification_budget)
                    && attempt.work_revision <= self.work_revision()
                    && attempt.incumbent_revision == incumbent.incumbent_revision
                    && incumbent.is_eligible_for(&attempt.context)
                    && incumbent.candidate != attempt.context.candidate
            }),
        };
        if !valid_wave || (self.incumbent().is_none() && !self.incumbent_history().is_empty()) {
            return Err(invalid());
        }
        Ok(())
    }
}

/// 提交当前候选的独立裁决，期望 Work 修订在启动验证时捕获。CAS 拒绝时仍归档原始裁决。
pub fn apply_verdict(
    store: &mut IncumbentLedger,
    current: &CurrentAcceptanceContext,
    expected_work_rev: WorkRevision,
    record: ValidatedVerdict,
) -> Result<VerdictCommitReceipt, CommitError> {
    apply_verdict_for_artifacts(store, current, expected_work_rev, record, None)
}

pub(super) fn apply_verdict_for_artifacts(
    store: &mut IncumbentLedger,
    current: &CurrentAcceptanceContext,
    expected_work_rev: WorkRevision,
    record: ValidatedVerdict,
    frozen_candidate: Option<(&CurrentAcceptanceContext, &ArtifactManifestDigest)>,
) -> Result<VerdictCommitReceipt, CommitError> {
    let revision = store.prepare_verdict(current, expected_work_rev, &record, frozen_candidate)?;
    Ok(store.commit(revision, record))
}

/// 由独立回执的裁决推导候选状态。
pub fn project_verification_receipt(receipt: &VerificationReceipt) -> AcceptanceProjection {
    match &receipt.outcome {
        VerificationOutcome::Passed { .. } => AcceptanceProjection::Accepted {
            receipt: receipt.id.clone(),
        },
        VerificationOutcome::Failed { .. } => AcceptanceProjection::Rejected {
            receipt: receipt.id.clone(),
        },
        VerificationOutcome::Unverifiable { gap } => AcceptanceProjection::Unverified {
            reason: gap.clone(),
        },
        VerificationOutcome::SpecTestConflict { .. } => AcceptanceProjection::SpecTestConflict {
            receipt: receipt.id.clone(),
        },
    }
}

pub(super) fn pending_verification() -> AcceptanceProjection {
    AcceptanceProjection::Unverified {
        reason: VerificationGap {
            code: "pending_independent_verification".into(),
            detail: "The candidate requires independent verification.".into(),
            missing_checks: vec!["independent_verification".into()],
        },
    }
}

fn retain(
    record: &ValidatedVerdict,
    incumbent_revision: u64,
    rollout_summary: String,
) -> Result<RetainedIncumbent, CommitError> {
    let score = record.score.as_ref().ok_or_else(|| {
        CommitError::InvalidChange("incumbent requires an independently verified score".into())
    })?;
    if !matches!(record.projection, AcceptanceProjection::Accepted { .. })
        || rollout_summary.trim().is_empty()
        || incumbent_revision > MAX_SAFE_INTEGER
    {
        return Err(CommitError::InvalidTransition(
            "incumbent requires an independent pass, a rollout summary, and a valid revision"
                .into(),
        ));
    }
    let request = &record.request;
    Ok(RetainedIncumbent {
        incumbent: Incumbent {
            work: request.work.clone(),
            candidate: request.candidate.clone(),
            receipt: record.receipt.id.clone(),
            score: score.clone(),
            bytes: request.artifacts.clone(),
            spec: request.spec.clone(),
            intent: request.intent,
            base: request.base.clone(),
            profile: request.profile.clone(),
            incumbent_revision,
        },
        rollout_summary,
    })
}

fn validate_verdict(record: &ValidatedVerdict) -> Result<(), CommitError> {
    let request = &record.request;
    let receipt = &record.receipt;
    let evidence = match &receipt.outcome {
        VerificationOutcome::Passed { evidence } | VerificationOutcome::Failed { evidence } => {
            evidence
        }
        VerificationOutcome::SpecTestConflict { conflict } => {
            if conflict.intent_revision != request.intent {
                return Err(CommitError::InvalidChange(
                    "conflict intent mismatch".into(),
                ));
            }
            &conflict.repro_evidence
        }
        VerificationOutcome::Unverifiable { .. } => &receipt.evidence,
    };
    if receipt.id.as_str().trim().is_empty()
        || request.intent.0 > MAX_SAFE_INTEGER
        || receipt.request != request.digest().map_err(CommitError::InvalidChange)?
        || record.projection != project_verification_receipt(receipt)
        || [evidence, &receipt.evidence].into_iter().any(|evidence| {
            evidence.work != request.work
                || !(1..=MAX_SAFE_INTEGER).contains(&evidence.byte_len)
                || evidence.validate().is_err()
        })
        || receipt
            .suite_ran
            .as_ref()
            .is_some_and(|suite| suite.log_evidence.byte_len > MAX_SAFE_INTEGER)
        || record.score.as_ref().is_some_and(|score| {
            score.primary_points.unsigned_abs() > MAX_SAFE_INTEGER
                || score.secondary_points.unsigned_abs() > MAX_SAFE_INTEGER
                || score.tie_break_key.trim().is_empty()
        })
    {
        return Err(CommitError::InvalidChange(
            "verdict has inconsistent receipt, projection, or evidence bindings".into(),
        ));
    }
    Ok(())
}

fn next_revision(revision: WorkRevision) -> Result<WorkRevision, CommitError> {
    revision
        .next()
        .filter(|revision| revision.0 <= MAX_SAFE_INTEGER)
        .ok_or_else(|| CommitError::InvalidTransition("work revision exhausted".into()))
}

pub(super) fn encode_wire(value: &impl Serialize) -> Result<String, CommitError> {
    let value =
        serde_json::to_value(value).map_err(|error| CommitError::Storage(error.to_string()))?;
    let encoded = canonical_json_string(&value);
    // 禁止把超出安全范围的整数静默舍入为另一个修订号或评分。
    let decoded =
        kiana_json::parse(&encoded).map_err(|error| CommitError::Storage(error.to_string()))?;
    if value != decoded {
        return Err(CommitError::Storage(
            "acceptance data contains a number that cannot round-trip".into(),
        ));
    }
    Ok(encoded)
}
