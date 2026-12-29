//! Recover the prompt baseline belonging to the active conversation projection.
use super::*;
use kiana_session_core::session_manager::SessionEntry;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PromptScope {
    Agent,
    Home,
    WorkId(crate::subagent::WorkId),
    WorkUid(String),
}

fn scope_at_marker(entry: &SessionEntry) -> Option<PromptScope> {
    let work = crate::work_context::focus_work_id(entry)?;
    if let Some(id) = work {
        return Some(PromptScope::WorkId(id));
    }
    if let Some(uid) = crate::work_context::focus_work_uid(entry) {
        return Some(PromptScope::WorkUid(uid.to_owned()));
    }
    if crate::work_context::personal_home(std::iter::once(entry)) {
        return Some(PromptScope::Home);
    }
    Some(PromptScope::Agent)
}

fn decode_snapshot(data: Option<&Value>) -> Result<PromptSnapshot, String> {
    let invalid = || "invalid prompt snapshot data".to_string();
    let data = data.filter(|data| data.is_object()).ok_or_else(invalid)?;
    let version = data
        .get("schemaVersion")
        .and_then(Value::as_u64)
        .ok_or_else(invalid)?;
    if version != 1 && version != u64::from(SCHEMA_VERSION) {
        return Err(format!("unsupported schemaVersion {version}"));
    }
    let snapshot = PromptSnapshot::deserialize(data).map_err(|_| invalid())?;
    if snapshot.revision == 0 || snapshot.revision > MAX_PROMPT_REVISION {
        return Err(invalid());
    }
    Ok(snapshot)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BranchGuard {
    scope: PromptScope,
    anchor: Option<String>,
}

pub(super) fn branch_guard(entries: &[SessionEntry]) -> BranchGuard {
    BranchGuard {
        scope: entries
            .iter()
            .filter_map(scope_at_marker)
            .next_back()
            .unwrap_or(PromptScope::Agent),
        anchor: entries.last().map(|entry| entry.id().to_owned()),
    }
}

pub(super) fn guard_matches(entries: &[SessionEntry], guard: &BranchGuard) -> bool {
    let current = branch_guard(entries);
    current.scope == guard.scope
        && guard
            .anchor
            .as_ref()
            .is_some_and(|anchor| entries.iter().any(|entry| entry.id() == anchor.as_str()))
}

pub(super) fn guard_commit_ok(entries: &[SessionEntry], guard: &BranchGuard) -> bool {
    if !guard_matches(entries, guard) {
        return false;
    }
    let start = match &guard.anchor {
        Some(anchor) => match entries
            .iter()
            .position(|entry| entry.id() == anchor.as_str())
        {
            Some(index) => index + 1,
            None => return false,
        },
        None => 0,
    };
    entries[start..].iter().all(|entry| {
        matches!(entry, SessionEntry::Custom(custom)
        if scope_at_marker(entry).is_none()
            && (!custom.custom_type.starts_with("kiana.")
                // This usage receipt is metadata and never enters the model projection.
                || custom.custom_type == crate::agent_session::request_compile::WORK_COMPILE_ENTRY))
    })
}

pub(super) fn select_snapshot(entries: &[SessionEntry]) -> Option<PromptSnapshot> {
    let target = entries
        .iter()
        .filter_map(scope_at_marker)
        .next_back()
        .unwrap_or(PromptScope::Agent);
    let mut scope = PromptScope::Agent;
    let mut best: Option<PromptSnapshot> = None;
    for entry in entries {
        if let Some(next) = scope_at_marker(entry) {
            scope = next;
            continue;
        }
        if scope != target {
            continue;
        }
        let data = match entry {
            SessionEntry::Custom(custom) if custom.custom_type == PROMPT_SNAPSHOT_ENTRY => {
                custom.data.as_ref()
            }
            SessionEntry::CustomMessage(note) if note.custom_type == "kiana.prompt.note.v1" => note
                .details
                .as_ref()
                .and_then(|details| details.get("snapshot"))
                .filter(|value| !value.is_null()),
            _ => None,
        };
        let Some(data) = data else {
            continue;
        };
        match decode_snapshot(Some(data)) {
            Ok(snapshot)
                if best.as_ref().is_none_or(|current| {
                    (snapshot.revision, snapshot.schema_version)
                        >= (current.revision, current.schema_version)
                }) =>
            {
                best = Some(snapshot);
            }
            Ok(_) => {}
            Err(reason) => kiana_core::tracing::warn!(
                target: "kiana::prompt_snapshot",
                "{}: {reason}",
                PROMPT_SNAPSHOT_ENTRY
            ),
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subagent::WorkId;
    use crate::work_context::{ACTIVE_WORK_CUSTOM_TYPE, focus_marker_data};
    use kiana_session_core::session_manager::SessionManager;
    use serde_json::json;

    fn focus(manager: &mut SessionManager, id: Option<WorkId>) {
        manager
            .append_custom_entry(ACTIVE_WORK_CUSTOM_TYPE, Some(focus_marker_data(id)))
            .unwrap();
    }

    fn snapshot(manager: &mut SessionManager, revision: u64, name: &str) {
        manager
            .append_custom_entry(
                PROMPT_SNAPSHOT_ENTRY,
                Some(json!({"schemaVersion": 1, "revision": revision,
                    "sections": [{"name": "mode_contract", "content": name}]})),
            )
            .unwrap();
    }

    #[test]
    fn guard_accepts_non_context_extension_records_but_not_scope_changes() {
        let mut manager = SessionManager::in_memory("/tmp", None, None).unwrap();
        snapshot(&mut manager, 1, "first");
        let guard = branch_guard(&manager.get_branch(None));
        manager
            .append_custom_entry("extension.example", Some(json!({"updated": true})))
            .unwrap();
        assert!(guard_commit_ok(&manager.get_branch(None), &guard));
        focus(&mut manager, Some(WorkId(1)));
        assert!(!guard_commit_ok(&manager.get_branch(None), &guard));
    }

    #[test]
    fn guard_accepts_work_compile_receipt_but_not_other_reserved_records() {
        let mut manager = SessionManager::in_memory("/tmp", None, None).unwrap();
        focus(&mut manager, Some(WorkId(1)));
        let guard = branch_guard(&manager.get_branch(None));
        manager
            .append_custom_entry(
                crate::agent_session::request_compile::WORK_COMPILE_ENTRY,
                Some(json!({"purpose": "MainTurn"})),
            )
            .unwrap();
        let branch = manager.get_branch(None);
        assert!(
            kiana_session_core::session_manager::session_entry_to_context_messages(
                branch.last().unwrap()
            )
            .is_empty()
        );
        assert!(guard_commit_ok(&branch, &guard));
        snapshot(&mut manager, 2, "changed");
        assert!(!guard_commit_ok(&manager.get_branch(None), &guard));
    }

    #[test]
    fn snapshots_follow_focus_even_when_another_scope_has_a_higher_revision() {
        let mut manager = SessionManager::in_memory("/tmp", None, None).unwrap();
        snapshot(&mut manager, 3, "agent");
        focus(&mut manager, Some(WorkId(1)));
        snapshot(&mut manager, 2, "A");
        focus(&mut manager, Some(WorkId(2)));
        snapshot(&mut manager, 9, "B");
        focus(&mut manager, Some(WorkId(1)));
        let selected = select_snapshot(&manager.get_branch(None)).unwrap();
        assert_eq!(selected.sections[0].content, "A");
        focus(&mut manager, None);
        let selected = select_snapshot(&manager.get_branch(None)).unwrap();
        assert_eq!(selected.sections[0].content, "agent");
    }
}
