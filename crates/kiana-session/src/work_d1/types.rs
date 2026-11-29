//! WP-D1 动态派工、等待图与局部事务修复共享窄类型。

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::subagent::work::RunId;
pub use crate::work_d0::extensions::StepId;
use crate::work_d0::types::Digest;

/// 计划图单调修订号。
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct PlanRevision(pub u64);

impl PlanRevision {
    pub const ZERO: Self = Self(0);

    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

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

/// 路由校准档位标识。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CalibrationId(pub String);

impl CalibrationId {
    pub fn new(value: impl Into<String>) -> Result<Self, String> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err("calibration_id must not be empty".to_string());
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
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

/// 工作区内容摘要（用于四道 fence CAS 校验）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorkspaceDigest(pub Digest);

impl WorkspaceDigest {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        Self(Digest::from_bytes(bytes))
    }
}

/// 活跃 worker 槽位数，硬上限为 2。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorkerSlots(u8);

impl WorkerSlots {
    /// WP-D1 规定的最大活跃 worker 槽位数。
    pub const MAX: u8 = 2;

    /// 校验范围 `1..=2`。
    pub fn new(slots: u8) -> Result<Self, String> {
        if slots == 0 || slots > Self::MAX {
            return Err(format!(
                "worker slots must be in 1..={}, got {slots}",
                Self::MAX
            ));
        }
        Ok(Self(slots))
    }

    /// 夹紧到 `1..=2`（供路由降级计算）。
    pub fn clamped(requested: usize) -> Self {
        Self(requested.clamp(1, Self::MAX as usize) as u8)
    }

    /// 数值视图。
    pub fn get(self) -> u8 {
        self.0
    }
}

/// Work 执行拓扑（默认 SingleAgent，经校准门禁才可升级为 PmWorkers）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Topology {
    SingleAgent,
    PmWorkers {
        slots: WorkerSlots,
        calibration: CalibrationId,
    },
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

/// 保守路径作用域：明确路径集合、空集合或未知/不明确作用域（按冲突处理）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum PathScope {
    /// 不访问任何路径。
    Empty,
    /// 明确声明的相对路径或目录前缀集合（以 `/` 分隔，规范化后无 `..`）。
    Paths { entries: BTreeSet<String> },
    /// 路径不明确或无法静态判定，并行分析与写域检查一律按保守冲突处理。
    Unknown,
}

impl PathScope {
    /// 构造并校验规范化相对路径集合。
    pub fn from_paths<I, S>(paths: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut entries = BTreeSet::new();
        for raw in paths {
            let normalized = normalize_scope_entry(raw.as_ref())?;
            entries.insert(normalized);
        }
        if entries.is_empty() {
            Ok(Self::Empty)
        } else {
            Ok(Self::Paths { entries })
        }
    }

    /// 校验作用域内所有路径项均不越界、不含空字节或 `..`。
    pub fn validate(&self) -> Result<(), String> {
        if let Self::Paths { entries } = self {
            for entry in entries {
                normalize_scope_entry(entry)?;
            }
        }
        Ok(())
    }

    /// 是否为空（明确无路径访问）。
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Empty => true,
            Self::Paths { entries } => entries.is_empty(),
            Self::Unknown => false,
        }
    }

    /// 是否为未知/不明确作用域。
    pub fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown)
    }

    /// 保守重叠判定：任一方为 `Unknown` 且另一方非空时视为重叠；前缀或精确相等视为重叠。
    pub fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Empty, _) | (_, Self::Empty) => false,
            (Self::Unknown, _) | (_, Self::Unknown) => true,
            (Self::Paths { entries: left }, Self::Paths { entries: right }) => left
                .iter()
                .any(|a| right.iter().any(|b| paths_overlap(a, b))),
        }
    }

    /// 判断 `candidate` 路径是否严格落在本作用域允许的范围内。
    pub fn contains_path(&self, candidate: &str) -> bool {
        let Ok(normalized) = normalize_scope_entry(candidate) else {
            return false;
        };
        match self {
            Self::Empty | Self::Unknown => false,
            Self::Paths { entries } => entries
                .iter()
                .any(|allowed| path_covers(allowed, &normalized)),
        }
    }

    /// 合并两个路径作用域（任一方为 `Unknown` 则结果为 `Unknown`）。
    pub fn union(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Empty, rhs) => rhs.clone(),
            (lhs, Self::Empty) => lhs.clone(),
            (Self::Paths { entries: left }, Self::Paths { entries: right }) => {
                let mut entries = left.clone();
                entries.extend(right.iter().cloned());
                Self::Paths { entries }
            }
        }
    }
}

fn normalize_scope_entry(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw.contains('\0') || raw.contains('\\') {
        return Err(format!("invalid path scope entry `{raw}`"));
    }
    if raw.starts_with('/') {
        return Err(format!("path scope entry must be relative: `{raw}`"));
    }
    let mut parts = Vec::new();
    for segment in raw.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(format!("path scope entry escapes work root: `{raw}`"));
        }
        parts.push(segment);
    }
    if parts.is_empty() {
        return Err(format!("path scope entry resolves to empty: `{raw}`"));
    }
    Ok(parts.join("/"))
}

fn path_covers(prefix: &str, candidate: &str) -> bool {
    candidate == prefix
        || candidate
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn paths_overlap(left: &str, right: &str) -> bool {
    path_covers(left, right) || path_covers(right, left)
}
