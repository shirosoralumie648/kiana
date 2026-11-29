//! WP-D2 四区上下文编译、Concord 对账与精确失效的共享窄类型。

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::work_d0::observation::SourceDep;
use crate::work_d0::{Digest, IntentRevision, ObservationId, WorkUid};
use crate::work_d1::WorkspaceDigest;

/// 物理模型端点标识（绑定模型、思考配置与计价档位）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PhysicalEndpointId(pub String);

impl PhysicalEndpointId {
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err("physical endpoint ID must not be empty".into());
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 上下文编译策略枚举（仅允许已验证的三类策略）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextStrategy {
    C1Masking,
    C2ReFold,
    C3Sch,
}

impl ContextStrategy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::C1Masking => "c1_masking",
            Self::C2ReFold => "c2_refold",
            Self::C3Sch => "c3_sch",
        }
    }
}

/// 单调递增的上下文编译纪元（权限桶、系统指令或已确认意图变化时递增）。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct ContextEpoch(pub u64);

impl ContextEpoch {
    pub const fn next(self) -> Option<Self> {
        match self.0.checked_add(1) {
            Some(next) => Some(Self(next)),
            None => None,
        }
    }
}

/// 单调递增的观测证据修订号。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct EvidenceRevision(pub u64);

impl EvidenceRevision {
    pub const fn next(self) -> Option<Self> {
        match self.0.checked_add(1) {
            Some(next) => Some(Self(next)),
            None => None,
        }
    }
}

/// 当前权限桶与授权视图的规范摘要。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AuthorityDigest(pub Digest);

impl AuthorityDigest {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self(Digest::from_bytes(bytes))
    }
}

/// 有效思考预算档位。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectiveThinking {
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
}

/// 回复与思考配额的窗口划分方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "tokens", rename_all = "snake_case")]
pub enum CompletionCap {
    /// 思考预算与可见输出共用独立回复上限（需在 cap 内扣除 `max_thinking_reserve` 后仍满足 `min_visible_output`）。
    Independent(u64),
    /// 回复与输入共享同一总上下文上限（需同时满足总窗与最低可见输出）。
    Shared(u64),
}

/// 物理端点的已准入编译档案。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelTierProfile {
    pub endpoint: PhysicalEndpointId,
    pub thinking: EffectiveThinking,
    pub admitted: BTreeSet<ContextStrategy>,
    pub context_window: u64,
    pub completion: CompletionCap,
    pub max_thinking_reserve: u64,
    pub min_visible_output: u64,
}

/// 绑定单次已编译请求全部输入权威的版本戳。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputStamp {
    pub work: WorkUid,
    pub intent: IntentRevision,
    pub evidence: EvidenceRevision,
    pub workspace: WorkspaceDigest,
    pub epoch: ContextEpoch,
    pub authority: AuthorityDigest,
}

/// 四区上下文编译器的确定性产物。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompiledContext {
    pub stamp: InputStamp,
    pub strategy: ContextStrategy,
    pub prefix_digest: Digest,
    pub envelope_digest: Digest,
    pub included: Vec<ObservationId>,
    pub excluded: Vec<ObservationId>,
    pub fold_boundary: Option<u64>,
}

/// 观测或编译视图失效的原因枚举。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvalidReason {
    LinesModified,
    FileDeleted,
    RelocationAmbiguous,
    RangeOutOfBounds,
    PermissionRevoked,
    UnknownRangeModified,
    IntentClauseDeleted,
    IntentClauseReplaced,
    IntentEpochChanged,
}

/// Concord 与失效合约产出的单条增量变更。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DependencyChange {
    Evict {
        observation: ObservationId,
        reason: InvalidReason,
    },
    Restamp {
        observation: ObservationId,
        dep: SourceDep,
    },
}
