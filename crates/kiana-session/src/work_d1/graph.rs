//! 计划图验证、保守并行宽度和串行派工安全点。

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use kiana_durable::{
    BoxError, DocDefinition, DocFamilyToken, DocTarget, DocumentSemantics, JsonObject,
    SessionChange, Tx, define_doc_family,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;

use super::types::{
    ArtifactId, AttemptKey, PathScope, PlanRevision, ReservationId, StepId, Topology,
};
use crate::durable_store::DurableSessionStore;
use crate::subagent::work::RunId;
use crate::work_d0::canonical_json_digest;
use crate::work_d0::extensions::{BudgetError, BudgetPurpose, BudgetRequest};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StepBudgetEstimate {
    pub tokens: Option<u64>,
    pub cost_micros: Option<u64>,
    pub wall_clock_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStep {
    pub deps: BTreeSet<StepId>,
    pub external_deps: BTreeSet<ArtifactId>,
    pub produces: BTreeSet<ArtifactId>,
    pub reads: PathScope,
    pub writes: PathScope,
    pub policy_ref: Option<String>,
    pub estimated_cost: Option<StepBudgetEstimate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanGraph {
    pub revision: PlanRevision,
    pub steps: BTreeMap<StepId, PlanStep>,
    /// 由宿主提供已声明并解析的外部工件；计划步骤只能引用本集合中的工件。
    pub resolved_external_deps: BTreeSet<ArtifactId>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GraphValidationError {
    #[error("plan graph must contain at least one step")]
    EmptyGraph,
    #[error("step ID must not be empty")]
    EmptyStepId,
    #[error("step {step:?} depends on unknown step {dependency:?}")]
    DanglingDependency { step: StepId, dependency: StepId },
    #[error("step {0:?} depends on itself")]
    SelfDependency(StepId),
    #[error("dependency cycle blocks steps {0:?}")]
    Cycle(Vec<StepId>),
    #[error("artifact {artifact} has multiple producers: {first:?} and {second:?}")]
    MultipleProducers {
        artifact: ArtifactId,
        first: StepId,
        second: StepId,
    },
    #[error("invalid {access} scope for step {step:?}: {reason}")]
    InvalidPathScope {
        step: StepId,
        access: &'static str,
        reason: String,
    },
    #[error("step {step:?} has an undeclared or unresolved external dependency: {artifact}")]
    UnresolvedExternalDependency { step: StepId, artifact: ArtifactId },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedGraph {
    plan: PlanGraph,
    topological_order: Vec<StepId>,
}

pub fn validate_plan_graph(plan: PlanGraph) -> Result<ValidatedGraph, GraphValidationError> {
    if plan.steps.is_empty() {
        return Err(GraphValidationError::EmptyGraph);
    }
    if plan.steps.keys().any(|step| step.0.trim().is_empty()) {
        return Err(GraphValidationError::EmptyStepId);
    }

    let mut producers = BTreeMap::new();
    let mut in_degree = BTreeMap::new();
    let mut dependents = BTreeMap::<_, Vec<_>>::new();
    let mut ready = BTreeSet::new();
    for (id, step) in &plan.steps {
        for dep in &step.deps {
            if dep == id {
                return Err(GraphValidationError::SelfDependency(id.clone()));
            }
            if !plan.steps.contains_key(dep) {
                return Err(GraphValidationError::DanglingDependency {
                    step: id.clone(),
                    dependency: dep.clone(),
                });
            }
            dependents.entry(dep).or_default().push(id);
        }
        for artifact in &step.external_deps {
            if artifact.as_str().trim().is_empty()
                || !plan.resolved_external_deps.contains(artifact)
            {
                return Err(GraphValidationError::UnresolvedExternalDependency {
                    step: id.clone(),
                    artifact: artifact.clone(),
                });
            }
        }
        for artifact in &step.produces {
            if let Some(first) = producers.insert(artifact, id) {
                return Err(GraphValidationError::MultipleProducers {
                    artifact: artifact.clone(),
                    first: first.clone(),
                    second: id.clone(),
                });
            }
        }
        validate_scope(id, "read", &step.reads)?;
        validate_scope(id, "write", &step.writes)?;
        in_degree.insert(id, step.deps.len());
        if step.deps.is_empty() {
            ready.insert(id);
        }
    }

    let mut topological_order = Vec::with_capacity(plan.steps.len());
    while let Some(id) = ready.pop_first() {
        topological_order.push(id.clone());
        for &dependent in dependents.get(id).into_iter().flatten() {
            let count = in_degree.get_mut(dependent).expect("known dependent step");
            *count -= 1;
            if *count == 0 {
                ready.insert(dependent);
            }
        }
    }
    if topological_order.len() != plan.steps.len() {
        let blocked = in_degree
            .into_iter()
            .filter(|(_, count)| *count > 0)
            .map(|(id, _)| id.clone())
            .collect();
        return Err(GraphValidationError::Cycle(blocked));
    }
    Ok(ValidatedGraph {
        plan,
        topological_order,
    })
}

fn validate_scope(
    step: &StepId,
    access: &'static str,
    scope: &PathScope,
) -> Result<(), GraphValidationError> {
    let invalid = |reason| GraphValidationError::InvalidPathScope {
        step: step.clone(),
        access,
        reason,
    };
    scope.validate().map_err(invalid)?;
    if let PathScope::Paths { entries } = scope {
        for entry in entries {
            let drive_prefix =
                matches!(entry.as_bytes(), [first, b':', ..] if first.is_ascii_alphabetic());
            if drive_prefix || entry.split('/').any(|part| part.is_empty() || part == ".") {
                return Err(invalid(format!("non-canonical relative path `{entry}`")));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatibleWidthReport {
    pub ready_steps: Vec<StepId>,
    /// 按步骤 ID 贪心选出的两两兼容集合；宽度是可实现下界。
    pub compatible_steps: Vec<StepId>,
    pub width: usize,
    pub conflict_pairs: Vec<(StepId, StepId)>,
    /// 冲突对占全部无序就绪步骤对的比例，向上取整为基点。
    pub coupling_bps: u16,
}

impl ValidatedGraph {
    pub fn revision(&self) -> PlanRevision {
        self.plan.revision
    }

    pub fn steps(&self) -> &BTreeMap<StepId, PlanStep> {
        &self.plan.steps
    }

    pub fn topological_order(&self) -> &[StepId] {
        &self.topological_order
    }

    pub fn compatible_ready_width(&self, completed: &BTreeSet<StepId>) -> CompatibleWidthReport {
        let ready: Vec<_> = self
            .steps()
            .iter()
            .filter(|(id, step)| !completed.contains(*id) && step.deps.is_subset(completed))
            .collect();
        let mut selected = vec![false; ready.len()];
        let mut compatible_steps = Vec::new();
        let mut conflict_pairs = Vec::new();
        for (i, (id, step)) in ready.iter().enumerate() {
            let mut compatible = true;
            for (j, (previous_id, previous)) in ready[..i].iter().enumerate() {
                if scopes_conflict(previous, step) {
                    conflict_pairs.push(((*previous_id).clone(), (*id).clone()));
                    compatible &= !selected[j];
                }
            }
            if compatible {
                selected[i] = true;
                compatible_steps.push((*id).clone());
            }
        }
        conflict_pairs.sort_unstable();
        let pairs = (ready.len() as u128) * (ready.len().saturating_sub(1) as u128) / 2;
        let coupling_bps = if pairs == 0 {
            0
        } else {
            ((conflict_pairs.len() as u128) * 10_000).div_ceil(pairs) as u16
        };
        CompatibleWidthReport {
            ready_steps: ready.into_iter().map(|(id, _)| id.clone()).collect(),
            width: compatible_steps.len(),
            compatible_steps,
            conflict_pairs,
            coupling_bps,
        }
    }
}

fn scopes_conflict(left: &PlanStep, right: &PlanStep) -> bool {
    left.reads.is_unknown()
        || left.writes.is_unknown()
        || right.reads.is_unknown()
        || right.writes.is_unknown()
        || left.writes.overlaps(&right.reads)
        || left.writes.overlaps(&right.writes)
        || right.writes.overlaps(&left.reads)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetLimits {
    pub tokens: u64,
    pub cost_micros: u64,
    /// 宿主为同一 Run 提供固定的 Unix 毫秒截止时间。
    pub deadline_at_ms: u64,
    pub max_concurrency: u32,
    pub verification_reserve_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetReservation {
    pub id: ReservationId,
    pub tokens: u64,
    pub cost_micros: u64,
    pub wall_clock_ms: u64,
    pub deadline_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedDispatch {
    pub plan_revision: PlanRevision,
    pub attempt: AttemptKey,
    pub topology: Topology,
    pub effect_key: String,
    pub reservation: BudgetReservation,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SerialDispatchError {
    #[error("attempt must have a non-empty run and effect key and a positive attempt number")]
    InvalidAttempt,
    #[error("step {0:?} is not ready in the validated graph")]
    StepNotReady(StepId),
    #[error("step reservation requires known token, cost, and wall-clock bounds")]
    UnknownBudgetMetrics,
    #[error("serial dispatch concurrency cap reached")]
    ConcurrencyExceeded,
    #[error("attempt has already been persisted")]
    AttemptAlreadyPersisted,
    #[error("budget limits changed for the run")]
    BudgetLimitsChanged,
    #[error("dispatch was cancelled")]
    Cancelled,
    #[error(transparent)]
    Budget(#[from] BudgetError),
    #[error("dispatch persistence failed: {0}")]
    Persistence(String),
}

/// 使用会话事务将预算和派工记录一次提交。所有同槽位、同 Run 的派工共用预算。
pub struct SerialDispatchGate {
    store: DurableSessionStore,
    slot: String,
}

impl SerialDispatchGate {
    pub fn new(root: impl Into<PathBuf>, slot: impl Into<String>) -> Self {
        Self {
            store: DurableSessionStore::new(root),
            slot: slot.into(),
        }
    }

    pub async fn persisted_dispatch(
        &self,
        attempt: &AttemptKey,
    ) -> Result<Option<PersistedDispatch>, SerialDispatchError> {
        let Some(doc) = self
            .store
            .snapshot(&self.slot, &dispatch_target(&attempt.run))
            .await
            .map_err(SerialDispatchError::Persistence)?
        else {
            return Ok(None);
        };
        Ok(decode_dispatches(doc)?
            .attempts
            .into_iter()
            .find(|record| record.attempt == *attempt))
    }

    async fn commit(
        &self,
        change: DispatchChange<'_>,
    ) -> Result<PersistedDispatch, SerialDispatchError> {
        let transaction = DispatchTransaction {
            change,
            rejection: Mutex::new(None),
        };
        let result = self
            .store
            .commit(&self.slot, &transaction)
            .await
            .map_err(|error| {
                transaction
                    .rejection
                    .into_inner()
                    .expect("dispatch rejection lock")
                    .unwrap_or(SerialDispatchError::Persistence(error))
            })?;
        result
            .downcast::<PersistedDispatch>()
            .map(|record| *record)
            .map_err(|_| {
                SerialDispatchError::Persistence("invalid dispatch transaction result".into())
            })
    }
}

pub struct SerialStep<'a> {
    pub graph: &'a ValidatedGraph,
    pub completed: &'a BTreeSet<StepId>,
    pub attempt: &'a AttemptKey,
    pub effect_key: &'a str,
    pub limits: BudgetLimits,
}

/// 只有安全点提交成功后才轮询执行器。执行器须在发起资源消耗前按上界扣款，
/// 并将截止时间和取消信号传给子操作。中途丢弃驱动 future 时保留活跃预留供宿主对账。
pub async fn execute_serial_step<T>(
    gate: &SerialDispatchGate,
    step: SerialStep<'_>,
    cancellation: &CancellationToken,
    execute: impl AsyncFnOnce(&mut ExecutionBudget<'_>) -> Result<T, SerialDispatchError>,
) -> Result<T, SerialDispatchError> {
    if cancellation.is_cancelled() {
        return Err(SerialDispatchError::Cancelled);
    }
    if step.attempt.run.0.trim().is_empty()
        || step.attempt.attempt.0 == 0
        || step.effect_key.trim().is_empty()
    {
        return Err(SerialDispatchError::InvalidAttempt);
    }
    let id = &step.attempt.step;
    let plan_step = step
        .graph
        .steps()
        .get(id)
        .filter(|plan_step| {
            !step.completed.contains(id) && plan_step.deps.is_subset(step.completed)
        })
        .ok_or_else(|| SerialDispatchError::StepNotReady(id.clone()))?;
    let Some(StepBudgetEstimate {
        tokens: Some(tokens),
        cost_micros: Some(cost_micros),
        wall_clock_ms: Some(wall_clock_ms),
    }) = plan_step.estimated_cost
    else {
        return Err(SerialDispatchError::UnknownBudgetMetrics);
    };
    let record = gate
        .commit(DispatchChange::Reserve {
            step,
            budget: BudgetRequest {
                tokens,
                cost_micros,
                wall_clock_ms,
                purpose: BudgetPurpose::Execution,
            },
        })
        .await?;
    let result = run_reserved_step(&record, cancellation, execute).await;
    gate.commit(DispatchChange::Finish(&record.attempt)).await?;
    result
}

pub struct ExecutionBudget<'a> {
    record: &'a PersistedDispatch,
    deadline: Instant,
    cancellation: &'a CancellationToken,
    remaining_tokens: u64,
    remaining_cost_micros: u64,
}

impl ExecutionBudget<'_> {
    pub fn dispatch(&self) -> &PersistedDispatch {
        self.record
    }

    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    pub fn cancellation(&self) -> &CancellationToken {
        self.cancellation
    }

    /// 消耗前按上界扣款。任一维度不足时整笔拒绝。
    pub fn charge(&mut self, tokens: u64, cost_micros: u64) -> Result<(), SerialDispatchError> {
        self.check_active()?;
        let remaining_tokens = self
            .remaining_tokens
            .checked_sub(tokens)
            .ok_or(BudgetError::InsufficientTokens)?;
        let remaining_cost_micros = self
            .remaining_cost_micros
            .checked_sub(cost_micros)
            .ok_or(BudgetError::InsufficientCost)?;
        self.remaining_tokens = remaining_tokens;
        self.remaining_cost_micros = remaining_cost_micros;
        Ok(())
    }

    fn check_active(&self) -> Result<(), SerialDispatchError> {
        if self.cancellation.is_cancelled() {
            return Err(SerialDispatchError::Cancelled);
        }
        if Instant::now() >= self.deadline || now_ms()? >= self.record.reservation.deadline_at_ms {
            return Err(BudgetError::DeadlineExceeded.into());
        }
        Ok(())
    }
}

async fn run_reserved_step<T>(
    record: &PersistedDispatch,
    cancellation: &CancellationToken,
    execute: impl AsyncFnOnce(&mut ExecutionBudget<'_>) -> Result<T, SerialDispatchError>,
) -> Result<T, SerialDispatchError> {
    let start = Instant::now();
    let reservation = &record.reservation;
    let remaining_ms = reservation.deadline_at_ms.saturating_sub(now_ms()?);
    let deadline = start
        .checked_add(Duration::from_millis(
            remaining_ms.min(reservation.wall_clock_ms),
        ))
        .ok_or(BudgetError::DeadlineExceeded)?;
    let cancellation = cancellation.child_token();
    let _cancel_on_drop = cancellation.clone().drop_guard();
    let mut budget = ExecutionBudget {
        record,
        deadline,
        cancellation: &cancellation,
        remaining_tokens: reservation.tokens,
        remaining_cost_micros: reservation.cost_micros,
    };
    tokio::select! {
        biased;
        _ = cancellation.cancelled() => Err(SerialDispatchError::Cancelled),
        _ = sleep_until(deadline) => Err(BudgetError::DeadlineExceeded.into()),
        result = async {
            budget.check_active()?;
            let result = execute(&mut budget).await;
            budget.check_active()?;
            result
        } => result,
    }
}

// 规范 JSON 采用 JS 数值语义，持久化字段必须能精确往返。
const MAX_SAFE_JSON_INTEGER: u64 = (1 << 53) - 1;

fn now_ms() -> Result<u64, BudgetError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| BudgetError::InvalidRequest)?;
    u64::try_from(elapsed.as_millis()).map_err(|_| BudgetError::InvalidRequest)
}

static DISPATCH_DOC: LazyLock<DocFamilyToken> = LazyLock::new(|| {
    define_doc_family(DocDefinition::family(
        "kiana.work_serial_dispatch",
        1,
        DocumentSemantics::SESSION,
    ))
});

fn dispatch_target(run: &RunId) -> DocTarget {
    DocTarget::session_family(&DISPATCH_DOC, &run.0, Value::Null)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunDispatches {
    limits: BudgetLimits,
    attempts: Vec<PersistedDispatch>,
}

fn decode_dispatches(doc: JsonObject) -> Result<RunDispatches, SerialDispatchError> {
    serde_json::from_value(Value::from_iter(doc))
        .map_err(|error| SerialDispatchError::Persistence(error.to_string()))
}

enum DispatchChange<'a> {
    Reserve {
        step: SerialStep<'a>,
        budget: BudgetRequest,
    },
    Finish(&'a AttemptKey),
}

struct DispatchTransaction<'a> {
    change: DispatchChange<'a>,
    rejection: Mutex<Option<SerialDispatchError>>,
}

#[async_trait]
impl SessionChange for DispatchTransaction<'_> {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn Any + Send>, BoxError> {
        let attempt = match &self.change {
            DispatchChange::Reserve { step, .. } => step.attempt,
            DispatchChange::Finish(attempt) => attempt,
        };
        let mut doc = tx.doc(&dispatch_target(&attempt.run)).await?;
        let (next, record) = match self.change.apply(doc.value().clone()) {
            Ok(result) => result,
            Err(error) => {
                let message = std::io::Error::other(error.to_string());
                *self.rejection.lock().expect("dispatch rejection lock") = Some(error);
                return Err(Box::new(message));
            }
        };
        *doc.value_mut() = next;
        Ok(Box::new(record))
    }
}

impl DispatchChange<'_> {
    fn apply(
        &self,
        doc: JsonObject,
    ) -> Result<(JsonObject, PersistedDispatch), SerialDispatchError> {
        let mut state = match self {
            Self::Reserve { step, .. } if doc.is_empty() => RunDispatches {
                limits: step.limits,
                attempts: Vec::new(),
            },
            _ => decode_dispatches(doc)?,
        };
        let record = match self {
            Self::Reserve { step, budget } => {
                let record = state.reserve(step, *budget)?;
                state.attempts.push(record.clone());
                record
            }
            Self::Finish(attempt) => {
                let record = state
                    .attempts
                    .iter_mut()
                    .find(|record| record.attempt == **attempt && record.active)
                    .ok_or_else(|| {
                        SerialDispatchError::Persistence("active attempt missing".into())
                    })?;
                record.active = false;
                record.clone()
            }
        };
        // durable 存储通过 kiana-json 编码事务，此处只构造 JSON 值。
        let Value::Object(next) = serde_json::to_value(state)
            .map_err(|error| SerialDispatchError::Persistence(error.to_string()))?
        else {
            return Err(SerialDispatchError::Persistence(
                "invalid dispatch document".into(),
            ));
        };
        Ok((next.into_iter().collect(), record))
    }
}

impl RunDispatches {
    fn reserve(
        &self,
        step: &SerialStep<'_>,
        budget: BudgetRequest,
    ) -> Result<PersistedDispatch, SerialDispatchError> {
        let limits = self.limits;
        if step.limits != limits {
            return Err(SerialDispatchError::BudgetLimitsChanged);
        }
        if [
            limits.tokens,
            limits.cost_micros,
            limits.deadline_at_ms,
            step.graph.revision().0,
            step.attempt.generation.0,
        ]
        .into_iter()
        .any(|value| value > MAX_SAFE_JSON_INTEGER)
        {
            return Err(BudgetError::InvalidRequest.into());
        }
        let now = now_ms()?;
        let deadline_at_ms = now
            .checked_add(budget.wall_clock_ms)
            .filter(|deadline| *deadline > now && *deadline <= limits.deadline_at_ms)
            .ok_or(BudgetError::DeadlineExceeded)?;

        let mut remaining_tokens = limits.tokens;
        let mut remaining_cost = limits.cost_micros;
        let mut active = false;
        for record in &self.attempts {
            if record.attempt == *step.attempt {
                return Err(SerialDispatchError::AttemptAlreadyPersisted);
            }
            active |= record.active;
            // 串行阶段对每次已持久化尝试按预留上界扣款，避免失败或重启后少计。
            remaining_tokens = remaining_tokens
                .checked_sub(record.reservation.tokens)
                .ok_or(BudgetError::InsufficientTokens)?;
            remaining_cost = remaining_cost
                .checked_sub(record.reservation.cost_micros)
                .ok_or(BudgetError::InsufficientCost)?;
        }
        if active || limits.max_concurrency == 0 {
            return Err(SerialDispatchError::ConcurrencyExceeded);
        }
        let after_reservation = remaining_tokens
            .checked_sub(budget.tokens)
            .ok_or(BudgetError::InsufficientTokens)?;
        if after_reservation < limits.verification_reserve_tokens {
            return Err(BudgetError::VerificationReserveProtected.into());
        }
        if budget.cost_micros > remaining_cost {
            return Err(BudgetError::InsufficientCost.into());
        }

        let attempt_json = serde_json::to_value(step.attempt)
            .map_err(|error| SerialDispatchError::Persistence(error.to_string()))?;
        Ok(PersistedDispatch {
            plan_revision: step.graph.revision(),
            attempt: step.attempt.clone(),
            topology: Topology::SingleAgent,
            effect_key: step.effect_key.to_owned(),
            reservation: BudgetReservation {
                id: ReservationId(canonical_json_digest(&attempt_json).0),
                tokens: budget.tokens,
                cost_micros: budget.cost_micros,
                wall_clock_ms: budget.wall_clock_ms,
                deadline_at_ms,
            },
            active: true,
        })
    }
}
