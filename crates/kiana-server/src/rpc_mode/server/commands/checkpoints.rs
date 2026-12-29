//! Enumerate the active branch only. Revalidate the leaf and exact turn
//! mapping before restoration so a stale picker cannot restore a later turn.
use super::{AgentSessionFacade, RpcResponse, success_response};
use kiana_session::agent_session::{AgentSession, rewind::RewindMode};
use kiana_session::checkpoint::{RestoreUndoFile, apply_restore_undo_report};
use kiana_session_core::session_manager::SessionEntry;
use serde_json::{Value, json};
use std::collections::HashMap;

pub(crate) struct CheckpointUndo {
    pub id: String,
    pub session: String,
    pub previous_leaf: Option<String>,
    pub conversation: bool,
    pub files: Vec<RestoreUndoFile>,
    pub rewind_leaf: Option<String>,
}

pub(crate) type CheckpointUndoSlot = std::sync::Mutex<Option<CheckpointUndo>>;

pub(super) async fn execute(
    host: &dyn AgentSessionFacade,
    slot: &CheckpointUndoSlot,
    name: &str,
    command: &Value,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let session = host.agent_session();
    if name == "undo_checkpoint" {
        let result = undo_checkpoint(&session, slot, command).await?;
        return Ok(Some(success_response(id, name, Some(result))));
    }
    // Capture the leaf before the action runs. A conversation rewind moves the leaf
    // during `checkpoint_action`, and undo has to branch back to the leaf from before.
    let previous_leaf = session.session_manager().get_leaf_id().map(str::to_owned);
    let (mut result, undo) = checkpoint_action(&session, name, command).await?;
    let mut saved = lock_slot(slot);
    if name == "restore_checkpoint" && result["cancelled"] != true {
        let conversation = result["conversation"] == true;
        if conversation || !undo.is_empty() {
            let rewind_leaf = session.session_manager().get_leaf_id().map(str::to_owned);
            result["canUndo"] = json!(true);
            result["undoId"] = json!(uuid::Uuid::new_v4().to_string());
            *saved = Some(CheckpointUndo {
                id: result["undoId"].as_str().unwrap_or_default().to_owned(),
                session: session.session_id(),
                previous_leaf,
                conversation,
                files: undo,
                rewind_leaf,
            });
        }
    }
    if name == "list_checkpoints" {
        let manager = session.session_manager();
        let leaf = manager.get_leaf_id();
        let current = saved.as_ref().filter(|state| {
            state.session == session.session_id() && state.rewind_leaf.as_deref() == leaf
        });
        result["canUndo"] = json!(current.is_some());
        result["undoId"] = json!(current.map(|state| state.id.as_str()));
    }
    Ok(Some(success_response(id, name, Some(result))))
}

async fn undo_checkpoint(
    session: &AgentSession,
    slot: &CheckpointUndoSlot,
    command: &Value,
) -> Result<Value, String> {
    if session.active_work().is_some() || session.on_pm_home() {
        return Err("请在独立的 Agent 项目会话中回退。".into());
    }
    let manager = session.session_manager();
    let leaf = manager.get_leaf_id();
    if command
        .get("expectedLeafId")
        .is_some_and(|v| v.as_str() != leaf)
        || command
            .get("sessionId")
            .is_some_and(|v| v.as_str() != Some(session.session_id().as_str()))
    {
        return Err("当前对话已经变化，请重新选择回退点。".into());
    }
    let mut saved = lock_slot(slot);
    let undo_id = command["undoId"].as_str();
    let state = saved
        .as_mut()
        .filter(|state| {
            state.session == session.session_id()
                && state.rewind_leaf.as_deref() == leaf
                && state.id.as_str() == undo_id.unwrap_or_default()
        })
        .ok_or("这次撤销已经不能撤回了，请重新选择回退点。")?;
    if session.is_streaming() {
        return Err("对话正在进行，请稍后再撤回。".into());
    }
    if state.conversation {
        session
            .undo_rewind_conversation(leaf, state.previous_leaf.as_deref())
            .map_err(|e| e.to_string())?;
    }
    let code = !state.files.is_empty();
    let report = match apply_restore_undo_report(session.cwd(), &mut state.files) {
        Ok(report) => report,
        Err(error) => {
            if state.conversation {
                let _ = session.undo_rewind_conversation(state.previous_leaf.as_deref(), leaf);
            }
            return Err(error.to_string());
        }
    };
    let conversation = state.conversation;
    *saved = None;
    Ok(json!({
        "restored": report.restored,
        "retainedOriginals": retained_originals(&report.retained_originals),
        "code": code,
        "conversation": conversation,
    }))
}

fn lock_slot(slot: &CheckpointUndoSlot) -> std::sync::MutexGuard<'_, Option<CheckpointUndo>> {
    slot.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn details(value: Option<&Vec<kiana_session::checkpoint::SkippedFileDetail>>) -> Vec<Value> {
    value
        .into_iter()
        .flatten()
        .map(|d| json!({"path": d.path, "reason": d.reason}))
        .collect()
}

