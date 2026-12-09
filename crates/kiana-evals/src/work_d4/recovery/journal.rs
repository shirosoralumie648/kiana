//! Rebuilds the committed recovery journal and validates its effect transitions.

use std::collections::{BTreeMap, BTreeSet};

use kiana_session::subagent::work::RunId;
use kiana_session::work_d0::ledger::{
    JournalReplayCursor, LedgerChange, LedgerEvent, LedgerRequest, LedgerSnapshot,
    RunTerminalOutcome,
};
use kiana_session::work_d0::{CommitError, Digest, WorkRevision, WorkUid, canonical_json_string};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::RecoveryError;
use crate::work_d1::AttemptKey;
use crate::work_d4::{ApprovalId, DecisionSeq};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum EffectReconciliationClass {
    /// 目标端用稳定键的摘要查询效果，并用同一摘要去重重放。
    ReplayableIdempotent {
        effect_key: String,
    },
    /// 补偿 ID 的摘要引用宿主注册的处理器。
    Compensatable {
        compensation_id: String,
    },
    RequiresUserAdjudication,
}

impl EffectReconciliationClass {
    pub(super) fn for_journal(self) -> Result<Self, RecoveryError> {
        let digest = |key: String| {
            if key.trim().is_empty() {
                return Err(RecoveryError::InvalidEffectKey);
            }
            Ok(Digest::from_bytes(key.as_bytes()).0)
        };
        Ok(match self {
            Self::ReplayableIdempotent { effect_key } => Self::ReplayableIdempotent {
                effect_key: digest(effect_key)?,
            },
            Self::Compensatable { compensation_id } => Self::Compensatable {
                compensation_id: digest(compensation_id)?,
            },
            Self::RequiresUserAdjudication => Self::RequiresUserAdjudication,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectState {
    Admitted,
    InFlightUnknown,
    Committed,
    Compensated,
    PendingUserDecision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectJournalEntry {
    pub effect_key: String,
    pub work: WorkUid,
    pub run: RunId,
    pub attempt: AttemptKey,
    /// 只保存令牌 ID 的摘要，无法用于消费令牌。
    #[serde(rename = "tokenIdDigest")]
    pub token_id: Digest,
    pub binding_digest: Digest,
    pub state: EffectState,
    pub class: EffectReconciliationClass,
    /// 已持久化的派发次数。进程可能在记录派发后、调用效果前退出。
    pub execution_count: u64,
}

impl EffectJournalEntry {
    pub(super) fn wire(&self) -> Value {
        let mut value = json!(self);
        // 规范 JSON 采用 JS 数值语义，完整的 u64 用十进制文本保存。
        value["attempt"]["generation"] = json!(self.attempt.generation.0.to_string());
        value["executionCount"] = json!(self.execution_count.to_string());
        value
    }

    fn from_wire(mut value: Value) -> Result<Self, CommitError> {
        for number in ["/attempt/generation", "/executionCount"] {
            let field = value.pointer_mut(number).ok_or_else(invalid_journal)?;
            let number = field
                .as_str()
                .and_then(|number| number.parse::<u64>().ok())
                .ok_or_else(invalid_journal)?;
            *field = json!(number);
        }
        serde_json::from_value(value).map_err(|_| invalid_journal())
    }
}

/// 从 D0 已提交事件重建的副作用记录。索引遍历顺序固定。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EffectJournal {
    pub(super) entries: BTreeMap<String, EffectJournalEntry>,
}

impl EffectJournal {
    pub fn from_snapshot(snapshot: &LedgerSnapshot) -> Result<Self, CommitError> {
        Ok(RecoveryProjection::read(snapshot)?.journal)
    }

    pub fn get(&self, effect_key: &str) -> Option<&EffectJournalEntry> {
        self.entries.get(effect_key)
    }

    pub fn canonical_json(&self) -> String {
        let entries = self
            .entries
            .values()
            .map(EffectJournalEntry::wire)
            .collect();
        canonical_json_string(&Value::Array(entries))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetEffectState {
    Applied,
    Absent,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectOutcome {
    Applied,
    Unknown,
}

/// 查询必须为只读。Absent 表示目标确认该键的效果不存在，重放须按该键去重。
pub trait EffectReconciler {
    fn probe(&mut self, effect_key: &str) -> TargetEffectState;
    fn replay(&mut self, effect_key: &str) -> EffectOutcome;
}

pub(super) struct WorkFence {
    pub(super) request: LedgerRequest,
    pub(super) approval_revision: Option<WorkRevision>,
}

#[derive(Default)]
pub(super) struct RecoveryProjection {
    pub(super) journal: EffectJournal,
    pub(super) pending: BTreeMap<ApprovalId, (WorkUid, DecisionSeq)>,
    pub(super) fences: BTreeMap<WorkUid, WorkFence>,
    pub(super) interrupted: BTreeSet<(WorkUid, RunId)>,
}

impl RecoveryProjection {
    pub(super) fn read(snapshot: &LedgerSnapshot) -> Result<Self, CommitError> {
        let mut projection = Self::default();
        snapshot.replay(&mut JournalReplayCursor::default(), |entry| {
            let LedgerEvent::Change { change } = &entry.event else {
                return Ok(());
            };
            if let LedgerChange::FinishTopLevelRun { request, terminal } = change
                && terminal.outcome == RunTerminalOutcome::Cancelled
            {
                projection
                    .interrupted
                    .insert((request.work_uid.clone(), terminal.run_id.clone()));
            }
            let LedgerChange::RecordAuditEvent { request, event } = change else {
                return Ok(());
            };
            let Ok(event) = kiana_json::parse(event) else {
                return Ok(());
            };
            let work = &request.work_uid;
            match event["kind"].as_str() {
                Some("work_d4.approval_requested") => {
                    let (id, seq) = approval_event(&event)?;
                    if projection.pending.insert(id, (work.clone(), seq)).is_some() {
                        return Err(invalid_journal());
                    }
                }
                Some("work_d4.approval_decided") => {
                    let (id, seq) = approval_event(&event)?;
                    match projection.pending.remove(&id) {
                        Some((pending_work, prior_seq))
                            if pending_work == *work && prior_seq.next() == Some(seq) => {}
                        _ => return Err(invalid_journal()),
                    }
                }
                Some("work_d4.run_interrupted") => {
                    let run = event["run"].as_str().ok_or_else(invalid_journal)?;
                    projection
                        .interrupted
                        .insert((work.clone(), RunId::new(run)));
                }
                Some("work_d4.approval_consumed") if event.get("effect").is_some() => {
                    let effect = EffectJournalEntry::from_wire(event["effect"].clone())?;
                    if effect.work != *work
                        || effect.attempt.run != effect.run
                        || event["effectKey"].as_str() != Some(effect.effect_key.as_str())
                        || event["bindingDigest"].as_str() != Some(effect.binding_digest.as_str())
                        || effect.state != EffectState::Admitted
                        || effect.execution_count != 0
                        || projection.journal.entries.contains_key(&effect.effect_key)
                    {
                        return Err(invalid_journal());
                    }
                    projection
                        .journal
                        .entries
                        .insert(effect.effect_key.clone(), effect);
                }
                Some("work_d4.effect_reconciliation") => {
                    let effect = EffectJournalEntry::from_wire(event["effect"].clone())?;
                    let prior = projection.journal.get(&effect.effect_key);
                    if effect.work != *work
                        || !prior.is_some_and(|prior| valid_transition(prior, &effect))
                    {
                        return Err(invalid_journal());
                    }
                    projection
                        .journal
                        .entries
                        .insert(effect.effect_key.clone(), effect);
                }
                _ => {}
            }
            Ok(())
        })?;
        for work in snapshot.works.values() {
            projection.fences.insert(
                work.work_uid.clone(),
                WorkFence {
                    request: LedgerRequest {
                        work_uid: work.work_uid.clone(),
                        caller: work.owner.clone(),
                        expected: work.revision,
                    },
                    approval_revision: None,
                },
            );
        }
        Ok(projection)
    }
}

fn approval_event(event: &Value) -> Result<(ApprovalId, DecisionSeq), CommitError> {
    let id = event["approvalId"].as_str().ok_or_else(invalid_journal)?;
    let seq = event["decisionSeq"].as_u64().ok_or_else(invalid_journal)?;
    Ok((ApprovalId(id.into()), DecisionSeq(seq)))
}

pub(super) fn invalid_journal() -> CommitError {
    CommitError::Storage("invalid approval recovery journal".into())
}

pub(super) fn valid_transition(prior: &EffectJournalEntry, next: &EffectJournalEntry) -> bool {
    let mut expected = prior.clone();
    expected.state = next.state;
    if next.state == EffectState::InFlightUnknown {
        let Some(count) = prior.execution_count.checked_add(1) else {
            return false;
        };
        expected.execution_count = count;
    }
    let valid_state = match prior.state {
        EffectState::Admitted | EffectState::InFlightUnknown => matches!(
            next.state,
            EffectState::InFlightUnknown
                | EffectState::Committed
                | EffectState::PendingUserDecision
        ),
        EffectState::PendingUserDecision => {
            matches!(prior.class, EffectReconciliationClass::Compensatable { .. })
                && next.state == EffectState::Compensated
        }
        EffectState::Committed | EffectState::Compensated => false,
    };
    valid_state && expected == *next
}
