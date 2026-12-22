//! User-controlled Work observation commands and durable storage.

use std::any::Any;
use std::collections::BTreeMap;
use std::sync::LazyLock;

use async_trait::async_trait;
use kiana_core::storage::{
    BoxError, DocDefinition, DocTarget, DocToken, DocumentSemantics, SessionChange, Tx, define_doc,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::agent_session::AgentSession;
use crate::durable_store::DurableSessionStore;
use crate::subagent::work_store::{DurableWorkStore, WorkLifecycle, work_target};
use crate::subagent::{RunId, WorkId, WorkVerdict};
use crate::work_d0::control::WorkAcceptanceProof;
use crate::work_d0::ledger::{
    LedgerChange, LedgerEvent, LedgerSnapshot, WorkLifecycleV3, ledger_target,
};
use crate::work_d0::types::WorkUid;
use crate::work_d0::verification::VerificationOutcome;

use super::{CiObservation, ImportSummary, RecurrenceMark, RecurrenceSummary, RecurrenceWatch};

static OBSERVATIONS: LazyLock<DocToken> = LazyLock::new(|| {
    define_doc(DocDefinition::new(
        "kiana.work_recurrence",
        1,
        DocumentSemantics::SESSION,
    ))
});

/// The human supplies the watch policy. The Work acceptance supplies its candidate.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecurrenceMarkRequest {
    pub test_id: String,
    pub environment: String,
    pub original_error: String,
    pub source: String,
    pub ends_at_ms: i64,
    pub required_passes: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkRecurrenceView {
    pub work_id: WorkId,
    pub run_id: RunId,
    pub summary: RecurrenceSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub imported: Option<ImportSummary>,
}

impl WorkRecurrenceView {
    pub fn render(&self) -> String {
        let summary = &self.summary;
        let mut out = format!(
            "Work {}，Run {:?}\n该 Run 已通过独立验收。\n后续观察（用户自报的已有 CI 材料）\n候选版本 {:?}，测试 {:?}，环境 {:?}，来源 {:?}\n{}。后续可比通过 {} 次，目标 {} 次，观察范围 Unix 毫秒 ({}, {}]。\n",
            self.work_id.0,
            self.run_id.0,
            summary.mark.candidate,
            summary.mark.test_id,
            summary.mark.environment,
            summary.mark.source,
            summary.status.label(),
            summary.comparable_passes,
            summary.mark.required_passes,
            summary.mark.starts_at_ms,
            summary.mark.ends_at_ms,
        );
        if let Some(recurrence) = &summary.first_recurrence {
            out.push_str(&format!(
                "首次原错误复发于 Unix 毫秒 {}，回执 {:?}。\n",
                recurrence.finished_at_ms, recurrence.receipt,
            ));
        } else if !summary.window_ended {
            out.push_str("截至本次查看未见原错误，观察窗口仍开放。\n");
        } else {
            out.push_str("截至观察截止未见原错误。\n");
        }
        if !summary.excluded.is_empty() {
            let excluded = kiana_json::stringify_native(&serde_json::json!(summary.excluded));
            out.push_str(&format!("未纳入统计的回执 {excluded}\n"));
        }
        if let Some(imported) = self.imported {
            out.push_str(&format!(
                "新增 {} 条，重复导入 {} 条。\n",
                imported.inserted, imported.duplicates,
            ));
        }
        out
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ObservationsByRun {
    works: BTreeMap<WorkUid, BTreeMap<String, RecurrenceWatch>>,
}

enum UserAction {
    Mark(RecurrenceMarkRequest),
    Import(Vec<CiObservation>),
    Show,
}

struct WorkObservationChange<'a> {
    owner: &'a str,
    work_id: WorkId,
    uid: &'a WorkUid,
    expected_revision: u64,
    v3: bool,
    run_id: &'a RunId,
    now_ms: i64,
    action: UserAction,
}

impl AgentSession {
    /// User UI entry point. Models and tool dispatch must never invoke this method.
    pub async fn mark_work_recurrence(
        &self,
        work_id: WorkId,
        run_id: &RunId,
        request: RecurrenceMarkRequest,
    ) -> Result<WorkRecurrenceView, String> {
        self.work_recurrence(work_id, run_id, UserAction::Mark(request))
            .await
    }

    /// Import normalized CI receipts supplied explicitly by the user.
    pub async fn import_work_recurrence(
        &self,
        work_id: WorkId,
        run_id: &RunId,
        observations: Vec<CiObservation>,
    ) -> Result<WorkRecurrenceView, String> {
        self.work_recurrence(work_id, run_id, UserAction::Import(observations))
            .await
    }

    pub async fn show_work_recurrence(
        &self,
        work_id: WorkId,
        run_id: &RunId,
    ) -> Result<WorkRecurrenceView, String> {
        self.work_recurrence(work_id, run_id, UserAction::Show)
            .await
    }

    async fn work_recurrence(
        &self,
        work_id: WorkId,
        run_id: &RunId,
        action: UserAction,
    ) -> Result<WorkRecurrenceView, String> {
        if work_id.0 <= 0 || run_id.0.trim().is_empty() {
            return Err("Expected a Work ID and exact Run ID.".into());
        }
        let store = self
            .durable_work_store()
            .ok_or("Work ledger is unavailable.")?;
        let owner = self.session_id();
        let record = self
            .work_engine()
            .status_id(work_id)
            .await
            .map_err(|error| error.to_string())?;
        if !record.is_writable_by(&owner) {
            return Err("This session is not the Work owner.".into());
        }
        let expected_revision = record
            .current
            .as_ref()
            .map(|state| state.revision.0)
            .or_else(|| record.legacy.as_ref().map(|work| work.revision))
            .ok_or("Work revision is unavailable.")?;
        let now_ms =
            i64::try_from(crate::approval_broker::now_ms()).map_err(|error| error.to_string())?;
        let change = WorkObservationChange {
            owner: &owner,
            work_id,
            uid: &record.uid,
            expected_revision,
            v3: record.current.is_some(),
            run_id,
            now_ms,
            action,
        };
        let output = DurableSessionStore::new(store.root())
            .commit(&owner, &change)
            .await?;
        output
            .downcast::<WorkRecurrenceView>()
            .map(|view| *view)
            .map_err(|_| "Unexpected Work observation result.".into())
    }
}

#[async_trait]
impl SessionChange for WorkObservationChange<'_> {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn Any + Send>, BoxError> {
        let marking = matches!(self.action, UserAction::Mark(_));
        let mut acceptance = None;
        if !self.v3 {
            let legacy = tx.doc(&work_target()).await?.value();
            let header = DurableWorkStore::project_headers(self.owner, &legacy)?
                .into_iter()
                .find(|header| header.work_id == self.work_id)
                .ok_or("Work no longer exists.")?;
            if header.work_uid != self.uid.0
                || !header.is_writable_by(self.owner)
                || header.revision != self.expected_revision
            {
                return Err("Work owner or revision changed. Retry the command.".into());
            }
            if marking
                && header.state == WorkLifecycle::Accepted
                && !header.control.acceptance.superseded
            {
                acceptance = proof_binding(header.control.acceptance.proof.as_ref(), self.run_id);
            }
        } else {
            let snapshot = LedgerSnapshot::decode(tx.doc(&ledger_target()).await?.value())?;
            let state = snapshot
                .works
                .get(self.uid)
                .ok_or("Work no longer exists.")?;
            if state.owner.0 != self.owner
                || state.detached
                || state.revision.0 != self.expected_revision
            {
                return Err("Work owner or revision changed. Retry the command.".into());
            }
            if marking
                && state.lifecycle == WorkLifecycleV3::Accepted
                && !state.control.acceptance.superseded
            {
                acceptance = proof_binding(state.control.acceptance.proof.as_ref(), self.run_id)
                    .or_else(|| {
                        journal_binding(&snapshot, self.uid, self.run_id, self.owner, self.now_ms)
                    });
            }
        }

        let mut doc = tx.doc(&DocTarget::session(&OBSERVATIONS)).await?;
        let value = doc.value();
        let mut records: ObservationsByRun = if value.is_empty() {
            ObservationsByRun::default()
        } else {
            serde_json::from_value(Value::from_iter(value))?
        };
        let watches = records.works.entry(self.uid.clone()).or_default();
        let mut imported = None;
        let mut changed = false;
        match &self.action {
            UserAction::Mark(request) => {
                if watches.contains_key(&self.run_id.0) {
                    return Err("This Run already has an observation record.".into());
                }
                let (candidate, starts_at_ms) = acceptance
                    .ok_or("This exact Run has no durable, independently verified candidate.")?;
                let mark = RecurrenceMark {
                    candidate,
                    test_id: request.test_id.clone(),
                    environment: request.environment.clone(),
                    original_error: request.original_error.clone(),
                    source: request.source.clone(),
                    starts_at_ms,
                    ends_at_ms: request.ends_at_ms,
                    required_passes: request.required_passes,
                };
                watches.insert(self.run_id.0.clone(), RecurrenceWatch::new(mark)?);
                changed = true;
            }
            UserAction::Import(observations) => {
                let watch = watches
                    .get_mut(&self.run_id.0)
                    .ok_or("This Run has no observation record.")?;
                let result = watch.import(observations.iter().cloned(), self.now_ms)?;
                changed = result.inserted > 0;
                imported = Some(result);
            }
            UserAction::Show => {}
        }
        let watch = watches
            .get(&self.run_id.0)
            .ok_or("This Run has no observation record.")?;
        let view = WorkRecurrenceView {
            work_id: self.work_id,
            run_id: self.run_id.clone(),
            summary: watch.summary(self.now_ms),
            imported,
        };
        if changed {
            let Value::Object(encoded) = serde_json::to_value(records)? else {
                return Err("Invalid recurrence document.".into());
            };
            *doc.value_mut() = encoded.into_iter().collect();
        }
        Ok(Box::new(view))
    }
}

