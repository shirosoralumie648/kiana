//! WP-D0 验证裁决、独立投影与验收写权守卫。
//!
//! 宿主提供已认证的写入来源和当前修订。守卫检查裁决的归属、修订和证据引用，
//! 返回可提交的生命周期投影。证据原件复验与状态提交由调用方负责。

use serde::{Deserialize, Serialize};

use super::types::{
    CandidateRevision, ClauseId, EvidenceRef, IntentRevision, WorkUid, canonical_json_string,
};
use crate::subagent::result::ReceiptStatus;
use crate::subagent::work::{RunId, WorkTerminal};

/// 验证记录的当前协议版本。
pub const VERIFICATION_SCHEMA_VERSION: u32 = 1;

/// 无法完成验证时记录的原因与缺失检查。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationGap {
    pub code: String,
    pub detail: String,
    pub missing_checks: Vec<String>,
}

/// 将测试冲突绑定到冻结条款、意图修订及复现证据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictEvidence {
    pub clause_id: ClauseId,
    pub test_id: String,
    pub intent_revision: IntentRevision,
    pub expected_behavior: String,
    pub observed_behavior: String,
    pub repro_evidence: EvidenceRef,
}

/// 绑定证据或缺口的四类独立验证裁决。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VerificationOutcome {
    Passed { evidence: EvidenceRef },
    Failed { evidence: EvidenceRef },
    Unverifiable { gap: VerificationGap },
    SpecTestConflict { conflict: ConflictEvidence },
}

/// 绑定 Work、候选产物及意图修订的版本化裁决记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationRecord {
    pub schema_version: u32,
    pub work: WorkUid,
    pub candidate: CandidateRevision,
    pub intent: IntentRevision,
    pub outcome: VerificationOutcome,
}

/// 执行终态投影，保留对应的 Run。
#[derive(Debug, Clone, PartialEq)]
pub struct RunTerminalProjection {
    pub run_id: RunId,
    pub terminal: WorkTerminal,
}

/// 工具回执投影，标识 Run 中的具体调用及回执状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptProjection {
    pub run_id: RunId,
    pub tool_call_id: String,
    pub status: ReceiptStatus,
}

/// 裁决投影，保留裁决关联的 Work、候选及意图修订。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerdictProjection {
    pub record: VerificationRecord,
}

/// 验收流程可以提交的 Work 生命周期状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleProjection {
    Accepted,
    Rejected,
    ConflictEscalated,
    UserAcceptedUnverified { decision_id: String },
}

/// 宿主认证的写入来源。用户覆盖需携带审计决策标识。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteAuthoritySource {
    IndependentVerifier,
    ModelSelfClaim,
    SummaryOrRetrieval,
    RunCompletion,
    UserForceAccept { decision_id: String },
}

/// 验收守卫拒绝生成生命周期投影的原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VerdictGuardError {
    #[error("writer is not authorized to transition acceptance")]
    UnauthorizedWriter,
    #[error("unsupported verification schema version {0}")]
    UnsupportedSchema(u32),
    #[error("verification record belongs to another work")]
    WorkMismatch,
    #[error("verification record has a stale candidate revision")]
    StaleCandidateRevision,
    #[error("verification record has a stale intent revision")]
    StaleIntentRevision,
    #[error("verification evidence reference is missing or invalid")]
    MissingOrInvalidEvidence,
    #[error("verification could not reach a verdict")]
    Unverifiable,
    #[error("a spec/test conflict requires a new intent decision")]
    SpecTestConflict,
    #[error("user acceptance requires a decision ID")]
    MissingUserDecision,
}