pub(crate) async fn checkpoint_action(
    session: &AgentSession,
    name: &str,
    command: &Value,
) -> Result<(Value, Vec<RestoreUndoFile>), String> {
    if session.active_work().is_some() || session.on_pm_home() {
        return Err("请在独立的 Agent 项目会话中回退。".into());
    }
    let manager = session.session_manager();
    let leaf = manager.get_leaf_id();
    if command
        .get("expectedLeafId")
        .is_some_and(|v| v.as_str() != leaf)
        || command
            .get("sessionId")
            .is_some_and(|v| v.as_str() != Some(session.session_id().as_str()))
    {
        return Err("当前对话已经变化，请重新选择回退点。".into());
    }
    let mappings = session.branch_checkpoint_mappings();
    let mut undo = Vec::new();
    let result = if name == "list_checkpoints" {
        list_points(session, manager.as_ref(), leaf, &mappings)
    } else {
        let entry = command["entryId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("缺少 entryId")?;
        let mode = match (name, command["mode"].as_str()) {
            ("preview_checkpoint", _) | ("restore_checkpoint", Some("code")) => {
                RewindMode::CodeOnly
            }
            ("restore_checkpoint", Some("conversation")) => RewindMode::ConversationOnly,
            ("restore_checkpoint", Some("both")) => RewindMode::CodeAndConversation,
            _ => return Err("回退范围应选 code、conversation 或 both。".into()),
        };
        // The historical code-only API can fall back to the newest snapshot.
        // A picker must never do this for a different turn.
        if mode != RewindMode::ConversationOnly {
            let mapping = mappings
                .iter()
                .find(|m| m.turn_entry_id == entry)
                .filter(|m| m.work_id.is_none())
                .ok_or("该轮没有代码检查点，只能回退对话。")?;
            if command
                .get("checkpoint")
                .is_some_and(|v| v.as_str() != Some(&mapping.commit_sha))
            {
                return Err("所选检查点已失效，请重新选择。".into());
            }
        }
        if name == "preview_checkpoint" {
            let preview = session.preview_rewind(entry).map_err(|e| e.to_string())?;
            json!({
                "affected":preview.affected_files, "userEdits":preview.skipped_user_edits,
                "untracked":preview.skipped_no_ledger, "unsupported":preview.skipped_unsupported,
                "unrestored":details(Some(&preview.skipped_details))
            })
        } else {
            let report = session
                .rewind(entry, mode)
                .await
                .map_err(|e| e.to_string())?;
            let c = report.code.as_ref();
            let cancelled = report.conversation.as_ref().is_some_and(|r| r.cancelled);
            let result = json!({
                "entryId":entry, "cancelled":cancelled,
                "conversation":report.conversation.is_some() && !cancelled,
                "restored":c.map(|r| &r.restored),
                "userEdits":c.map(|r| &r.skipped_user_edits),
                "untracked":c.map(|r| &r.skipped_no_ledger),
                "unsupported":c.map(|r| &r.skipped_unsupported),
                "unrestored":details(c.map(|r| &r.skipped_details)),
                "retainedOriginals": c.map(|r| retained_originals(&r.retained_originals))
            });
            undo = report
                .code
                .map_or_else(Vec::new, |report| report.into_undo_files());
            result
        }
    };
    Ok((result, undo))
}

fn list_points(
    session: &AgentSession,
    manager: &dyn kiana_session_core::session_manager::ReadonlySessionManager,
    leaf: Option<&str>,
    mappings: &[kiana_session::agent_session::checkpoint_mapping::CheckpointMapping],
) -> Value {
    let mut text: HashMap<_, _> = session
        .get_user_messages_for_forking()
        .into_iter()
        .collect();
    let mut points = Vec::new();
    for item in manager.get_branch(None).into_iter().rev() {
        let SessionEntry::Message(entry) = item else {
            continue;
        };
        if entry.message.role() != "user" {
            continue;
        }
        let checkpoint = mappings
            .iter()
            .find(|m| m.turn_entry_id == entry.id && m.work_id.is_none());
        let title = text
            .remove(&entry.id)
            .unwrap_or_default()
            .chars()
            .take(160)
            .collect::<String>();
        points.push(json!({
            "entryId":entry.id, "text":title, "timestamp":entry.timestamp,
            "checkpoint":checkpoint.map(|m| &m.commit_sha),
        }));
    }
    json!({"sessionId":session.session_id(), "leafId":leaf, "points":points})
}

fn retained_originals(items: &[kiana_session::checkpoint::RetainedOriginal]) -> Vec<Value> {
    items
        .iter()
        .map(|item| {
            json!({
                "path": item.path,
                "recoveryPath": item.recovery_path,
            })
        })
        .collect()
}
