//! 根据验图摘要、预算快照和已验证校准档位提出执行拓扑。
//! 宿主在提交边界复核当前计划、权限和预算，再持久化拓扑与预留。
//! O1/O0m 预注册以同一份约束配对，使用规范 JSON 摘要冻结实验输入。

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::work_d0::extensions::{
    RoutingPolicy, RoutingView, Topology as ExtensionTopology, TopologyProposal,
};
use crate::work_d0::{Digest, WorkUid, canonical_json_digest};

use super::types::{CalibrationId, PlanRevision, Topology, WorkerSlots};

/// 权威计划图通过验证后的路由输入。兼容宽度只计就绪且互不冲突的步骤。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphRoutingSummary {
    pub plan_revision: PlanRevision,
    pub ready_steps: usize,
    pub compatible_width: usize,
    pub coupling_bps: u32,
    pub serial_critical_path_ms: Option<u64>,
    /// 以最多两个 worker 估计的关键路径，校准开销单独计入。
    pub parallel_critical_path_ms: Option<u64>,
    pub has_unknown_path_scope: bool,
}

/// 宿主的只读预算快照。金额采用百万分之一计价单位，时长采用毫秒。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetQuote {
    pub remaining_tokens: u64,
    pub remaining_cost_micros: u64,
    pub remaining_wall_clock_ms: u64,
    pub verification_reserve_tokens: u64,
    pub estimated_pm_overhead_tokens: u64,
    pub estimated_worker_slot_tokens: u64,
    pub estimated_overhead_ms: u64,
    pub permissions_allow_delegation: bool,
}

/// 冻结的并行校准档位。各项开销均以毫秒计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Calibration {
    pub id: CalibrationId,
    pub max_coupling_bps: u32,
    pub min_net_gain_ms: u64,
    pub coordination_ms: u64,
    pub isolation_ms: u64,
    pub merge_ms: u64,
    pub wait_ms: u64,
    pub shared_acceptance_ms: u64,
    pub verified: bool,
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

impl RoutingDecision {
    fn serial(reason: DegradationReason, net_gain_ms: Option<i64>) -> Self {
        Self {
            topology: Topology::SingleAgent,
            reason,
            net_gain_ms,
            pm_budget_tokens: 0,
            worker_budget_tokens: 0,
        }
    }
}

/// 按固定顺序检查并行门禁，返回首个失败原因。新 Work 默认使用串行拓扑。
pub fn choose_topology(
    summary: &GraphRoutingSummary,
    quote: &BudgetQuote,
    calibration: Option<&Calibration>,
) -> RoutingDecision {
    use DegradationReason::*;

    let degrade = |reason| RoutingDecision::serial(reason, None);

    let Some(calibration) = calibration.filter(|calibration| calibration.verified) else {
        return degrade(MissingOrUnverifiedCalibration);
    };
    if !quote.permissions_allow_delegation {
        return degrade(PermissionsDenied);
    }
    if summary.has_unknown_path_scope {
        return degrade(UnknownPathScope);
    }
    let width = summary.compatible_width.min(summary.ready_steps);
    if width < 2 {
        return degrade(InsufficientCompatibleWidth);
    }
    if summary.coupling_bps > calibration.max_coupling_bps {
        return degrade(CouplingAboveThreshold);
    }
    let (Some(serial_ms), Some(parallel_ms)) = (
        summary.serial_critical_path_ms,
        summary.parallel_critical_path_ms,
    ) else {
        return degrade(UnknownEstimate);
    };

    // 扩宽运算避免多个毫秒估计相加后溢出，或无符号值转型后变号。
    let overhead_ms = i128::from(calibration.coordination_ms)
        + i128::from(calibration.isolation_ms)
        + i128::from(calibration.merge_ms)
        + i128::from(calibration.wait_ms)
        + i128::from(calibration.shared_acceptance_ms)
        + i128::from(quote.estimated_overhead_ms);
    let parallel_total_ms = i128::from(parallel_ms) + overhead_ms;
    let net_gain = i128::from(serial_ms) - parallel_total_ms;
    let net_gain_ms = i64::try_from(net_gain).ok();
    let degrade = |reason| RoutingDecision::serial(reason, net_gain_ms);
    if net_gain <= 0 || net_gain < i128::from(calibration.min_net_gain_ms) {
        return degrade(NonPositiveNetGain);
    }
    if net_gain_ms.is_none() {
        return degrade(UnknownEstimate);
    }

    // PM 单独计费，槽位只用于 worker。扩宽 token 算术以便安全比较总额。
    let slots = WorkerSlots::clamped(width);
    let pm_tokens = quote.estimated_pm_overhead_tokens;
    let worker_tokens = u128::from(quote.estimated_worker_slot_tokens) * u128::from(slots.get());
    let total_tokens = u128::from(pm_tokens) + worker_tokens;
    // 快照仅含金额余额，实际计价与预留由宿主在提交时复核。
    if total_tokens >= u128::from(quote.remaining_tokens)
        || quote.remaining_cost_micros == 0
        || parallel_total_ms > i128::from(quote.remaining_wall_clock_ms)
    {
        return degrade(InsufficientBudget);
    }
    let spendable_tokens = quote
        .remaining_tokens
        .saturating_sub(quote.verification_reserve_tokens);
    if total_tokens >= u128::from(spendable_tokens) {
        return degrade(VerificationReserveProtected);
    }

    RoutingDecision {
        topology: Topology::PmWorkers {
            slots,
            calibration: calibration.id.clone(),
        },
        reason: DefaultSerial,
        net_gain_ms,
        pm_budget_tokens: pm_tokens,
        worker_budget_tokens: worker_tokens as u64,
    }
}

