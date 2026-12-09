//! Exercise independent candidate acceptance against a governed Work.

use kiana_session::fleet::FleetError;
use kiana_session::work_d0::types::{WorkRevision, WorkUid};
use kiana_session::work_d0::verification::VerificationOutcome;
use kiana_session::work_pm_v2::{WorkPhase, WorkProject};
use tokio_util::sync::CancellationToken;

use crate::work_d3::verifier::IndependentHostVerifier;
use crate::work_d3::workspace::FrozenSpec;
use crate::work_d3::{
    CompositeRevision, IndependentVerifier, VerificationReceipt, VerificationRequest, VerifierError,
};

use super::sub_pm::{
    CompositeVerification, CompositeVerificationError, CompositeVerificationState,
};

#[derive(Debug, thiserror::Error)]
pub enum CandidateError {
    #[error("invalid Work: {0}")]
    Invalid(String),
    #[error("Work operation is blocked: {0}")]
    Blocked(&'static str),
    #[error(transparent)]
    Fleet(#[from] FleetError),
    #[error(transparent)]
    Verification(#[from] CompositeVerificationError),
    #[error(transparent)]
    Verify(#[from] VerifierError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidatePhase {
    Ready,
    Submitted,
    Accepted,
}

pub struct CandidateAcceptance<'a> {
    work: WorkUid,
    project: &'a WorkProject,
    verification: Option<CompositeVerification>,
}

impl<'a> CandidateAcceptance<'a> {
    pub fn new(work: WorkUid, project: &'a WorkProject) -> Self {
        Self {
            work,
            project,
            verification: None,
        }
    }

    pub fn phase(&self) -> CandidatePhase {
        match &self.verification {
            None => CandidatePhase::Ready,
            Some(verification) if verification.can_declare_complete() => CandidatePhase::Accepted,
            Some(_) => CandidatePhase::Submitted,
        }
    }

    /// The exact spec the independent host must use to construct its verifier.
    pub fn verification_spec(&self) -> Result<FrozenSpec, CandidateError> {
        Ok(FrozenSpec::new(
            self.project.goal().revision(),
            self.project
                .acceptance()
                .into_iter()
                .map(|check| (check.id, check.statement))
                .collect(),
        )?)
    }

    /// The Master PM submits a frozen candidate. Acceptance requires independent verification.
    pub fn submit_candidate(
        &mut self,
        composite: CompositeRevision,
        request: VerificationRequest,
        work_revision: WorkRevision,
    ) -> Result<(), CandidateError> {
        if self.phase() != CandidatePhase::Ready
            || !matches!(
                self.project.phase(),
                WorkPhase::Planned | WorkPhase::Executing
            )
        {
            return Err(blocked("an executable frozen plan is required"));
        }
        let expected_spec = self.verification_spec()?.digest;
        let fleet = self.project.fleet();
        for (id, _) in self.project.agent_charters() {
            if !fleet.inspect(id)?.status.is_terminal() {
                return Err(blocked("Work agents are still active"));
            }
        }
        if request.work != self.work
            || request.intent != self.project.goal().revision()
            || request.work != composite.work
            || request.intent != composite.intent
            || request.candidate != composite.revision
            || request.artifacts != composite.merged_tree
            || request.base != composite.base
            || request.spec != composite.spec
            || request.spec != expected_spec
        {
            return Err(invalid(
                "verification request does not bind the current Work and candidate",
            ));
        }
        self.verification = Some(CompositeVerification::new(
            composite,
            request,
            work_revision,
        ));
        Ok(())
    }

    /// The verifier authenticates the receipt and the frozen suite before changing Work phase.
    pub fn apply_verification(
        &mut self,
        verifier: &IndependentHostVerifier<'_>,
        request: VerificationRequest,
        receipt: VerificationReceipt,
    ) -> Result<CompositeVerificationState, CandidateError> {
        if self.phase() != CandidatePhase::Submitted {
            return Err(blocked(
                "only the submitted candidate is eligible for verification",
            ));
        }
        if matches!(receipt.outcome, VerificationOutcome::Passed { .. })
            && !receipt.suite_ran.as_ref().is_some_and(|suite| {
                self.project.acceptance().iter().all(|check| {
                    suite
                        .executed_check_ids
                        .iter()
                        .any(|id| id == check.id.as_str())
                })
            })
        {
            return Err(blocked(
                "independent verifier did not execute every frozen acceptance check",
            ));
        }
        Ok(self
            .verification
            .as_mut()
            .ok_or_else(|| blocked("verification request missing"))?
            .apply_receipt(verifier, request, receipt)?)
    }

    pub async fn verify_submitted(
        &mut self,
        verifier: &IndependentHostVerifier<'_>,
        request: VerificationRequest,
        cancel: &CancellationToken,
    ) -> Result<CompositeVerificationState, CandidateError> {
        if self.phase() != CandidatePhase::Submitted {
            return Err(blocked(
                "only the submitted candidate is eligible for verification",
            ));
        }
        let receipt = verifier.verify(request.clone(), cancel).await?;
        self.apply_verification(verifier, request, receipt)
    }
}

fn invalid(message: impl Into<String>) -> CandidateError {
    CandidateError::Invalid(message.into())
}

fn blocked(message: &'static str) -> CandidateError {
    CandidateError::Blocked(message)
}
