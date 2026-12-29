//! 把 Work 控制操作装入持久事务，在同一存储边界内检查运行身份并提交状态变化。

use kiana_core::storage::{BoxError, SessionChange, Tx};

use crate::work_d0::{
    CommitError, ConversationId, WorkRevision, WorkUid,
    control::{WorkAcceptanceProof, WorkControlChange},
    ledger::{BeforeWorkPublish, WorkLifecycleV3, commit_capturing_rejection, commit_rejection},
};

use crate::work_d0::control::management::{self, Update};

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
    operation: ControlOperation,
    before_publish: Option<&'a BeforeWorkPublish<'a>>,
}

enum ControlOperation {
    RelaxProhibition {
        clause: String,
        intent: u64,
        at_ms: u64,
    },
    Manage {
        update: Update,
        at_ms: u64,
    },
    Workflow(Box<super::WorkRecord>),
    Change(Box<WorkControlChange>),
    VerifiedRun {
        run_id: Option<String>,
        accepted: bool,
        receipt: Option<String>,
        suggestion: Option<kiana_session_core::work_protocol::partitions::MemoryCandidate>,
        at_ms: u64,
    },
    Verify {
        proof: WorkAcceptanceProof,
        at_ms: u64,
    },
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
        let at_ms = self.apply(&mut header, value)?;
        if let Some(objective) = &header.control.objective {
            header.objective.clone_from(objective);
        }
        header.revision = actual
            .next()
            .ok_or_else(|| CommitError::InvalidTransition("work revision exhausted".into()))?
            .0;
        header.updated_at_ms = at_ms;
        works_mut(value)?.insert(key, encode_header(&header)?);
        if let Some(before_publish) = self.before_publish {
            before_publish(&header.control)?;
        }
        Ok(Box::new(header))
    }
}

impl ControlTransaction<'_> {
    // Apply only to a freshly checked owner, epoch and Work revision.
    fn apply(
        &self,
        header: &mut WorkHeader,
        value: &mut super::JsonObject,
    ) -> Result<u64, BoxError> {
        let mut lifecycle = to_v3(header.state);
        let at_ms = match &self.operation {
            ControlOperation::RelaxProhibition {
                clause,
                intent,
                at_ms,
            } => {
                crate::work_d0::control::protection::relax(
                    &mut header.control,
                    &mut lifecycle,
                    header.active_run_id.is_some(),
                    clause,
                    *intent,
                )?;
                *at_ms
            }
            ControlOperation::Manage { update, at_ms } => {
                apply_management(header, update)?;
                *at_ms
            }
            ControlOperation::Workflow(run) => {
                if !matches!(header.state, WorkLifecycle::Open | WorkLifecycle::Rejected)
                    || header.active_run_id.is_some()
                    || header.runs.contains_key(&run.run_id.0)
                    || run.work_id != header.work_id
                    || run.parent_session_id != self.owner
                    || !run.is_terminal()
                    || !header.control.can_start_run(run.updated_at_ms)
                {
                    return Err(CommitError::InvalidTransition(
                        "The Work cannot receive this workflow result".into(),
                    )
                    .into());
                }
                super::append_record(header, run)?;
                header.control.finish_run();
                management::refresh(header);
                super::mirror_tip(value, header)?;
                run.updated_at_ms
            }
            ControlOperation::VerifiedRun {
                run_id,
                accepted,
                receipt,
                suggestion,
                at_ms,
            } => {
                if lifecycle != WorkLifecycleV3::Submitted
                    || header.active_run_id.is_some()
                    || header.tip_run().map(|run| &run.run_id.0) != run_id.as_ref()
                {
                    return Err(CommitError::InvalidTransition(
                        "Work changed before verification was committed".into(),
                    )
                    .into());
                }
                if let Some(id) = run_id
                    && let Some(run) = header.runs.get_mut(id)
                    && let Some(assignment) = &mut run.performance
                {
                    assignment.set_verdict(*accepted, receipt.clone());
                }
                if let Some(m) = &mut header.control.management {
                    m.verdict(*accepted, receipt.as_deref());
                }
                lifecycle = if *accepted {
                    WorkLifecycleV3::Accepted
                } else {
                    WorkLifecycleV3::Rejected
                };
                if *accepted
                    && let Some(candidate) = suggestion
                    && !header
                        .control
                        .candidates
                        .contains_key(&candidate.candidate_id)
                {
                    header.control.propose_memory_candidate(candidate.clone())?;
                }
                *at_ms
            }
            ControlOperation::Change(change) => {
                let active_run = header.active_run_id.as_ref().map(|id| id.0.as_str());
                check_manual_review(header, lifecycle, active_run, change)?;
                header
                    .control
                    .apply_legacy(&mut lifecycle, active_run, change)?;
                change.at_ms
            }
            ControlOperation::Verify { proof, at_ms } => {
                let run = header
                    .tip_run()
                    .filter(|run| run.is_terminal())
                    .map(|run| run.run_id.0.clone());
                header.control.record_acceptance_proof(
                    &mut lifecycle,
                    run.as_deref(),
                    proof.clone(),
                )?;
                *at_ms
            }
        };
        header.state = to_v2(lifecycle);
        if matches!(
            header.state,
            WorkLifecycle::Closed | WorkLifecycle::Archived
        ) && let Some(m) = &mut header.control.management
        {
            m.close();
        }
        Ok(at_ms)
    }
}

