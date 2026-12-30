//! Current-candidate authorization for an explicit, human-only Work decision.

use std::path::Path;

use super::{
    AcceptanceKey, CommitError, WorkControl, WorkControlChange, WorkLifecycleV3, conflict, require,
};
use crate::subagent::{WorkVerdict, work_store::WorkHeader};
use crate::work_d0::intent::GoalContract;
use serde::{Deserialize, Serialize};

pub(crate) fn is_manual_review_criterion(criterion: &str) -> bool {
    criterion
        .trim()
        .strip_prefix("manual_review:")
        .is_some_and(|text| !text.trim().is_empty())
}

/// An explicit host authorization created with the user's frozen Work contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualReviewContract {
    schema_version: u32,
    intent_revision: u64,
}

impl ManualReviewContract {
    pub(crate) fn for_new_work(
        created_by: &str,
        criteria: &[String],
        constraints: &[String],
        must_not: &[String],
        intent_revision: u64,
    ) -> Option<Self> {
        (created_by == "user"
            && constraints.is_empty()
            && must_not.is_empty()
            && text_only_criteria(criteria))
        .then_some(Self {
            schema_version: 1,
            intent_revision,
        })
    }
}

fn text_only_criteria(criteria: &[String]) -> bool {
    use kiana_protocol::mesh_sync::relay::work::RUN_ANSWERED_CRITERION;
    criteria
        .iter()
        .any(|criterion| is_manual_review_criterion(criterion))
        && criteria
            .iter()
            .any(|criterion| criterion.trim() == RUN_ANSWERED_CRITERION)
        && criteria.iter().all(|criterion| {
            criterion.trim() == RUN_ANSWERED_CRITERION || is_manual_review_criterion(criterion)
        })
}

pub(crate) fn has_manual_review_contract(header: &WorkHeader) -> bool {
    header.created_by == "user"
        && header.control.manual_review_authorized()
        && text_only_criteria(&header.acceptance_criteria)
        && header
            .control
            .goal_contract
            .as_ref()
            .is_some_and(|contract| {
                header.control.intent_revision == contract.revision().0
                    && header.control.objective.as_deref() == Some(header.objective.as_str())
                    && GoalContract::from_work_spec(
                        &header.objective,
                        &header.acceptance_criteria,
                        &[],
                        &[],
                    )
                    .is_ok_and(|original| &original == contract)
            })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ManualReviewProof {
    pub schema_version: u32,
    pub key: AcceptanceKey,
    pub intent_revision: u64,
    pub graph_revision: u64,
    pub workdir: String,
    pub unchecked: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualAcceptanceAudit {
    pub schema_version: u32,
    pub key: AcceptanceKey,
    pub decision_id: String,
    pub operator: String,
    pub authorization_source: String,
    pub decided_at_ms: u64,
    pub reason: String,
    pub unchecked: Vec<String>,
    pub proof_at_ms: u64,
    pub evidence_refs: Vec<String>,
}

impl WorkControl {
    fn manual_review_authorized(&self) -> bool {
        self.manual_review_contract
            .as_ref()
            .is_some_and(|authorization| {
                authorization.schema_version == 1
                    && authorization.intent_revision == self.intent_revision
            })
    }

    /// The Owner can only act on the latest host proof for this intent and submission.
    pub fn manual_review_key(&self) -> Option<&AcceptanceKey> {
        self.manual_review().map(|review| &review.key)
    }

    pub(crate) fn manual_review(&self) -> Option<&ManualReviewProof> {
        let proof = self.acceptance.proof.as_ref()?;
        let review = proof.manual_review.as_deref()?;
        (review.schema_version == 1
            && self.manual_review_authorized()
            && review.intent_revision == self.intent_revision
            && review.graph_revision == self.graph_revision
            && self.acceptance.key.is_none()
            && !self.budget.accepted_partial
            && self.plan != super::PlanDisposition::Rejected
            && !self.acceptance.superseded
            && proof.verdict == WorkVerdict::Unverified
            && !review.unchecked.is_empty())
        .then_some(review)
    }

    /// Called only for new writes, while the owner holds the transaction. Historical
    /// events are replayed without consulting the current filesystem.
    pub(crate) fn check_manual_review(
        &self,
        lifecycle: WorkLifecycleV3,
        active_run: Option<&str>,
        successful_run: Option<&str>,
        work_uid: &str,
        owner_epoch: Option<u64>,
        change: &WorkControlChange,
    ) -> Result<(), CommitError> {
        let review = self
            .manual_review()
            .ok_or_else(|| conflict("No eligible host review for this delivery"))?;
        require(
            lifecycle == WorkLifecycleV3::Submitted
                && active_run.is_none()
                && successful_run == Some(review.key.run_id.as_str())
                && work_uid == review.key.work_uid
                && owner_epoch.is_none_or(|epoch| epoch == review.key.epoch)
                && change.submission.as_ref() == Some(&review.key),
            "The manual review is for another Work, owner, Run or submission",
        )?;
        require(
            !change.actor.trim().is_empty() && !change.command_id.trim().is_empty(),
            "Manual review requires an authenticated decision identity",
        )?;
        super::confirm(&change.payload)?;
        super::text(&change.payload, "reason_code")?;
        let workdir = Path::new(&review.workdir);
        require(
            crate::receipt::workspace_fingerprint(workdir).as_deref()
                == Some(review.key.head.as_str()),
            "The candidate changed after the host review. Check it again.",
        )?;
        Ok(())
    }

    pub(super) fn apply_manual_acceptance(
        &mut self,
        lifecycle: &mut WorkLifecycleV3,
        change: &WorkControlChange,
    ) -> Result<(), CommitError> {
        use WorkLifecycleV3::{Rejected, Submitted, UserAcceptedUnverified};
        let payload = &change.payload;
        super::confirm(payload)?;
        require(
            matches!(lifecycle, Submitted | Rejected),
            "Work is not submitted or rejected",
        )?;
        let reason = super::text(payload, "reason_code")?;
        if let Some(audit) = self.manual_review_decision(change, &reason) {
            self.manual_acceptance_audit = Some(audit);
        }
        self.acceptance.override_reason = Some(reason);
        *lifecycle = UserAcceptedUnverified;
        Ok(())
    }

    fn manual_review_decision(
        &self,
        change: &WorkControlChange,
        reason: &str,
    ) -> Option<ManualAcceptanceAudit> {
        let proof = self.acceptance.proof.as_ref()?;
        let review = self.manual_review()?;
        (change.submission.as_ref() == Some(&review.key)).then(|| ManualAcceptanceAudit {
            schema_version: 1,
            key: review.key.clone(),
            decision_id: change.command_id.clone(),
            operator: change.actor.clone(),
            authorization_source: "work-owner".into(),
            decided_at_ms: change.at_ms,
            reason: reason.into(),
            unchecked: review.unchecked.clone(),
            proof_at_ms: proof.decided_at_ms,
            evidence_refs: proof.evidence_refs.clone(),
        })
    }
}
