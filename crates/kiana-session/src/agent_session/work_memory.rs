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
        let memory = self.core.memory.as_ref().ok_or_else(|| {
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
