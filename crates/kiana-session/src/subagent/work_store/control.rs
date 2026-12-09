use kiana_core::storage::{BoxError, SessionChange, Tx};

use crate::work_d0::{
    CommitError, ConversationId, WorkRevision, WorkUid,
    control::WorkControlChange,
    ledger::{WorkLifecycleV3, commit_capturing_rejection, commit_rejection},
};

use super::{
    DurableWorkStore, WorkHeader, WorkId, WorkLifecycle, boxed_json, decode_header, encode_header,
    ensure_works_migrated, work_target, works_mut, works_of,
};

struct ControlTransaction<'a> {
    owner: &'a str,
    work_id: WorkId,
    work_uid: &'a str,
    expected: WorkRevision,
    owner_epoch: u64,
    change: WorkControlChange,
}

#[async_trait::async_trait]
impl SessionChange for ControlTransaction<'_> {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn std::any::Any + Send>, BoxError> {
        let mut draft = tx.doc(&work_target()).await?;
        let value = &mut *draft.value_mut();
        ensure_works_migrated(value)?;
        let key = self.work_id.0.to_string();
        let mut header = works_of(value)
            .and_then(|works| works.get(&key))
            .map(decode_header)
            .transpose()
            .map_err(boxed_json)?
            .filter(|header| header.work_uid == self.work_uid)
            .ok_or_else(|| CommitError::InvalidTransition("Work no longer exists".into()))?;
        if !header.is_writable_by(self.owner) {
            return Err(CommitError::OwnerMismatch {
                work: WorkUid(header.work_uid),
                caller: ConversationId(self.owner.to_owned()),
                owner: ConversationId(header.owner_conversation_id),
            }
            .into());
        }
        let actual = WorkRevision(header.revision);
        if actual != self.expected {
            return Err(CommitError::RevisionConflict {
                expected: self.expected,
                actual,
            }
            .into());
        }
        if header.owner_epoch != self.owner_epoch {
            return Err(CommitError::InvalidTransition("owner epoch changed".into()).into());
        }
        let active_run = header.active_run().map(|run| run.run_id.0.clone());
        let mut lifecycle = to_v3(header.state);
        header
            .control
            .apply(&mut lifecycle, active_run.as_deref(), &self.change)?;
        header.state = to_v2(lifecycle);
        if let Some(objective) = &header.control.objective {
            header.objective.clone_from(objective);
        }
        header.revision = actual
            .next()
            .ok_or_else(|| CommitError::InvalidTransition("work revision exhausted".into()))?
            .0;
        header.updated_at_ms = self.change.at_ms;
        works_mut(value)?.insert(key, encode_header(&header)?);
        Ok(Box::new(header))
    }
}

impl DurableWorkStore {
    pub(crate) async fn apply_control(
        &self,
        owner: &str,
        header: &WorkHeader,
        change: WorkControlChange,
    ) -> Result<WorkHeader, CommitError> {
        let transaction = ControlTransaction {
            owner,
            work_id: header.work_id,
            work_uid: &header.work_uid,
            expected: WorkRevision(header.revision),
            owner_epoch: header.owner_epoch,
            change,
        };
        let written = commit_capturing_rejection(&self.store, owner, &transaction)
            .await
            .map_err(commit_rejection)?;
        written
            .downcast::<WorkHeader>()
            .map(|result| *result)
            .map_err(|_| CommitError::Storage("unexpected Work control commit result".into()))
    }
}

fn to_v3(state: WorkLifecycle) -> WorkLifecycleV3 {
    use WorkLifecycle as Old;
    use WorkLifecycleV3 as New;
    match state {
        Old::Open => New::Open,
        Old::Running => New::Running,
        Old::AwaitingApproval => New::AwaitingApproval,
        Old::Submitted => New::Submitted,
        Old::Accepted => New::Accepted,
        Old::UserAcceptedUnverified => New::UserAcceptedUnverified,
        Old::NeedsManualReconciliation => New::NeedsManualReconciliation,
        Old::Rejected => New::Rejected,
        Old::Closed => New::Closed,
        Old::Archived => New::Archived,
    }
}

fn to_v2(state: WorkLifecycleV3) -> WorkLifecycle {
    use WorkLifecycle as Old;
    use WorkLifecycleV3 as New;
    match state {
        New::Open => Old::Open,
        New::Running => Old::Running,
        New::AwaitingApproval => Old::AwaitingApproval,
        New::Submitted => Old::Submitted,
        New::Accepted => Old::Accepted,
        New::UserAcceptedUnverified => Old::UserAcceptedUnverified,
        New::NeedsManualReconciliation => Old::NeedsManualReconciliation,
        New::Rejected => Old::Rejected,
        New::Closed => Old::Closed,
        New::Archived => Old::Archived,
    }
}