/// 将同一 Work 的图、校准与预算快照提供给 D0 路由扩展接口。
/// D0 视图缺少计划修订与完整预算，宿主须以当前快照复核提案并提交预留。
pub struct DynamicRoutingPolicy<'a> {
    work: &'a WorkUid,
    summary: &'a GraphRoutingSummary,
    quote: &'a BudgetQuote,
    calibration: Option<&'a Calibration>,
}

impl<'a> DynamicRoutingPolicy<'a> {
    pub fn new(
        work: &'a WorkUid,
        summary: &'a GraphRoutingSummary,
        quote: &'a BudgetQuote,
        calibration: Option<&'a Calibration>,
    ) -> Self {
        Self {
            work,
            summary,
            quote,
            calibration,
        }
    }
}

impl RoutingPolicy for DynamicRoutingPolicy<'_> {
    fn propose(&self, view: RoutingView<'_>) -> TopologyProposal {
        // 视图对应不同的 Work 或图摘要时，原快照中的估计已无法用于本次提案。
        if view.work != self.work
            || view.ready_steps != self.summary.ready_steps
            || view.compatible_width != self.summary.compatible_width
            || view.estimated_coupling_bps != self.summary.coupling_bps
        {
            return TopologyProposal {
                topology: ExtensionTopology::SingleAgent,
                rationale: DegradationReason::UnknownEstimate.as_str().into(),
            };
        }
        let quote = BudgetQuote {
            remaining_tokens: self
                .quote
                .remaining_tokens
                .min(view.budget_remaining_tokens),
            ..*self.quote
        };
        let decision = choose_topology(self.summary, &quote, self.calibration);
        match decision.topology {
            Topology::SingleAgent => TopologyProposal {
                topology: ExtensionTopology::SingleAgent,
                rationale: decision.reason.as_str().into(),
            },
            Topology::PmWorkers { slots, calibration } => TopologyProposal {
                topology: ExtensionTopology::PmWorkers {
                    requested_slots: slots.get(),
                    reason: "positive_calibrated_net_gain".into(),
                },
                rationale: format!("verified calibration {}", calibration.as_str()),
            },
        }
    }
}

/// 私有评测语料中的不透明任务标识。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PrivateTaskId(pub String);

/// 两个实验臂共享的单次运行预算，包含协调、执行与独立验收。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvalBudget {
    #[serde(with = "decimal_u64")]
    pub tokens: u64,
    #[serde(with = "decimal_u64")]
    pub cost_micros: u64,
    #[serde(with = "decimal_u64")]
    pub wall_clock_ms: u64,
    #[serde(with = "decimal_u64")]
    pub verification_reserve_tokens: u64,
}

