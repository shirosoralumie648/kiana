//! Enumerate the active branch only. Revalidate the leaf and exact turn
//! mapping before restoration so a stale picker cannot restore a later turn.
use super::{AgentSessionFacade, RpcResponse, success_response};
use kiana_session::agent_session::{AgentSession, rewind::RewindMode};
use kiana_session::checkpoint::RestoreUndoFile;
use kiana_session_core::session_manager::SessionEntry;
use serde_json::{Value, json};
use std::collections::HashMap;

pub(super) async fn execute(
    host: &dyn AgentSessionFacade,
    name: &str,
    command: &Value,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let (result, _) = checkpoint_action(&host.agent_session(), name, command).await?;
    Ok(Some(success_response(id, name, Some(result))))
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
                "untracked":preview.skipped_no_ledger, "unsupported":preview.skipped_unsupported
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
                "unsupported":c.map(|r| &r.skipped_unsupported)
            });
            undo = report
                .code
                .map_or_else(Vec::new, |report| report.into_undo_files());
            result
        }
    };
    Ok((result, undo))
}
