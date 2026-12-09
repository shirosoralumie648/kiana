//! Shared Work routing and context telemetry contracts.

use serde::{Deserialize, Serialize};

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

/// 路由降级代码，线上字符串采用稳定的蛇形命名。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DegradationReason {
    /// 默认串行代码，并行准入时也以此表示无降级。
    DefaultSerial,
    InsufficientCompatibleWidth,
    UnknownPathScope,
    CouplingAboveThreshold,
    MissingOrUnverifiedCalibration,
    UnknownEstimate,
    NonPositiveNetGain,
    InsufficientBudget,
    VerificationReserveProtected,
    PermissionsDenied,
}

impl DegradationReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DefaultSerial => "default_serial",
            Self::InsufficientCompatibleWidth => "insufficient_compatible_width",
            Self::UnknownPathScope => "unknown_path_scope",
            Self::CouplingAboveThreshold => "coupling_above_threshold",
            Self::MissingOrUnverifiedCalibration => "missing_or_unverified_calibration",
            Self::UnknownEstimate => "unknown_estimate",
            Self::NonPositiveNetGain => "non_positive_net_gain",
            Self::InsufficientBudget => "insufficient_budget",
            Self::VerificationReserveProtected => "verification_reserve_protected",
            Self::PermissionsDenied => "permissions_denied",
        }
    }
}

/// 供宿主复核的路由决策。预算字段为并行候选预留，串行时均为零。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingDecision {
    pub topology: Topology,
    pub reason: DegradationReason,
    pub net_gain_ms: Option<i64>,
    pub pm_budget_tokens: u64,
    /// 所有活跃 worker 槽位的 token 总额。
    pub worker_budget_tokens: u64,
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
