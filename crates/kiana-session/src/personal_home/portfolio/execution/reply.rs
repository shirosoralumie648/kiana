//! A bounded, local display copy for the person who requested the work.
//! Keep prose out of receipts, account events and automatic PM context.

use super::*;
use crate::subagent::{WorkId, WorkTerminal};
use crate::work_context::work_branch_rev;
use kiana_session_core::session_manager::SessionEntry;

const ENTRY: &str = "kiana.work.handoff_reply.v1";
const LIMIT: usize = 8192;
const MISSING: &str = "无法确认这份已验收委托的原始答复。请核对项目、Work 和执行记录。";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectReply {
    pub id: String,
    pub project: String,
    pub work_id: i64,
    pub work_uid: String,
    pub run_id: String,
    pub revision: u64,
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, thiserror::Error)]
#[error("无法确认这份工单的原始答复，请核对项目和执行记录。")]
pub struct HandoffReplyUnavailable;

fn display_text(raw: &str) -> (String, bool) {
    let mut text = kiana_core::ansi::strip_ansi(raw);
    text.retain(|ch| {
        matches!(ch, '\n' | '\t')
            || (!ch.is_control() && !matches!(ch,
                '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    });
    let truncated = text.len() > LIMIT;
    if truncated {
        text.truncate(text.floor_char_boundary(LIMIT));
    }
    (text, truncated)
}

pub(super) fn save(session: &AgentSession, ticket: &Ticket, work: &WorkHeader, raw: &str) {
    let Some(run) = work.tip_run() else { return };
    if ticket.reserved_run_id.as_deref() != Some(run.run_id.0.as_str()) {
        return;
    }
    let (text, truncated) = display_text(raw);
    if text.trim().is_empty() {
        return;
    }
    let reply = ProjectReply {
        id: ticket.id.clone(),
        project: ticket.project.clone(),
        work_id: work.work_id.0,
        work_uid: work.work_uid.clone(),
        run_id: run.run_id.0.clone(),
        revision: work.revision,
        text,
        truncated,
    };
    // This is private project data. No client event, task message, log or
    // conversation entry containing the answer goes to the personal desk.
    let written = session.with_session_manager_mut(|manager| {
        work.is_writable_by(manager.get_session_id())
            && manager
                .append_custom_entry(ENTRY, Some(serde_json::json!(reply)))
                .is_ok()
    });
    if !written {
        session.record_continuity_diagnostic("Project reply unavailable.".to_owned());
    }
}

/// Local, explicit lookup only. A missing reply must never fall back to any
/// other answer on the branch, even when the objective or alias is reused.
pub async fn project_reply(session: &AgentSession, id: &str) -> Result<ProjectReply> {
    lookup(session, id, false).await
}

/// Local explicit handoff view can read a completed, unaccepted Run's reply.
pub async fn project_handoff_reply(
    session: &AgentSession,
    id: &str,
) -> std::result::Result<ProjectReply, HandoffReplyUnavailable> {
    lookup(session, id, true)
        .await
        .map_err(|_| HandoffReplyUnavailable)
}

fn readable_states(ticket: State, work: WorkLifecycle, include_unaccepted: bool) -> bool {
    ticket == State::Accepted && work == WorkLifecycle::Accepted
        || include_unaccepted
            && matches!(ticket, State::NeedsReview | State::Failed)
            && matches!(work, WorkLifecycle::Submitted | WorkLifecycle::Rejected)
}

async fn lookup(
    session: &AgentSession,
    id: &str,
    include_unaccepted: bool,
) -> Result<ProjectReply> {
    if !session.on_pm_home()
        || session.is_streaming()
        || session.is_compacting()
        || session.durable_work_store().is_none()
    {
        return Err(MISSING.into());
    }
    let (root, cwd) = project(session)?;
    let target = binding(&cwd)?;
    let view = projection::snapshot(&root)?;
    let ticket = view
        .tickets
        .iter()
        .find(|t| {
            t.id == id
                && (t.state == State::Accepted
                    || include_unaccepted && matches!(t.state, State::NeedsReview | State::Failed))
                && t.binding == target
                && !t.outdated
                && view.projects.get(&t.project) == Some(&target)
        })
        .ok_or(MISSING)?;
    let prior = ticket.receipt.as_ref().ok_or(MISSING)?;
    let work = session
        .work_engine()
        .status(WorkId(prior.work_id))
        .await
        .map_err(|_| MISSING)?;
    let run = work.tip_run().ok_or(MISSING)?;
    let terminal = run.terminal_result().ok_or(MISSING)?;
    if work.work_uid != prior.work_uid
        || !work.is_writable_by(&session.session_id())
        || !readable_states(ticket.state, work.state, include_unaccepted)
        || work.active_run_id.is_some()
        || prior.lifecycle != work.state.as_str()
        || prior.progress.as_ref().map(|p| p.revision) != Some(work.revision)
        || prior.run_id.as_deref() != Some(run.run_id.0.as_str())
        || terminal.work_id != work.work_id
        || terminal.run_id.as_ref() != Some(&run.run_id)
        || !matches!(&terminal.terminal, WorkTerminal::Success { .. })
        || !same_contract(ticket, view.charters.get(&ticket.project), &work)
    {
        return Err(MISSING.into());
    }
    let reply = session
        .with_session_manager_mut(|manager| {
            work_branch_rev(manager)
                .find_map(|entry| {
                    let SessionEntry::Custom(tag) = entry else {
                        return None;
                    };
                    if tag.custom_type != ENTRY {
                        return None;
                    }
                    let data = tag.data.as_ref()?;
                    (data["id"] == id)
                        .then(|| serde_json::from_value::<ProjectReply>(data.clone()).ok())
                })
                .flatten()
        })
        .ok_or(MISSING)?;
    let current = projection::snapshot(&root)?;
    if reply.id != ticket.id
        || reply.project != ticket.project
        || reply.work_uid != work.work_uid
        || reply.work_id != work.work_id.0
        || reply.run_id != run.run_id.0
        || reply.revision != work.revision
        || reply.text.trim().is_empty()
        || reply.text.len() > LIMIT
        || display_text(&reply.text).0 != reply.text
        || binding(&cwd)? != target
        || view.profile != current.profile
        || current.projects.get(&ticket.project) != Some(&target)
        || !current.tickets.contains(ticket)
    {
        return Err(MISSING.into());
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reply_keeps_lines_but_strips_control_sequences_and_caps_utf8() {
        assert_eq!(
            display_text("\x1b[31m42\x1b[0m\n\t茶\u{202e}室\0"),
            ("42\n\t茶室".into(), false)
        );
        let (text, cut) = display_text(&format!("{}水", "x".repeat(LIMIT - 1)));
        assert_eq!(text, "x".repeat(LIMIT - 1));
        assert!(cut);
    }

    #[test]
    fn unaccepted_replies_are_only_available_in_the_explicit_handoff_view() {
        assert!(readable_states(
            State::Accepted,
            WorkLifecycle::Accepted,
            false
        ));
        assert!(!readable_states(
            State::NeedsReview,
            WorkLifecycle::Submitted,
            false
        ));
        assert!(readable_states(
            State::NeedsReview,
            WorkLifecycle::Submitted,
            true
        ));
        assert!(readable_states(
            State::Failed,
            WorkLifecycle::Rejected,
            true
        ));
        assert!(!readable_states(
            State::Failed,
            WorkLifecycle::Running,
            true
        ));
        assert!(!readable_states(
            State::NeedsReview,
            WorkLifecycle::Accepted,
            true
        ));
    }
}

#[cfg(test)]
mod storage_fixture;
