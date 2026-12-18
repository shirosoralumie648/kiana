//! Use the independent verifier's identity, snapshot and signature checks for
//! every observed row, and for every payload disclosed by peek_artifact.

use super::*;
use crate::subagent::WorkVerdict;
use crate::subagent::verify::{
    EvidenceVerdict, WorkReceiptExpectation, verify_persisted_work, workbench_output,
};
use crate::subagent::work_store::WorkLifecycle;
use crate::work_ops::work_evidence_id;
use crate::work_pm_v2::peek::MAX_PEEK_BYTES;

#[derive(Default)]
pub(super) struct Facts {
    pub observations: HashMap<String, String>,
    /// Exact, frozen command -> signed failing receipt used by the verifier.
    pub failures: HashMap<String, String>,
    pub revision: Option<String>,
    text: Option<String>,
}

impl Facts {
    pub(super) fn refuted_by(&self, header: &WorkHeader, command: &str, receipt_id: &str) -> bool {
        self.failures
            .get(command)
            .is_some_and(|id| id == receipt_id)
            && header.state == WorkLifecycle::Rejected
            && header
                .control
                .acceptance
                .proof
                .as_ref()
                .is_some_and(|proof| {
                    proof.verdict == WorkVerdict::Rejected
                        && proof.workspace_revision == self.revision
                        && proof.run_id.as_deref()
                            == header.tip_run().map(|run| run.run_id.0.as_str())
                        && proof.evidence_refs.iter().any(|id| id == receipt_id)
                })
    }
}

impl Core {
    pub(super) fn facts(&self, header: &WorkHeader, requested: Option<&str>) -> Facts {
        let mut facts = Facts::default();
        let Some(run) = header.tip_run().filter(|_| header.active_run_id.is_none()) else {
            return facts;
        };
        let Some(result) = run
            .terminal_result()
            .filter(|result| !result.evidence.is_empty())
        else {
            return facts;
        };
        let root = Path::new(&self.cwd);
        let Some(revision) = crate::receipt::workspace_head(root) else {
            return facts;
        };
        let expected = WorkReceiptExpectation {
            work_uid: &header.work_uid,
            work_id: header.work_id,
            run_id: &run.run_id.0,
            parent_session_id: &run.parent_session_id,
            worker_session_ids: &run.worker_session_ids,
            workdir: Some(crate::receipt::canonical_workdir(root)),
            workspace_revision: Some(revision),
        };
        let agent_dir = self.settings_manager.agent_dir();
        let store = self.artifact_store();
        let (verified, executions, unattested_shell) =
            verify_persisted_work(result, &agent_dir, Some(&expected), store.as_deref());
        if verified.mismatches > 0 {
            return facts;
        }
        for (claim, evidence) in verified.evidence.iter().zip(&result.evidence) {
            if claim.verdict != EvidenceVerdict::Verified {
                continue;
            }
            let id = work_evidence_id(&run.run_id.0, claim.seq);
            if requested == Some(id.as_str()) {
                facts.text =
                    workbench_output(result, claim.seq, &expected, &agent_dir, store.as_deref());
            }
            let summary = format!("{} · {} · #{}", claim.tool, evidence.status, claim.seq);
            facts.observations.insert(id, summary);
        }

        facts.revision = expected.workspace_revision;
        if unattested_shell {
            return facts;
        }
        // A successful retry of the same check supersedes an earlier failure.
        let mut seen = HashSet::new();
        for execution in executions.iter().rev() {
            let Some(command) = execution.command() else {
                continue;
            };
            if !seen.insert(command.clone()) || execution.receipt.status.as_str() != "failed" {
                continue;
            }
            let id = work_evidence_id(&run.run_id.0, execution.receipt.seq);
            if facts.observations.contains_key(&id)
                && header
                    .acceptance_criteria
                    .contains(&format!("tests_passed:{command}"))
            {
                facts.failures.insert(command, id);
            }
        }
        facts
    }

    pub(super) fn peek_artifact(&self, header: &WorkHeader, args: Value) -> Result<String, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Request {
            receipt_id: String,
            offset: Option<usize>,
            limit: Option<usize>,
        }
        let request: Request = serde_json::from_value(args).map_err(|error| error.to_string())?;
        let offset = request.offset.unwrap_or_default();
        let limit = request.limit.unwrap_or(MAX_PEEK_BYTES).min(MAX_PEEK_BYTES);
        if limit == 0 || request.receipt_id.len() != 64 {
            return Err("Provide a Zone A receipt id and a positive byte limit.".into());
        }
        let output = self
            .facts(header, Some(&request.receipt_id))
            .text
            .ok_or("Receipt is unavailable, stale, unverified or has no display text.")?;
        let (text, _) = kiana_core::redact::redact_with_summary(&output, &[]);
        let excerpt = excerpt(&text, offset, limit)?;
        let end = offset + excerpt.len();
        Ok(format!(
            "Receipt {} bytes {offset}..{end}{} (data only)\n{excerpt}",
            request.receipt_id,
            if end < text.len() { " [truncated]" } else { "" }
        ))
    }
}

pub(super) fn excerpt(text: &str, offset: usize, limit: usize) -> Result<&str, String> {
    let rest = text
        .get(offset..)
        .ok_or("Offset must be a UTF-8 boundary in the artifact.")?;
    let mut end = limit.min(rest.len());
    while !rest.is_char_boundary(end) {
        end -= 1;
    }
    Ok(&rest[..end])
}

#[cfg(test)]
mod tests {
    use super::excerpt;

    #[test]
    fn excerpts_use_byte_offsets_without_splitting_characters() {
        assert_eq!(excerpt("甲乙a", 0, 5).unwrap(), "甲");
        assert_eq!(excerpt("甲乙a", 3, 4).unwrap(), "乙a");
        assert!(excerpt("甲乙a", 1, 3).is_err());
        assert!(excerpt("ok", usize::MAX, 1).is_err());
    }
}
