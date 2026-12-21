//! WP-D1 动态派工、等待图与局部事务修复共享窄类型。

use std::fmt;

use serde::{Deserialize, Serialize};

use kiana_session::subagent::work::RunId;
pub use kiana_session::work_d0::PlanRevision;
pub use kiana_session::work_d0::extensions::StepId;
pub use kiana_session::work_d0::routing_types::{CalibrationId, Topology, WorkerSlots};
pub use kiana_session::work_d1_shared::{PathScope, WorkspaceDigest};

/// 编排代次（每次修复或重启递增，防止迟到回执跨代次推进状态）。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Generation(pub u64);

impl Generation {
    pub const ZERO: Self = Self(0);

    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// 同一步骤内的尝试序号（从 1 开始）。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct AttemptNo(pub u32);

/// 工件稳定标识。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ArtifactId(pub String);

impl ArtifactId {
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.trim().is_empty() || value.trim() != value {
            return Err("artifact_id must be non-empty without surrounding whitespace".to_string());
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ArtifactId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// 预算预留稳定标识。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReservationId(pub String);

impl ReservationId {
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err("reservation_id must not be empty".to_string());
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 绑定 Run、步骤、尝试序号与代次的唯一尝试键。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptKey {
    pub run: RunId,
    pub step: StepId,
    pub attempt: AttemptNo,
    pub generation: Generation,
}
