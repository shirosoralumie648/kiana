//! Write confirmed Work memory candidates through the session's normal memory service.

use kiana_memory::{
    MemoryEntryDraft, MemoryError, MemoryScope, MemoryType, WriteBatch, WriteSource,
};
use kiana_session_core::work_protocol::partitions::MemoryCandidate;

use crate::subagent::result::sha256_json;
use crate::work_d0::{CommitError, WorkUid};

use super::AgentSession;

impl AgentSession {
    pub(crate) fn check_work_memory_trust(
        &self,
        candidate: &MemoryCandidate,
    ) -> Result<(), CommitError> {
        if !self.settings_manager().is_project_trusted()
            || !matches!(
                candidate.trust_label.as_str(),
                "host" | "local_user" | "trusted_project" | "trusted_user" | "mechanical_receipt"
            )
        {
            return Err(CommitError::InvalidTransition(
                "Work memory promotion requires a trusted project and candidate".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn persist_work_memory_candidate(
        &self,
        work: &WorkUid,
        candidate: &MemoryCandidate,
        summary: Option<&str>,
    ) -> Result<(), CommitError> {
        let memory = self.core.active_memory().ok_or_else(|| {
            CommitError::InvalidTransition("Project memory is disabled for this session".into())
        })?;
        let digest = sha256_json(&serde_json::json!([work, candidate.candidate_id]));
        let key = format!("work-memory-candidate:{digest}");
        let mut entry = MemoryEntryDraft::new(
            &key,
            "Reference promoted from a reviewed Work memory candidate",
            MemoryType::Reference,
            format!(
                "{}\n\nSummary reference: {}\nSource references:\n{}",
                summary.unwrap_or("Reviewed Work memory candidate"),
                candidate.summary_ref,
                candidate.source_refs.join("\n")
            ),
        );
        entry.source_key = Some(key.clone());

        // The ledger writer has checked the revision and candidate state at this point.
        // A retry after a storage interruption reuses the original memory entry.
        let scope = MemoryScope::Project;
        let contains_entry = || {
            memory.list_entries(scope).map(|entries| {
                entries
                    .iter()
                    .any(|entry| entry.source_key.as_deref() == Some(key.as_str()))
            })
        };
        if contains_entry().map_err(memory_failure)? {
            return Ok(());
        }
        match memory.apply(scope, WriteBatch::new().add(entry), WriteSource::Approval) {
            Ok(_) => Ok(()),
            Err(MemoryError::EntryExists(_)) if contains_entry().map_err(memory_failure)? => Ok(()),
            Err(error) => Err(memory_failure(error)),
        }
    }
}

fn memory_failure(error: MemoryError) -> CommitError {
    if matches!(error, MemoryError::PermissionDenied { .. }) {
        CommitError::InvalidTransition("Project memory write was denied".into())
    } else {
        CommitError::Storage("Project memory write could not be completed".into())
    }
}

const CHECK_PREFIX: &str = "Previously verified project check · ";

/// Never learn from logs, credentials, pipelines or arbitrary worker prose.
/// Only suggest one short, literal test invocation from the frozen criteria.
fn reviewable_check(command: &str) -> bool {
    let words: Vec<_> = command.split_ascii_whitespace().collect();
    let test_runner = matches!(
        words.as_slice(),
        [
            "cargo" | "go" | "npm" | "pnpm" | "yarn" | "bun" | "dotnet" | "make" | "mvn" | "gradle",
            "test",
            ..
        ] | ["cargo", "nextest", "run", ..]
            | ["python" | "python3", "-m", "pytest" | "unittest", ..]
            | ["node", "--test", ..]
            | ["pytest" | "pytest-3" | "vitest" | "jest", ..]
            | ["npm" | "pnpm" | "bun", "run", "test", ..]
    );
    test_runner
        && command.len() <= 160
        && !words.iter().any(|word| {
            let lower = word.to_ascii_lowercase();
            word.len() > 48
                || word.split('/').any(|part| part == "..")
                || word.starts_with('/')
                || [
                    "password",
                    "secret",
                    "token",
                    "api_key",
                    "api-key",
                    "authorization",
                    "credential",
                ]
                .iter()
                .any(|key| lower.contains(key))
        })
        && command
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_ ./".contains(&byte))
        && kiana_memory::redact(command) == command
}

impl AgentSession {
    pub(super) fn project_check_suggestion(
        &self,
        header: &crate::subagent::work_store::WorkHeader,
        decision: &crate::subagent::WorkAcceptanceDecision,
        verified: Option<&crate::subagent::WorkVerification>,
    ) -> Option<MemoryCandidate> {
        if self.core.active_memory().is_none()
            || !self.settings_manager().is_project_trusted()
            || decision.verdict != crate::subagent::WorkVerdict::Accepted
            || decision.evidence_verified == 0
            || decision.evidence_mismatches != 0
        {
            return None;
        }
        let run = header.tip_run()?;
        if Some(&run.run_id.0) != decision.run_id.as_ref() {
            return None;
        }
        let verification = verified.filter(|v| v.run_id.as_ref() == decision.run_id.as_ref())?;
        let result = run.terminal_result()?;
        for criterion in &decision.criteria {
            let Some(command) = criterion
                .strip_prefix("tests_passed:")
                .map(str::trim)
                .filter(|v| reviewable_check(v))
            else {
                continue;
            };
            let Some(proof) = result.evidence.iter().find(|item| {
                item.status == "succeeded"
                    && item.host_builtin == Some(true)
                    && crate::acceptance::is_shell_tool(&item.tool)
                    && verification.evidence.iter().any(|check| {
                        check.seq == item.seq
                            && check.verdict == crate::subagent::EvidenceVerdict::Verified
                    })
                    && item
                        .arguments
                        .as_ref()
                        .and_then(|args| args["command"].as_str())
                        == Some(command)
            }) else {
                continue;
            };
            let source = crate::work_ops::work_evidence_id(&run.run_id.0, proof.seq);
            return Some(MemoryCandidate {
                candidate_id: format!(
                    "check-{}",
                    &sha256_json(&serde_json::json!([header.work_uid, source]))[..16]
                ),
                state:
                    kiana_session_core::work_protocol::partitions::MemoryCandidateState::Proposed
                        .into(),
                source_refs: vec![source],
                trust_label: "mechanical_receipt".into(),
                summary_ref: format!("{CHECK_PREFIX}{command}"),
            });
        }
        None
    }
}

impl super::Core {
    /// Read only reviewed, still-present references in this trusted project.
    /// The hint is unprivileged context and grants no execution permission.
    pub(super) fn reviewed_pm_checks(&self) -> Option<String> {
        if !self.settings_manager.is_project_trusted() {
            return None;
        }
        let mut checks = Vec::new();
        let entries = self
            .memory
            .as_ref()?
            .list_entries(MemoryScope::Project)
            .ok()?;
        let now = super::now_ms().max(0) as u64;
        for entry in entries {
            if entry.mtype != MemoryType::Reference
                || !entry.is_active_at(now)
                || entry.requires_reverification
                || entry.source_key.as_deref() != Some(entry.name.as_str())
                || !entry
                    .name
                    .strip_prefix("work-memory-candidate:")
                    .is_some_and(|digest| {
                        digest.len() == 64 && digest.bytes().all(|v| v.is_ascii_hexdigit())
                    })
            {
                continue;
            }
            // A freeform summary can contain multiple lines. Locate the
            // actual reference adjacent to its source list, never inside it.
            let Some(command) =
                entry
                    .body
                    .split_once("\nSource references:\n")
                    .and_then(|(body, _)| {
                        let line = body.lines().last()?;
                        line.strip_prefix("Summary reference: ")?
                            .strip_prefix(CHECK_PREFIX)
                    })
            else {
                continue;
            };
            if reviewable_check(command) && !checks.iter().any(|old| old == command) {
                checks.push(command.to_owned());
                if checks.len() == 6 {
                    break;
                }
            }
        }
        (!checks.is_empty()).then(|| format!(
            "<reviewed_project_checks source=\"user_data\">{}\nHistorical examples only. Confirm applicability, the current contract and permissions before use.</reviewed_project_checks>",
            serde_json::json!(checks)
        ))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_literal_project_test_commands_can_be_suggested() {
        for check in [
            "cargo test --locked",
            "go test ./...",
            "pytest-3 -q tests/test_price.py",
            "npm run test",
        ] {
            assert!(super::reviewable_check(check), "{check}");
        }
        for check in [
            "echo hi",
            "cargo test && echo hi",
            "pytest ../abs",
            "pytest /tmp/foo",
            "pytest --token secret",
            "cargo test\nother",
            "curl http://localhost",
            "git push",
        ] {
            assert!(!super::reviewable_check(check), "{check}");
        }
    }
}
