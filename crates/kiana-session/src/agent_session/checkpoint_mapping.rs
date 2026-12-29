//! Links checkpoint commits to the user entries that preceded tool execution.

use super::*;
use crate::checkpoint::CheckpointOutcome;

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

fn last_user_entry(branch: &[SessionEntry]) -> Option<&str> {
    branch.iter().rev().find_map(|entry| match entry {
        SessionEntry::Message(entry) if entry.message.role() == "user" => Some(entry.id.as_str()),
        _ => None,
    })
}

fn write_path_scope(
    project: &crate::workspace_confinement::WorkspaceConfinement,
    paths: &[PathBuf],
) -> (bool, bool) {
    // Shell calls can have no statically known write targets. Keep a local
    // snapshot when the command starts in this project.
    let mut has_local = paths.is_empty();
    let mut has_external = false;
    for path in paths {
        if project.contains(path) {
            has_local = true;
        } else {
            has_external = true;
        }
    }
    (has_local, has_external)
}

impl Core {
    pub(super) fn checkpoint_before_mutating_tool(
        &self,
        context: &BeforeToolCallContext,
    ) -> Result<(), String> {
        let Some(continuity) = &self.continuity else {
            return Ok(());
        };
        if continuity.checkpoint_manager().is_none() {
            return Ok(());
        }
        let tool_name = &context.tool_call.name;
        if self.remote_tools.is_some() || !crate::checkpoint::is_mutating_tool(tool_name) {
            return Ok(());
        }

        let workdir = Path::new(&self.cwd);
        let canonical = workdir.canonicalize().map_err(|error| error.to_string())?;
        // Rewind restores the session's project only. Never attach an isolated child
        // workspace's commit or use a local snapshot for a remote project.
        let scope = crate::workspace_confinement::current_workspace_root_override()
            .or_else(crate::workspace_confinement::current_tool_root_override)
            .unwrap_or_else(|| self.permission_project_root());
        let request = self.tool_permission_request(tool_name, context.args.get());
        let in_project = scope.canonicalize().as_deref().ok() == Some(canonical.as_path())
            && request
                .cwd
                .canonicalize()
                .is_ok_and(|cwd| cwd.starts_with(&canonical));
        if !in_project {
            self.warn_checkpoint_scope();
            return Ok(());
        }
        let project = crate::workspace_confinement::WorkspaceConfinement::new(canonical);
        let (has_local_writes, has_external_writes) = write_path_scope(&project, &request.paths);
        if has_external_writes {
            self.warn_checkpoint_scope();
        }
        if !has_local_writes {
            return Ok(());
        }
        self.persist_checkpoint_before_tool(continuity, workdir, &context.tool_call)
    }

    fn warn_checkpoint_scope(&self) {
        self.emit(AgentSessionEvent::HookNotification {
            hook_event: "checkpoint".into(),
            level: "warning".into(),
            message: "这次工具调用涉及当前项目外的路径。回退只能恢复当前项目内有记录的修改。"
                .into(),
        });
    }

    fn persist_checkpoint_before_tool(
        &self,
        continuity: &ContinuityRuntime,
        workdir: &Path,
        tool_call: &kiana_agent_core::types::AgentToolCall,
    ) -> Result<(), String> {
        let (session_id, session_file, leaf_id, branch) = self.with_session(|manager| {
            (
                manager.get_session_id().to_owned(),
                manager.get_session_file().map(str::to_owned),
                manager.get_leaf_id().map(str::to_owned),
                manager.get_branch(None),
            )
        });
        let Some(turn_entry_id) = last_user_entry(&branch) else {
            // Host-initiated tools can run without a user turn to restore.
            return Ok(());
        };
        if branch
            .iter()
            .filter_map(CheckpointMapping::from_entry)
            .any(|mapping| mapping.turn_entry_id == turn_entry_id)
        {
            return Ok(());
        }
        let turn_id = format!(
            "{session_id}:{}:{}",
            self.run_sequence.load(Ordering::SeqCst),
            self.turn_index.load(Ordering::SeqCst)
        );
        let outcome = continuity
            .checkpoint_before_tool(workdir, &turn_id, &tool_call.name)
            .ok_or("工作区快照创建失败。")?;
        let (CheckpointOutcome::Created(metadata) | CheckpointOutcome::Unchanged(metadata)) =
            outcome
        else {
            return Ok(());
        };
        let mapping = CheckpointMapping {
            commit_sha: metadata.commit,
            turn_entry_id: turn_entry_id.to_owned(),
            tool_call_id: tool_call.id.clone(),
            tool_name: tool_call.name.clone(),
            created_at_ms: metadata.last_touch_ms,
            work_id: crate::work_context::active_work_from_entries(&branch),
        };
        // User and assistant tool-call messages have already completed their MessageEnd
        // writes. The custom entry is a child of that same branch, invisible to the model.
        // The writer lease revalidates the owner and parent after refreshing disk state.
        let result = self.with_session_mut(|manager| {
            manager.append_custom_if(CHECKPOINT_CUSTOM_TYPE, mapping.payload(), |current| {
                current.get_session_id() == session_id
                    && current.get_session_file() == session_file.as_deref()
                    && current.get_leaf_id() == leaf_id.as_deref()
            })
        });
        let result = result
            .map_err(|error| error.to_string())
            .and_then(|entry| entry.ok_or_else(|| "会话分支已变化，请重新发起操作。".into()));
        if result.is_err()
            && let Some(checkpoint_manager) = continuity.checkpoint_manager()
        {
            // A failed append cannot make the next tool skip the durable mapping.
            checkpoint_manager.forget_checkpoint_turn(turn_id, metadata.workdir);
        }
        result.map(|_| ())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_confinement::WorkspaceConfinement;

    #[test]
    fn classifies_local_external_mixed_and_unspecified_tool_targets() {
        let fixture = tempfile::tempdir().unwrap();
        let parent = fixture.path().canonicalize().unwrap();
        let cwd = parent.join("project");
        std::fs::create_dir(&cwd).unwrap();
        let project = WorkspaceConfinement::new(cwd.clone());
        let local = cwd.join("local.txt");
        let external = parent.join("external.txt");
        let write = PermissionRequest::from_tool_call(
            "write",
            &serde_json::json!({"path": external}),
            cwd.clone(),
        );
        assert_eq!(write_path_scope(&project, &write.paths), (false, true));

        let patch = format!(
            "*** Begin Patch\n*** Add File: local.txt\n+local\n*** Add File: {}\n+external\n*** End Patch",
            external.display()
        );
        let args = Core::tool_permission_args(
            "apply_patch",
            true,
            serde_json::json!({"patch": patch}),
            None,
        );
        let mixed = PermissionRequest::from_tool_call("apply_patch", &args, cwd);
        assert_eq!(write_path_scope(&project, &mixed.paths), (true, true));
        assert_eq!(write_path_scope(&project, &[local]), (true, false));
        assert_eq!(write_path_scope(&project, &[]), (true, false));
    }
}
