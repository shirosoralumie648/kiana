//! WP-D0 扩展从宿主取得只读快照，返回投影或提案。宿主持有账本写入权，负责校验并提交提案。
//! 需要编码时，先将这些类型映射为 JSON 值，再使用 [`super::types::canonical_json_string`]。

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::types::{
    CommitReceipt, Digest, IntentRevision, JournalSeq, ObservationId, WorkRevision, WorkUid,
};

/// 将指定修订上的观测编译成上下文投影。
pub trait ContextCompiler {
    /// 在编译过程中检查取消令牌。取消时返回 [`CompileError::Cancelled`]，丢弃部分结果。
    fn compile(
        &self,
        input: CompileInput<'_>,
        cancel: &CancellationToken,
    ) -> Result<CompiledContext, CompileError>;
}

/// 宿主冻结的编译输入，观测身份归属于同一 Work。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompileInput<'a> {
    pub work: &'a WorkUid,
    pub intent_revision: IntentRevision,
    pub work_revision: WorkRevision,
    pub observation_ids: &'a [ObservationId],
    pub token_budget: u64,
}

/// 确定性编译结果。两组观测身份以稳定 ID 排序，摘要绑定修订及投影内容。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompiledContext {
    pub work: WorkUid,
    pub intent_revision: IntentRevision,
    pub work_revision: WorkRevision,
    pub included: Vec<ObservationId>,
    pub excluded: Vec<ObservationId>,
    pub digest: Digest,
}

/// 编译取消、预算超限或输入无效。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompileError {
    #[error("context compilation was cancelled")]
    Cancelled,
    #[error("context requires {required} tokens, exceeding the limit of {limit}")]
    BudgetExceeded { required: u64, limit: u64 },
    #[error("invalid context input: {0}")]
    InvalidInput(String),
}

/// 根据就绪步骤、兼容宽度与预算提出拓扑。
pub trait RoutingPolicy {
    /// 返回供宿主决策的拓扑建议。派工由宿主执行。
    fn propose(&self, view: RoutingView<'_>) -> TopologyProposal;
}

/// 路由快照，耦合度以基点计（万分之一）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingView<'a> {
    pub work: &'a WorkUid,
    pub ready_steps: usize,
    pub compatible_width: usize,
    pub estimated_coupling_bps: u32,
    pub budget_remaining_tokens: u64,
}

/// 拓扑建议及策略给出的总体依据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TopologyProposal {
    #[serde(flatten)]
    pub topology: Topology,
    pub rationale: String,
}

/// 单代理或由项目经理协调多个工作代理的拓扑。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Topology {
    SingleAgent,
    PmWorkers { requested_slots: u8, reason: String },
}

/// 从已提交的事件提取故障信号。
pub trait FailureProbe {
    /// 只读取日志事件并返回信号，宿主决定是否采取后续动作。
    fn inspect(&self, event: &CommittedWorkEvent) -> Vec<FailureSignal>;
}

/// Work 内稳定的步骤身份。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StepId(pub String);

/// 宿主从已提交日志条目投影出的不可变事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommittedWorkEvent {
    work: WorkUid,
    revision: WorkRevision,
    journal_seq: JournalSeq,
    kind: String,
    step_id: Option<StepId>,
    detail: String,
}

impl CommittedWorkEvent {
    /// 在提交成功或重放已确认日志后构造。事件类型、步骤和详情须来自收据对应的同一条目。
    pub fn from_receipt(
        receipt: &CommitReceipt,
        kind: String,
        step_id: Option<StepId>,
        detail: String,
    ) -> Self {
        Self {
            work: receipt.work_uid.clone(),
            revision: receipt.revision,
            journal_seq: receipt.journal_seq,
            kind,
            step_id,
            detail,
        }
    }

    pub fn work(&self) -> &WorkUid {
        &self.work
    }

    pub fn revision(&self) -> WorkRevision {
        self.revision
    }

    pub fn journal_seq(&self) -> JournalSeq {
        self.journal_seq
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn step_id(&self) -> Option<&StepId> {
        self.step_id.as_ref()
    }

    pub fn detail(&self) -> &str {
        &self.detail
    }
}

/// 故障信号的严重程度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FailureSeverity {
    Warning,
    Error,
}

/// 可供宿主去重和追溯的故障信号。同一事件重放时触发键保持稳定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailureSignal {
    pub code: String,
    pub severity: FailureSeverity,
    pub trigger_key: Digest,
    pub evidence_seq: JournalSeq,
    pub summary: String,
}

/// 根据宿主提供的预算快照报价。
pub trait BudgetGovernor {
    /// 返回候选预留，宿主须在提交边界重新校验修订、有效期和预算。
    fn quote(
        &self,
        view: BudgetView<'_>,
        ask: BudgetRequest,
    ) -> Result<ReservationProposal, BudgetError>;
}

/// 指定修订上的只读预算快照。金额以百万分之一计价单位为单位，时间以毫秒计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetView<'a> {
    pub work: &'a WorkUid,
    pub revision: WorkRevision,
    pub now_ms: u64,
    pub remaining_tokens: u64,
    pub remaining_cost_micros: u64,
    pub remaining_wall_clock_ms: u64,
    /// 剩余 token 中为验证保留的份额。
    pub verification_reserve_tokens: u64,
}

/// 由宿主确定的预算用途。验证用途可以使用验证保留份额。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BudgetPurpose {
    Execution,
    Verification,
}

/// 请求的 token、金额、时长与用途，计量单位同 [`BudgetView`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetRequest {
    pub tokens: u64,
    pub cost_micros: u64,
    pub wall_clock_ms: u64,
    pub purpose: BudgetPurpose,
}

/// 绑定 Work、修订和有效期的候选预留。宿主提交后预留才生效。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReservationProposal {
    pub proposal_id: Digest,
    pub work: WorkUid,
    pub expected_revision: WorkRevision,
    pub approved_tokens: u64,
    pub approved_cost_micros: u64,
    pub approved_wall_clock_ms: u64,
    pub purpose: BudgetPurpose,
    /// 与快照 `now_ms` 使用同一时基，到达此时刻即过期。
    pub expires_at_ms: u64,
}

/// 报价被拒绝的原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BudgetError {
    #[error("insufficient tokens")]
    InsufficientTokens,
    #[error("insufficient cost budget")]
    InsufficientCost,
    #[error("budget deadline exceeded")]
    DeadlineExceeded,
    #[error("request would consume the verification reserve")]
    VerificationReserveProtected,
    #[error("invalid budget request")]
    InvalidRequest,
}
