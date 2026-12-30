//! 将宿主出具的独立验收证明绑定到已提交的工作。无法核验时保存证明并保持待验状态。

use serde::{Deserialize, Serialize};

use crate::subagent::WorkVerdict;

use super::{CommitError, WorkControl, WorkLifecycleV3, require};

/// 会话宿主完成独立核验后提交的证明，随当前 Work 的验收记录保存。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkAcceptanceProof {
    pub(crate) run_id: Option<String>,
    /// 只有通过与拒绝会改变生命周期。无法核验时仍可重新验证当前提交。
    pub verdict: WorkVerdict,
    /// 验证时观察到的候选版本。缺失时禁止写入通过结论。
    pub workspace_revision: Option<String>,
    /// 宿主给出的判定依据，供调用方解释拒绝或证据不足。
    pub reasons: Vec<String>,
    pub(crate) evidence_refs: Vec<String>,
    pub(crate) criteria_hash: Option<String>,
    pub(crate) evidence_mismatches: usize,
    pub(crate) evidence_unverifiable: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) prohibitions: Vec<super::protection::Finding>,
    pub(crate) decided_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) manual_review: Option<Box<super::manual_acceptance::ManualReviewProof>>,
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
            if let Some(goal) = &self.goal_contract {
                require(
                    goal.must_not().len() == proof.prohibitions.len()
                        && goal
                            .must_not()
                            .keys()
                            .zip(&proof.prohibitions)
                            .all(|(id, f)| {
                                id == &f.clause_id
                                    && self.intent_revision == f.intent
                                    && f.outcome == super::protection::Outcome::Unchanged
                            }),
                    "proof does not cover the current prohibitions",
                )?;
            }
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
        self.acceptance.superseded = false;
        self.acceptance.proof = Some(proof);
        Ok(())
    }
}
