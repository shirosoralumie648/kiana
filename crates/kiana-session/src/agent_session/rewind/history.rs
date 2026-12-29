//! Select the private tool evidence from the portion of the active branch being rewound.

use super::*;
use crate::agent_session::checkpoint_mapping::CheckpointMapping;
use crate::checkpoint::history::RestoreHistory;

impl AgentSession {
    pub(super) fn rewind_history(
        &self,
        turn_entry_id: &str,
    ) -> Result<Option<RestoreHistory>, RewindError> {
        let (session, dispatches) = self.core.with_session(|manager| {
            let dispatches: Vec<_> = manager
                .get_branch(None)
                .into_iter()
                .skip_while(|entry| entry.id() != turn_entry_id)
                .filter_map(|entry| {
                    let SessionEntry::Custom(entry) = entry else {
                        return None;
                    };
                    if entry.custom_type != interruption::TOOL_DISPATCH {
                        return None;
                    }
                    let data = entry.data.as_ref()?;
                    crate::checkpoint::is_mutating_tool(data.get("tool")?.as_str()?).then(|| {
                        data.get("restoreEvidenceV1")
                            .and_then(JsonValue::as_str)
                            .map(str::to_owned)
                    })
                })
                .collect();
            (manager.get_session_id().to_owned(), dispatches)
        });
        if !dispatches.iter().any(Option::is_some) {
            return Ok(None);
        }
        let manager = self
            .checkpoint_manager()
            .ok_or(RewindError::CheckpointsDisabled)?;
        Ok(Some(manager.load_tool_history(
            Path::new(&self.core.cwd),
            &session,
            &dispatches,
        )?))
    }

    pub(super) fn rewind_code(
        &self,
        turn_entry_id: &str,
        mode: RewindMode,
        mapping: Option<&CheckpointMapping>,
    ) -> Result<(RestoreReport, Option<&'static str>), RewindError> {
        let (code, warning) = match mapping {
            Some(mapping) => {
                let history = self.rewind_history(turn_entry_id)?;
                (
                    self.restore_checkpoint_with_history(&mapping.commit_sha, history.as_ref())?,
                    None,
                )
            }
            None if mode == RewindMode::CodeOnly => {
                (self.restore_checkpoint()?, Some(REWIND_NO_MAPPING_WARNING))
            }
            None => return Err(RewindError::MissingMapping(turn_entry_id.to_owned())),
        };
        Ok((code.ok_or(RewindError::CheckpointsDisabled)?, warning))
    }
    pub(in crate::agent_session) fn restore_checkpoint_with_history(
        &self,
        prefix: &str,
        history: Option<&crate::checkpoint::history::RestoreHistory>,
    ) -> Result<Option<crate::checkpoint::RestoreReport>, RewindError> {
        self.check_rewind_ready()?;
        let Some(manager) = self.checkpoint_manager() else {
            return Ok(None);
        };
        let workdir = Path::new(&self.core.cwd);
        let checkpoint = manager.resolve_checkpoint(workdir, prefix)?;
        let mut report = if let Some(history) = history {
            manager.restore_branch(workdir, &checkpoint.commit_sha, history, false)?
        } else {
            let ledger = manager.ledger(workdir)?;
            manager.restore(workdir, Some(&checkpoint.commit_sha), &ledger)?
        };
        report.checkpoint.commit = checkpoint.commit_sha;
        report.checkpoint.tree = checkpoint.tree_sha;
        report.checkpoint.last_touch_ms = checkpoint.created_at_ms;
        report.checkpoint.snapshots = checkpoint.snapshots;
        Ok(Some(report))
    }
}