/// 审核写入来源与裁决绑定，生成一次验收相关的生命周期投影。
///
/// 调用方须在提交所依据的同一状态快照上检查当前 Work、候选和意图修订。
/// 无法验证时返回错误，由宿主保留等待验证状态。独立验证确认冲突时升级待裁决，
/// 用户覆盖须提供审计决策标识，并且不得覆盖当前修订的规格与测试冲突。
pub fn evaluate_acceptance_transition(
    current_work: &WorkUid,
    current_candidate: &CandidateRevision,
    current_intent: IntentRevision,
    record: &VerificationRecord,
    authority: WriteAuthoritySource,
) -> Result<LifecycleProjection, VerdictGuardError> {
    let user_decision = match authority {
        WriteAuthoritySource::IndependentVerifier => None,
        WriteAuthoritySource::UserForceAccept { decision_id } => Some(decision_id),
        WriteAuthoritySource::ModelSelfClaim
        | WriteAuthoritySource::SummaryOrRetrieval
        | WriteAuthoritySource::RunCompletion => return Err(VerdictGuardError::UnauthorizedWriter),
    };

    if record.schema_version != VERIFICATION_SCHEMA_VERSION {
        return Err(VerdictGuardError::UnsupportedSchema(record.schema_version));
    }
    if &record.work != current_work {
        return Err(VerdictGuardError::WorkMismatch);
    }
    if &record.candidate != current_candidate {
        return Err(VerdictGuardError::StaleCandidateRevision);
    }
    if record.intent != current_intent {
        return Err(VerdictGuardError::StaleIntentRevision);
    }
    if let VerificationOutcome::SpecTestConflict { conflict } = &record.outcome
        && conflict.intent_revision != current_intent
    {
        return Err(VerdictGuardError::StaleIntentRevision);
    }
    if let Some(evidence) = record.outcome.evidence()
        && (&evidence.work != current_work
            || evidence.byte_len == 0
            || evidence.validate().is_err())
    {
        return Err(VerdictGuardError::MissingOrInvalidEvidence);
    }

    if let Some(decision_id) = user_decision {
        if decision_id.trim().is_empty() {
            return Err(VerdictGuardError::MissingUserDecision);
        }
        if matches!(record.outcome, VerificationOutcome::SpecTestConflict { .. }) {
            return Err(VerdictGuardError::SpecTestConflict);
        }
        return Ok(LifecycleProjection::UserAcceptedUnverified { decision_id });
    }

    match &record.outcome {
        VerificationOutcome::Passed { .. } => Ok(LifecycleProjection::Accepted),
        VerificationOutcome::Failed { .. } => Ok(LifecycleProjection::Rejected),
        VerificationOutcome::Unverifiable { .. } => Err(VerdictGuardError::Unverifiable),
        VerificationOutcome::SpecTestConflict { .. } => Ok(LifecycleProjection::ConflictEscalated),
    }
}

impl VerificationOutcome {
    fn evidence(&self) -> Option<&EvidenceRef> {
        match self {
            Self::Passed { evidence } | Self::Failed { evidence } => Some(evidence),
            Self::SpecTestConflict { conflict } => Some(&conflict.repro_evidence),
            Self::Unverifiable { .. } => None,
        }
    }
}

/// 使用项目规范的紧凑 JSON 编码裁决记录。
///
/// 线协议使用 JSON 数字。超出 JavaScript 安全整数范围的修订号或字节数返回错误，
/// 避免规范编码时舍入后指向不同的修订或证据。
pub fn encode_verification_record(
    record: &VerificationRecord,
) -> Result<String, serde_json::Error> {
    const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

    if record.intent.0 > MAX_SAFE_INTEGER
        || matches!(
            &record.outcome,
            VerificationOutcome::SpecTestConflict { conflict }
                if conflict.intent_revision.0 > MAX_SAFE_INTEGER
        )
        || record
            .outcome
            .evidence()
            .is_some_and(|evidence| evidence.byte_len > MAX_SAFE_INTEGER)
    {
        return Err(serde::ser::Error::custom(
            "verification record integer exceeds the JSON safe integer range",
        ));
    }

    let value = serde_json::to_value(record)?;
    Ok(canonical_json_string(&value))
}