/// 使用同一份约束配对 O1 与 O0m 的运行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvalConstraints {
    pub budget: EvalBudget,
    /// 绑定版本的独立验收器标识。
    pub verifier_id: String,
    /// 绑定物理端点、模型、思考配置和计价的标识。
    pub endpoint_id: String,
}

/// O1 对照运行的回退率上限与净收益下限。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvalThresholds {
    pub max_fallback_bps: u32,
    #[serde(with = "decimal_u64")]
    pub min_net_gain_ms: u64,
}

/// O1（并行派工）与 O0m（串行基线）的冻结输入。
/// 任务顺序参与摘要。加载归档后应重新校验并核对登记摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreregisteredEvalSpec {
    tasks: Vec<PrivateTaskId>,
    k: u8,
    shared: EvalConstraints,
    o1: Topology,
    o0m: Topology,
    thresholds: EvalThresholds,
}

impl PreregisteredEvalSpec {
    pub fn new(
        tasks: Vec<PrivateTaskId>,
        k: u8,
        shared: EvalConstraints,
        o1: Topology,
        o0m: Topology,
        thresholds: EvalThresholds,
    ) -> Result<Self, String> {
        let spec = Self {
            tasks,
            k,
            shared,
            o1,
            o0m,
            thresholds,
        };
        spec.validate()?;
        Ok(spec)
    }

    pub fn tasks(&self) -> &[PrivateTaskId] {
        &self.tasks
    }

    pub fn k(&self) -> u8 {
        self.k
    }

    pub fn shared(&self) -> &EvalConstraints {
        &self.shared
    }

    pub fn o1(&self) -> &Topology {
        &self.o1
    }

    pub fn o0m(&self) -> &Topology {
        &self.o0m
    }

    pub fn thresholds(&self) -> &EvalThresholds {
        &self.thresholds
    }

    /// 校验任务集合、实验臂、共享资源上限和冻结门槛。
    pub fn validate(&self) -> Result<(), String> {
        if !(20..=30).contains(&self.tasks.len()) {
            return Err("preregistration requires 20 to 30 private tasks".into());
        }
        if self.k != 3 {
            return Err("preregistration requires k = 3".into());
        }
        let mut task_ids = BTreeSet::new();
        for PrivateTaskId(id) in &self.tasks {
            if id.is_empty() || id.trim() != id {
                return Err(
                    "private task IDs must be non-empty without surrounding whitespace".into(),
                );
            }
            if !task_ids.insert(id.as_str()) {
                return Err("private task IDs must be unique".into());
            }
        }
        let Topology::PmWorkers { slots, calibration } = &self.o1 else {
            return Err("O1 must use PmWorkers".into());
        };
        WorkerSlots::new(slots.get())?;
        CalibrationId::new(calibration.as_str())?;
        if self.o0m != Topology::SingleAgent {
            return Err("O0m must use SingleAgent".into());
        }
        if self.shared.verifier_id.trim().is_empty() || self.shared.endpoint_id.trim().is_empty() {
            return Err("the shared verifier and endpoint IDs must be non-empty".into());
        }
        let budget = &self.shared.budget;
        if budget.tokens <= budget.verification_reserve_tokens || budget.wall_clock_ms == 0 {
            return Err("the shared budget must leave execution tokens and wall-clock time".into());
        }
        if self.thresholds.max_fallback_bps > 10_000 || self.thresholds.min_net_gain_ms == 0 {
            return Err(
                "fallback must be within 0..=10000 bps and minimum net gain must be positive"
                    .into(),
            );
        }
        Ok(())
    }

    /// 仅为有效输入计算规范 JSON 的 SHA-256 摘要。
    pub fn digest(&self) -> Result<Digest, String> {
        self.validate()?;
        let value = serde_json::to_value(self).map_err(|error| error.to_string())?;
        Ok(canonical_json_digest(&value))
    }
}

// 以十进制字符串写入宽整数，保留 JavaScript JSON 数字无法精确表示的预算和阈值。
mod decimal_u64 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}
