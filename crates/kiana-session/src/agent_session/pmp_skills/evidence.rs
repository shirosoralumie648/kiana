//! Ingest at the independent verification boundary. A typed verdict with
//! no authenticated, replayable receipt is insufficient.
use super::*;
use crate::subagent::{
    EvidenceVerdict, WorkAcceptanceDecision, WorkVerdict, WorkVerification, work_store::WorkHeader,
};

use crate::receipt::{ReceiptBinding, load_receipt_verifying_key};
use std::path::Path;

// Prefer the host's actual acceptance shape over unstructured feedback.
// Unrelated files or test text can never supply rule text.
fn family(criteria: &[String], timed_out: bool) -> Entry {
    if timed_out
        || criteria
            .iter()
            .any(|c| c.starts_with("tests_passed:timeout "))
    {
        Entry::Flow
    } else if criteria
        .iter()
        .any(|c| c.contains(" json-exact:") || c.contains(" csv-columns:"))
    {
        Entry::Team
    } else if criteria.iter().any(|c| {
        c.contains("lockfile")
            || c.contains("Cargo.lock")
            || c.contains("package-lock.json")
            || c.contains("pnpm-lock.yaml")
    }) {
        Entry::Change
    } else {
        Entry::Package
    }
}

// Re-check the original tool's signed decision and its Work/Run binding.
// The snapshot contains only digests and identifiers, never command output,
// project instructions or a command to execute during review.
impl Proof {
    pub(super) fn authentic(&self, agent_dir: &Path) -> bool {
        if self.context.work_uid.as_deref() != Some(&self.work)
            || self.context.run_id.as_deref() != Some(&self.run)
            || self.context.work_id.is_none()
            || self.workspace_revision.is_empty()
            || self.context.workspace_revision.as_ref() != Some(&self.workspace_revision)
            || self.receipt != crate::work_ops::work_evidence_id(&self.run, self.sequence)
            || self.criteria_hash.len() != 64
        {
            return false;
        }
        let Ok(key) = load_receipt_verifying_key(agent_dir) else {
            return false;
        };
        let receipt = &self.signed;
        let binding = ReceiptBinding {
            context: &self.context,
            seq: self.sequence,
            tool: &receipt.tool_name,
            tool_call_id: &receipt.receipt_id,
            args_sha256: &receipt.args_sha256,
            output_sha256: &receipt.output_sha256,
            status: &self.status,
            host_builtin: Some(true),
        };
        binding.verify(receipt, &key)
    }
}

fn proof(
    header: &WorkHeader,
    decision: &WorkAcceptanceDecision,
    verified: Option<&WorkVerification>,
) -> Option<Proof> {
    let passed = match decision.verdict {
        WorkVerdict::Accepted => true,
        WorkVerdict::Rejected => false,
        _ => return None,
    };
    let run = header.tip_run()?;
    let result = run.terminal_result()?;
    let check = verified?;
    let id = decision.run_id.as_deref()?;
    if decision.work_id != header.work_id
        || id != run.run_id.0
        || check.run_id.as_deref() != Some(id)
        || decision.evidence_verified == 0
        || decision.evidence_mismatches != 0
        || decision.evidence_unverifiable != 0
        || decision.criteria.is_empty()
        || decision.criteria != header.acceptance_criteria
        || decision.workspace_revision.is_none()
        || header.work_uid.is_empty()
    {
        return None;
    }
    let verified_item = |e: &&crate::subagent::WorkEvidence| {
        e.host_builtin == Some(true)
            && e.signed_receipt.is_some()
            && check
                .evidence
                .iter()
                .any(|v| v.seq == e.seq && v.verdict == EvidenceVerdict::Verified)
    };
    // Prioritize the same mechanical test receipt that Work memory uses.
    let item = result
        .evidence
        .iter()
        .rev()
        .filter(verified_item)
        .find(|e| {
            crate::acceptance::is_shell_tool(&e.tool)
                && e.arguments
                    .as_ref()
                    .and_then(|a| a["command"].as_str())
                    .is_some_and(|command| {
                        decision.criteria.iter().any(|c| {
                            c.strip_prefix("tests_passed:")
                                .is_some_and(|v| v.trim() == command)
                        })
                    })
        })
        .or_else(|| result.evidence.iter().rev().find(verified_item))?;
    let scope = result
        .receipt_scopes
        .iter()
        .find(|s| s.first_seq <= item.seq && s.last_seq >= item.seq)?;
    Some(Proof {
        work: header.work_uid.clone(),
        run: id.to_owned(),
        receipt: crate::work_ops::work_evidence_id(id, item.seq),
        entry: family(&decision.criteria, result.terminal.status() == "timed_out"),
        passed,
        workspace_revision: decision.workspace_revision.clone()?,
        criteria_hash: decision.criteria_hash.clone(),
        sequence: item.seq,
        status: item.status.clone(),
        context: scope.context.clone(),
        signed: item.signed_receipt.clone()?,
    })
}

impl AgentSession {
    /// Use the same verified host receipt for Work lessons and project learning.
    pub(in crate::agent_session) fn checked_lesson(
        &self,
        header: &WorkHeader,
        decision: &WorkAcceptanceDecision,
        verified: Option<&WorkVerification>,
    ) -> Option<String> {
        proof(header, decision, verified)
            .filter(|p| p.authentic(&self.core.settings_manager.agent_dir()))
            .map(|p| p.receipt)
    }

    pub(super) fn record_pmp_verdict(
        &self,
        header: &WorkHeader,
        decision: &WorkAcceptanceDecision,
        verified: Option<&WorkVerification>,
    ) -> Result<(), String> {
        let Some(signal) = proof(header, decision, verified) else {
            return Ok(());
        };
        if !signal.authentic(&self.core.settings_manager.agent_dir()) {
            return Ok(());
        }
        let Some(current) = Binding::current(&self.core) else {
            return Ok(());
        };
        Repository::for_core(&self.core).update(|board| {
            board.invalidate(&current);
            board.observe(signal, &current);
            Ok(())
        })
    }
}
