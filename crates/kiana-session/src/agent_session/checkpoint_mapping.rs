//! Links checkpoint commits to the user entries that preceded tool execution.

use super::*;
use crate::checkpoint::CheckpointMetadata;

pub const CHECKPOINT_CUSTOM_TYPE: &str = "kiana.checkpoint";

/// A version 1 mapping persisted in a session's custom entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointMapping {
    pub commit_sha: String,
    pub turn_entry_id: String,
    pub tool_call_id: String,
    pub tool_name: String,
    pub created_at_ms: u64,
    pub work_id: Option<crate::subagent::WorkId>,
}

impl CheckpointMapping {
    fn from_entry(entry: &SessionEntry) -> Option<Self> {
        let SessionEntry::Custom(entry) = entry else {
            return None;
        };
        if entry.custom_type != CHECKPOINT_CUSTOM_TYPE {
            return None;
        }
        let data = entry.data.as_ref()?.as_object()?;
        if data.get("schemaVersion")?.as_u64()? != 1 {
            return None;
        }
        let text = |key| data.get(key)?.as_str().filter(|value| !value.is_empty());
        let commit_sha = text("commitSha")?;
        if !matches!(commit_sha.len(), 40 | 64)
            || !commit_sha.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return None;
        }
        Some(Self {
            commit_sha: commit_sha.to_owned(),
            turn_entry_id: text("turnEntryId")?.to_owned(),
            tool_call_id: text("toolCallId")?.to_owned(),
            tool_name: text("toolName")?.to_owned(),
            created_at_ms: data.get("createdAtMs")?.as_u64()?,
            work_id: data
                .get("workId")
                .and_then(JsonValue::as_i64)
                .map(crate::subagent::WorkId),
        })
    }

    fn payload(self) -> JsonValue {
        let mut data = serde_json::Map::from_iter([
            ("schemaVersion".to_owned(), 1.into()),
            ("commitSha".to_owned(), self.commit_sha.into()),
            ("turnEntryId".to_owned(), self.turn_entry_id.into()),
            ("toolCallId".to_owned(), self.tool_call_id.into()),
            ("toolName".to_owned(), self.tool_name.into()),
            ("createdAtMs".to_owned(), self.created_at_ms.into()),
        ]);
        if let Some(work_id) = self.work_id {
            data.insert("workId".to_owned(), work_id.0.into());
        }
        JsonValue::Object(data)
    }
}

pub(super) struct PendingCheckpoint {
    session_id: String,
    mapping: CheckpointMapping,
}

impl Core {
    pub(super) fn queue_checkpoint_mapping(
        &self,
        session_id: String,
        metadata: CheckpointMetadata,
        tool_call: &kiana_agent_core::types::AgentToolCall,
    ) {
        let branch = self.branch();
        let Some(turn_entry_id) = branch.iter().rev().find_map(|entry| match entry {
            SessionEntry::Message(entry) if entry.message.role() == "user" => {
                Some(entry.id.clone())
            }
            _ => None,
        }) else {
            return;
        };
        lock(&self.pending_checkpoints).push(PendingCheckpoint {
            session_id,
            mapping: CheckpointMapping {
                commit_sha: metadata.commit,
                turn_entry_id,
                tool_call_id: tool_call.id.clone(),
                tool_name: tool_call.name.clone(),
                created_at_ms: metadata.last_touch_ms,
                work_id: crate::work_context::active_work_from_entries(&branch),
            },
        });
    }

    pub(super) fn flush_checkpoint_mappings(&self) {
        if self.is_streaming_active() || self.side_active() {
            return;
        }
        let pending = std::mem::take(&mut *lock(&self.pending_checkpoints));
        for PendingCheckpoint {
            session_id,
            mapping,
        } in pending
        {
            let result = self.with_session_mut(|manager| {
                if manager.get_session_id() != session_id
                    || manager.get_entry(&mapping.turn_entry_id).is_none()
                {
                    return Ok(());
                }
                // SessionManager writes custom entries through kiana_json::js_object::stringify.
                manager
                    .append_custom_entry(CHECKPOINT_CUSTOM_TYPE, Some(mapping.payload()))
                    .map(|_| ())
            });
            if let Err(error) = result
                && let Some(continuity) = &self.continuity
            {
                continuity.push_diagnostic(format!("checkpoint mapping failed: {error}"));
            }
        }
    }
}

impl AgentSession {
    /// Recognized turn mappings in the current branch, excluding detached history.
    pub fn branch_checkpoint_mappings(&self) -> Vec<CheckpointMapping> {
        self.core.with_session(|manager| {
            manager
                .get_branch(None)
                .iter()
                .filter_map(CheckpointMapping::from_entry)
                .collect()
        })
    }

    /// Read recognized mappings in session append order, including those on older branches.
    pub fn checkpoint_mappings(&self) -> Vec<CheckpointMapping> {
        self.core
            .with_session(SessionManager::get_entries)
            .iter()
            .filter_map(CheckpointMapping::from_entry)
            .collect()
    }
}