pub(super) fn check_direct_state(header: &WorkHeader, next: WorkLifecycle) -> Result<(), BoxError> {
    match next {
        WorkLifecycle::UserAcceptedUnverified => {
            Err(std::io::Error::other("Manual review requires an Owner decision").into())
        }
        WorkLifecycle::Running if header.active_run().is_none() => {
            Err(std::io::Error::other(format!(
                "work {} has no running run to mark running",
                header.work_id.0
            ))
            .into())
        }
        _ => Ok(()),
    }
}

fn check_manual_review(
    header: &WorkHeader,
    lifecycle: WorkLifecycleV3,
    active_run: Option<&str>,
    change: &WorkControlChange,
) -> Result<(), CommitError> {
    if change.command
        == kiana_session_core::work_protocol::commands::WorkCommand::AcceptanceAcceptUnverified
    {
        let successful_run = header
            .tip_run()
            .filter(|run| {
                run.terminal_result()
                    .is_some_and(|result| result.terminal.status() == "success")
            })
            .map(|run| run.run_id.0.as_str());
        header.control.check_manual_review(
            lifecycle,
            active_run,
            successful_run,
            &header.work_uid,
            Some(header.owner_epoch),
            change,
        )?;
    }
    Ok(())
}

impl DurableWorkStore {
    pub(crate) async fn relax_prohibition(
        &self,
        owner: &str,
        header: &WorkHeader,
        clause: String,
        intent: u64,
    ) -> Result<WorkHeader, CommitError> {
        self.commit_control(
            owner,
            header,
            ControlOperation::RelaxProhibition {
                clause,
                intent,
                at_ms: self.clock.now_ms(),
            },
            None,
        )
        .await
    }

    pub(crate) async fn change_management(
        &self,
        owner: &str,
        header: &WorkHeader,
        update: Update,
    ) -> Result<WorkHeader, CommitError> {
        self.commit_control(
            owner,
            header,
            ControlOperation::Manage {
                update,
                at_ms: self.clock.now_ms(),
            },
            None,
        )
        .await
    }

    /// Compare owner, epoch, revision and the terminal run in the same
    /// transaction that records the verdict. A new submission can also be in
    /// state Submitted, so a lifecycle-only comparison is insufficient.
    pub(crate) async fn settle_verified_run(
        &self,
        owner: &str,
        header: &WorkHeader,
        decision: &crate::subagent::WorkAcceptanceDecision,
        suggestion: Option<kiana_session_core::work_protocol::partitions::MemoryCandidate>,
        receipt: Option<String>,
    ) -> Result<WorkHeader, CommitError> {
        use crate::subagent::WorkVerdict;
        if decision.work_id != header.work_id || decision.verdict == WorkVerdict::Unverified {
            return Err(CommitError::InvalidTransition(
                "Missing candidate verdict".into(),
            ));
        }
        self.commit_control(
            owner,
            header,
            ControlOperation::VerifiedRun {
                run_id: decision.run_id.clone(),
                accepted: decision.verdict == WorkVerdict::Accepted,
                receipt,
                suggestion,
                at_ms: self.clock.now_ms(),
            },
            None,
        )
        .await
    }

    pub(crate) async fn apply_control(
        &self,
        owner: &str,
        header: &WorkHeader,
        change: WorkControlChange,
        before_publish: Option<&BeforeWorkPublish<'_>>,
    ) -> Result<WorkHeader, CommitError> {
        self.commit_control(
            owner,
            header,
            ControlOperation::Change(Box::new(change)),
            before_publish,
        )
        .await
    }

    /// Workflows execute under a separate durable lease. Publish their
    /// terminal and receipts atomically without submitting or accepting the Work.
    pub(crate) async fn publish_workflow(
        &self,
        owner: &str,
        header: &WorkHeader,
        run: super::WorkRecord,
    ) -> Result<WorkHeader, CommitError> {
        self.commit_control(
            owner,
            header,
            ControlOperation::Workflow(Box::new(run)),
            None,
        )
        .await
    }

    pub(crate) async fn record_acceptance_proof(
        &self,
        owner: &str,
        header: &WorkHeader,
        proof: WorkAcceptanceProof,
        at_ms: u64,
    ) -> Result<WorkHeader, CommitError> {
        self.commit_control(
            owner,
            header,
            ControlOperation::Verify { proof, at_ms },
            None,
        )
        .await
    }

    async fn commit_control(
        &self,
        owner: &str,
        header: &WorkHeader,
        operation: ControlOperation,
        before_publish: Option<&BeforeWorkPublish<'_>>,
    ) -> Result<WorkHeader, CommitError> {
        let transaction = ControlTransaction {
            owner,
            work_id: header.work_id,
            work_uid: &header.work_uid,
            expected: WorkRevision(header.revision),
            owner_epoch: header.owner_epoch,
            operation,
            before_publish,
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

fn apply_management(header: &mut WorkHeader, update: &Update) -> Result<(), BoxError> {
    if header.active_run_id.is_some() || !header.state.accepts_new_run() {
        return Err(CommitError::InvalidTransition("This Work is active or final.".into()).into());
    }
    header
        .control
        .management
        .as_mut()
        .ok_or_else(|| {
            CommitError::InvalidTransition("Work created without budget tracking.".into())
        })?
        .change(update)?;
    Ok(())
}