fn proof_binding(proof: Option<&WorkAcceptanceProof>, run_id: &RunId) -> Option<(String, i64)> {
    let proof = proof?;
    if proof.verdict != WorkVerdict::Accepted
        || proof.run_id.as_deref() != Some(run_id.0.as_str())
        || proof.evidence_refs.is_empty()
    {
        return None;
    }
    Some((
        proof.workspace_revision.clone()?,
        i64::try_from(proof.decided_at_ms).ok()?,
    ))
}

/// Standard v3 verification stores the candidate and Run in the same journal
/// entry. Use the archived Run end time where available; otherwise start at marking.
fn journal_binding(
    snapshot: &LedgerSnapshot,
    uid: &WorkUid,
    run_id: &RunId,
    owner: &str,
    now_ms: i64,
) -> Option<(String, i64)> {
    let state = snapshot.works.get(uid)?;
    if state.run_terminal.as_ref()?.run_id != *run_id {
        return None;
    }
    snapshot.journal.iter().rev().find_map(|entry| {
        let LedgerEvent::Change {
            change:
                LedgerChange::RecordVerificationOutcome {
                    request,
                    candidate,
                    intent,
                    record,
                },
        } = &entry.event
        else {
            return None;
        };
        if &request.work_uid != uid
            || &record.work != uid
            || &record.candidate != candidate
            || intent.0 != state.control.intent_revision
            || !matches!(record.outcome, VerificationOutcome::Passed { .. })
            || !entry.states.iter().any(|projection| {
                &projection.work_uid == uid
                    && projection.lifecycle == WorkLifecycleV3::Accepted
                    && projection
                        .run_terminal
                        .as_ref()
                        .is_some_and(|terminal| terminal.run_id == *run_id)
            })
        {
            return None;
        }
        let starts_at_ms = snapshot
            .archived_legacy()
            .and_then(|archive| serde_json::from_str(archive).ok())
            .and_then(|value| DurableWorkStore::project_headers(owner, &value).ok())
            .and_then(|headers| {
                let header = headers
                    .into_iter()
                    .find(|header| header.work_uid == uid.0)?;
                let run = header.runs.get(&run_id.0)?;
                run.is_terminal()
                    .then(|| i64::try_from(run.updated_at_ms).ok())
                    .flatten()
            })
            .unwrap_or(now_ms);
        Some((candidate.0.clone(), starts_at_ms))
    })
}

#[cfg(test)]
mod tests;
