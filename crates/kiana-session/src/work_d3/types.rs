//! WP-D3 独立验收与 Incumbent 保护的共享窄类型。
//!
//! 严格复用 WP-D0 的 `WorkUid`、`CandidateRevision`、`IntentRevision`、`Digest`、
//! `EvidenceRef`、`VerificationOutcome`、`VerificationGap` 与 `ConflictEvidence`，
//! 所有可序列化契约通过 `kiana-json` 规范编码。

use std::fmt;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::work_d0::types::{
    CandidateRevision, Digest, EvidenceRef, IntentRevision, WorkUid, canonical_json_digest,
};
use crate::work_d0::verification::{VerificationGap, VerificationOutcome};

macro_rules! digest_newtype {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub Digest);

        impl $name {
            /// 计算原始字节的 SHA-256 摘要。
            pub fn from_bytes(bytes: &[u8]) -> Self {
                Self(Digest::from_bytes(bytes))
            }

            /// 计算任意规范 JSON 值的 SHA-256 摘要。
            pub fn from_canonical_json(value: &serde_json::Value) -> Self {
                Self(canonical_json_digest(value))
            }

            /// 校验已有 64 位小写十六进制摘要。
            pub fn parse(value: impl Into<String>) -> Result<Self, String> {
                Digest::parse(value).map(Self)
            }

            /// 字符串视图。
            pub fn as_str(&self) -> &str {
                self.0.as_str()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

macro_rules! id_newtype {
    ($(#[$meta:meta])* $name:ident, $label:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            /// 构造并校验非空。
            pub fn new(value: impl Into<String>) -> Result<Self, String> {
                let value = value.into();
                if value.trim().is_empty() {
                    return Err(concat!($label, " must not be empty").to_string());
                }
                Ok(Self(value))
            }

            /// 字符串视图。
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

digest_newtype!(
    /// 候选产物清单摘要。
    ArtifactManifestDigest
);
digest_newtype!(
    /// 冻结规格摘要。
    FrozenSpecDigest
);
digest_newtype!(
    /// 基线工作区树摘要。
    WorkspaceDigest
);
digest_newtype!(
    /// 冻结测试及 harness 清单摘要。
    TestManifestDigest
);
digest_newtype!(
    /// Verifier profile 指纹摘要。
    VerifierProfileDigest
);
digest_newtype!(
    /// Verifier 运行环境指纹摘要。
    EnvironmentDigest
);
digest_newtype!(
    /// 完整 `VerificationRequest` 规范 JSON 的摘要。
    VerificationRequestDigest
);

id_newtype!(
    /// 独立验证回执稳定 ID。
    ReceiptId,
    "receipt_id"
);
id_newtype!(
    /// 人工显式确认审计决策 ID。
    DecisionId,
    "decision_id"
);

/// 独立验收请求的冻结输入契约。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationRequest {
    pub work: WorkUid,
    pub candidate: CandidateRevision,
    pub artifacts: ArtifactManifestDigest,
    pub spec: FrozenSpecDigest,
    pub intent: IntentRevision,
    pub base: WorkspaceDigest,
    pub suite: TestManifestDigest,
    pub profile: VerifierProfileDigest,
    pub environment: EnvironmentDigest,
}

impl VerificationRequest {
    /// 计算本请求的规范 JSON SHA-256 摘要。
    pub fn digest(&self) -> Result<VerificationRequestDigest, String> {
        let value = serde_json::to_value(self).map_err(|error| error.to_string())?;
        Ok(VerificationRequestDigest::from_canonical_json(&value))
    }
}

/// 宿主记录的 `SUITE_RAN` 运行见证。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuiteRunEvidence {
    /// 固定运行见证标记（必须等于 `"SUITE_RAN"`）。
    pub marker: String,
    /// 可信宿主实际执行的命令向量。
    pub command: Vec<String>,
    /// 本次必跑且真实执行过的检查 ID 列表。
    pub executed_check_ids: Vec<String>,
    /// 进程退出码（被取消时为 `None`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// 退出或取消分类（如 `"exited"` / `"cancelled"` / `"timed_out"`）。
    pub exit_classification: String,
    /// 运行前测试清单指纹。
    pub pre_test_digest: TestManifestDigest,
    /// 运行后测试清单指纹（必须与运行前一致）。
    pub post_test_digest: TestManifestDigest,
    /// 运行前候选指纹。
    pub pre_candidate_digest: ArtifactManifestDigest,
    /// 运行后候选指纹（必须与运行前一致）。
    pub post_candidate_digest: ArtifactManifestDigest,
    /// 运行日志与输出摘要。
    pub log_evidence: EvidenceRef,
}

/// 独立验证产生的完整回执。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationReceipt {
    pub id: ReceiptId,
    pub request: VerificationRequestDigest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suite_ran: Option<SuiteRunEvidence>,
    pub outcome: VerificationOutcome,
    pub evidence: EvidenceRef,
}

/// 预冻结打分器的确定性已核验评分（使用整数分值与字典序 tie-break，避免浮点不确定性）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedScore {
    /// 主分数（越大越优，例如通过的必跑检查数或标定基点）。
    pub primary_points: i64,
    /// 次级确定性 tie-break（例如改动规模负惩罚，越大越优）。
    pub secondary_points: i64,
    /// 稳定字典序打破平局键（例如候选 revision 或摘要）。
    pub tie_break_key: String,
}

/// PDR 跨波次保留的最佳已独立验证候选。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Incumbent {
    pub work: WorkUid,
    pub candidate: CandidateRevision,
    pub receipt: ReceiptId,
    pub score: VerifiedScore,
    pub bytes: ArtifactManifestDigest,
    pub spec: FrozenSpecDigest,
    pub intent: IntentRevision,
    pub base: WorkspaceDigest,
    pub profile: VerifierProfileDigest,
    pub incumbent_revision: u64,
}

