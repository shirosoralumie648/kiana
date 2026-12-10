use serde::{Deserialize, Serialize};

use crate::subagent::WorkVerdict;

use super::{CommitError, WorkControl, WorkLifecycleV3, require};

/// An independent verification result issued by the session host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkAcceptanceProof {
    pub(crate) run_id: Option<String>,
    pub verdict: WorkVerdict,
    pub workspace_revision: Option<String>,
    pub reasons: Vec<String>,
    pub(crate) evidence_refs: Vec<String>,
    pub(crate) criteria_hash: Option<String>,
    pub(crate) evidence_mismatches: usize,
    pub(crate) evidence_unverifiable: usize,
    pub(crate) decided_at_ms: u64,
}

impl WorkControl {
    pub(crate) fn record_acceptance_proof(
        &mut self,
        lifecycle: &mut WorkLifecycleV3,
        terminal_run: Option<&str>,
        proof: WorkAcceptanceProof,
    ) -> Result<(), CommitError> {
        use WorkLifecycleV3::*;
        require(*lifecycle == Submitted, "Work is not submitted")?;
        require(
            proof.run_id.as_deref() == terminal_run,
            "proof belongs to another Run",
        )?;
        if proof.verdict == WorkVerdict::Accepted {
            require(
                terminal_run.is_some()
                    && proof.workspace_revision.is_some()
                    && !proof.evidence_refs.is_empty(),
                "proof lacks authenticated evidence",
            )?;
        }
        *lifecycle = match proof.verdict {
            WorkVerdict::Accepted => Accepted,
            WorkVerdict::Rejected => Rejected,
            WorkVerdict::Unverified => Submitted,
        };
        self.acceptance
            .evidence_refs
            .clone_from(&proof.evidence_refs);
        self.acceptance.proof = Some(proof);
        Ok(())
    }
}
