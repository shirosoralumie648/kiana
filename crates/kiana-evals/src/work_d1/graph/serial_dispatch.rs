//! Durable dispatch reservations and enforcement of execution budgets.

use std::any::Any;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use kiana_core::storage::{
    BoxError, DocDefinition, DocFamilyToken, DocTarget, DocumentSemantics, JsonObject,
    SessionChange, Tx, define_doc_family,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;

use super::{StepBudgetEstimate, ValidatedGraph};
use crate::work_d1::types::{AttemptKey, PlanRevision, ReservationId, StepId, Topology};
use kiana_session::subagent::work::RunId;
use kiana_session::work_d0::canonical_json_digest;
use kiana_session::work_d0::extensions::{BudgetError, BudgetPurpose, BudgetRequest};
use kiana_session::work_d0::session_documents::DurableSessionDocuments;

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
    store: DurableSessionDocuments,
}

impl SerialDispatchGate {
    pub fn new(root: impl Into<PathBuf>, slot: impl Into<String>) -> Self {
        Self {
            store: DurableSessionDocuments::new(root, slot),
        }
    }

    pub async fn persisted_dispatch(
        &self,
        attempt: &AttemptKey,
    ) -> Result<Option<PersistedDispatch>, SerialDispatchError> {
        let Some(doc) = self
            .store
            .snapshot(&dispatch_target(&attempt.run))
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
        let result = self.store.commit(&transaction).await.map_err(|error| {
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