/// The exact frozen dependencies against which a retained receipt is checked.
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

/// 独立验收状态的五态投影。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AcceptanceProjection {
    Accepted { receipt: ReceiptId },
    Rejected { receipt: ReceiptId },
    Unverified { reason: VerificationGap },
    SpecTestConflict { receipt: ReceiptId },
    UserAcceptedUnverified { decision: DecisionId },
}

/// 宿主复核 provenance 后允许提交的裁决载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidatedVerdict {
    pub request: VerificationRequest,
    pub receipt: VerificationReceipt,
    pub projection: AcceptanceProjection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<VerifiedScore>,
}

/// 独立验收执行错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VerifierError {
    #[error("verification cancelled")]
    Cancelled,
    #[error("workspace materialization rejected: {0}")]
    WorkspaceViolation(String),
    #[error("test suite integrity violation: {0}")]
    IntegrityViolation(String),
    #[error("verifier provenance check failed: {0}")]
    InvalidProvenance(String),
    #[error("verifier infrastructure failed: {0}")]
    Infrastructure(String),
}

/// 独立验收执行器契约（单线程 `LocalSet` 兼容，显式传递 `CancellationToken`）。
#[allow(clippy::double_must_use)]
#[async_trait::async_trait(?Send)]
pub trait IndependentVerifier {
    async fn verify(
        &self,
        req: VerificationRequest,
        cancel: &CancellationToken,
    ) -> Result<VerificationReceipt, VerifierError>;
}

/// 非编码交付验收 profile 类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NonCodingProfile {
    /// 结构化交付：独立核验 schema、字段约束、来源引用与取值。
    StructuredDeliverable {
        schema_digest: Digest,
        required_fields: Vec<String>,
        require_source_citations: bool,
    },
    /// 人工显式确认：无独立 oracle 时只产出 `UserAcceptedUnverified`。
    ManualConfirmation,
}

/// 单 Work 内由多个有序成分合并而成的组合候选版本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompositeRevision {
    pub work: WorkUid,
    pub revision: CandidateRevision,
    /// 有序成分列表（顺序变化必须改变组合 digest）。
    pub component_revisions: Vec<CandidateRevision>,
    pub base: WorkspaceDigest,
    pub merged_tree: ArtifactManifestDigest,
    pub intent: IntentRevision,
    pub spec: FrozenSpecDigest,
}

/// 单 Work 内分叉/冲突候选（保留双方产物，各自独立投影）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DivergedCandidate {
    pub work: WorkUid,
    pub branch_id: String,
    pub revision: CandidateRevision,
    pub artifacts: ArtifactManifestDigest,
    pub base: WorkspaceDigest,
    pub conflict_paths: Vec<String>,
    pub projection: AcceptanceProjection,
}
