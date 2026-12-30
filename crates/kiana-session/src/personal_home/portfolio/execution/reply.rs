//! A bounded, local display copy for the person who requested the work.
//! Keep prose out of receipts, account events and automatic PM context.

use super::*;
use crate::subagent::{WorkExecutionEvidence, WorkId, WorkResult, WorkTerminal};
mod changes;
mod confirmation;
pub use confirmation::DeskConfirmation;
mod desk;
mod protection;
use crate::work_context::work_branch_rev;
use crate::work_engine::WorkEngineRecord;
pub use changes::HandoffChange;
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

fn clean_text(raw: &str) -> String {
    let mut text = kiana_core::ansi::strip_ansi(raw);
    text.retain(|ch| {
        matches!(ch, '\n' | '\t')
            || (!ch.is_control() && !matches!(ch,
                '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    });
    text
}

fn display_text(raw: &str) -> (String, bool) {
    let mut text = clean_text(raw);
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
    lookup(session, id, false, false)
        .await?
        .reply
        .ok_or_else(|| MISSING.into())
}

/// Local explicit handoff view can read a completed, unaccepted Run's reply.
pub async fn project_handoff_reply(
    session: &AgentSession,
    id: &str,
) -> std::result::Result<ProjectReply, HandoffReplyUnavailable> {
    ProjectReply::for_result(session, id)
        .await
        .map(|(_, _, reply)| reply)
}

impl ProjectReply {
    /// Project CLI only. Read state and answer together without desk access.
    pub async fn for_result(
        session: &AgentSession,
        id: &str,
    ) -> std::result::Result<(State, WorkLifecycle, Self), HandoffReplyUnavailable> {
        let handoff = lookup(session, id, true, false)
            .await
            .map_err(|_| HandoffReplyUnavailable)?;
        Ok((
            handoff.state,
            handoff.lifecycle,
            handoff.reply.ok_or(HandoffReplyUnavailable)?,
        ))
    }
}

fn readable_states(ticket: State, work: WorkLifecycle, include_unaccepted: bool) -> bool {
    ticket == State::Accepted && work == WorkLifecycle::Accepted
        || include_unaccepted
            && matches!(ticket, State::NeedsReview | State::Failed)
            && matches!(work, WorkLifecycle::Submitted | WorkLifecycle::Rejected)
}

/// Only the verified tip is returned. The optional answer is local display
/// material and can never promote a Run to accepted.
pub struct TerminalHandoff {
    pub project: String,
    pub state: State,
    pub work_uid: String,
    pub lifecycle: WorkLifecycle,
    pub revision: u64,
    pub objective: String,
    pub checks: Vec<String>,
    pub result: Box<WorkResult>,
    pub reply: Option<ProjectReply>,
    pub first_protection_failure: Option<String>,
    pub changes: Vec<HandoffChange>,
}

/// Explicit local terminal action, unavailable to automatic desk projections.
pub async fn terminal_handoff(
    session: &AgentSession,
    id: &str,
) -> std::result::Result<TerminalHandoff, HandoffReplyUnavailable> {
    lookup(session, id, true, true)
        .await
        .map_err(|_| HandoffReplyUnavailable)
}

fn saved_reply(manager: &SessionManager, id: &str) -> Option<ProjectReply> {
    work_branch_rev(manager)
        .find_map(|entry| {
            let SessionEntry::Custom(tag) = entry else {
                return None;
            };
            if tag.custom_type != ENTRY {
                return None;
            }
            let data = tag.data.as_ref()?;
            (data["id"] == id).then(|| serde_json::from_value::<ProjectReply>(data.clone()).ok())
        })
        .flatten()
}

// In a migrated Work the current ledger pins the terminal Run. The
// legacy projection only supplies its evidence, never its identity.
fn projected(row: &WorkEngineRecord, owner: &str, receipt: &Receipt) -> Option<WorkHeader> {
    if row.uid.0 != receipt.work_uid
        || !row.is_writable_by(owner)
        || row.current.as_ref().is_some_and(|current| {
            current.run_terminal.as_ref().map(|r| r.run_id.0.as_str()) != receipt.run_id.as_deref()
        })
    {
        return None;
    }
    row.projected_header()
}

fn verified_tip<'a>(
    work: &'a WorkHeader,
    owner: &str,
    ticket: &Ticket,
    view: &Portfolio,
    include_unaccepted: bool,
    allow_desk: bool,
) -> Result<(&'a crate::subagent::WorkRecord, &'a WorkResult)> {
    let prior = ticket.receipt.as_ref().ok_or(MISSING)?;
    use crate::work_d0::control::manual_acceptance::{
        has_manual_review_contract, is_manual_review_criterion,
    };
    let manual = has_manual_review_contract(work);
    let expected_checks = ticket
        .acceptance_criteria
        .iter()
        .filter(|c| !manual || !is_manual_review_criterion(c));
    let run = work.tip_run().ok_or(MISSING)?;
    let terminal = run.terminal_result().ok_or(MISSING)?;
    if work.work_id.0 != prior.work_id
        || work.work_uid != prior.work_uid
        || !work.is_writable_by(owner)
        || !(readable_states(ticket.state, work.state, include_unaccepted)
            || allow_desk
                && ticket.state == State::AcceptedManual
                && work.state == WorkLifecycle::Submitted)
        || work.active_run_id.is_some()
        || prior.lifecycle != work.state.as_str()
        || prior.progress.as_ref().map(|p| p.revision) != Some(work.revision)
        || prior.run_id.as_deref() != Some(run.run_id.0.as_str())
        || run.parent_session_id != owner
        || run.work_id != work.work_id
        || run.request.work_id != work.work_id
        || run.request.run_id != run.run_id
        || !run.request.acceptance_criteria.iter().eq(expected_checks)
        || terminal.work_id != work.work_id
        || terminal.run_id.as_ref() != Some(&run.run_id)
        || !same_contract(ticket, view.charters.get(&ticket.project), work)
    {
        return Err(MISSING.into());
    }
    Ok((run, terminal))
}

async fn lookup(
    session: &AgentSession,
    id: &str,
    include_unaccepted: bool,
    allow_desk: bool,
) -> Result<TerminalHandoff> {
    if !session.on_pm_home()
        || session.is_streaming()
        || session.is_compacting()
        || session.durable_work_store().is_none()
    {
        return Err(MISSING.into());
    }
    let (root, cwd) = project(session)?;
    let view = projection::snapshot(&root)?;
    let ticket = view
        .tickets
        .iter()
        .find(|t| {
            t.id == id
                && (t.state == State::Accepted
                    || include_unaccepted && matches!(t.state, State::NeedsReview | State::Failed)
                    || allow_desk && t.state == State::AcceptedManual)
                && !t.outdated
                && view.projects.get(&t.project) == Some(&t.binding)
        })
        .ok_or(MISSING)?;
    let prior = ticket.receipt.as_ref().ok_or(MISSING)?;
    let local = binding(&cwd)? == ticket.binding;
    let (owner, work, saved, first_protection_failure) = if local {
        let row = session
            .work_engine()
            .status_id(WorkId(prior.work_id))
            .await
            .map_err(|_| MISSING)?;
        let work = projected(&row, &session.session_id(), prior).ok_or(MISSING)?;
        let (reply, failure) = session.with_session_manager_mut(|manager| {
            let failure = if allow_desk {
                protection::failure(manager, &work, ticket)
            } else {
                None
            };
            (saved_reply(manager, id), failure)
        });
        (session.session_id(), work, reply, failure)
    } else if allow_desk {
        Box::pin(desk::read(session, &root, ticket)).await?
    } else {
        return Err(MISSING.into());
    };
    let (run, terminal) =
        verified_tip(&work, &owner, ticket, &view, include_unaccepted, allow_desk)?;
    let reply = saved.filter(|reply| {
        (matches!(&terminal.terminal, WorkTerminal::Success { .. })
            || ticket.state != State::Accepted
                && terminal.execution == Some(WorkExecutionEvidence::Completed))
            && reply.id == ticket.id
            && reply.project == ticket.project
            && reply.work_uid == work.work_uid
            && reply.work_id == work.work_id.0
            && reply.run_id == run.run_id.0
            && reply.revision == work.revision
            && !reply.text.trim().is_empty()
            && reply.text.len() <= LIMIT
            && display_text(&reply.text).0 == reply.text
    });
    let changes = if allow_desk {
        let path = if local {
            cwd.clone()
        } else {
            terminal_location(&root, &ticket.project)?
        };
        changes::collect(session, &root, &path, &work, run, terminal)
    } else {
        Vec::new()
    };
    let current = projection::snapshot(&root)?;
    if project(session)? != (root, cwd.clone())
        || local && (binding(&cwd)? != ticket.binding || owner != session.session_id())
        || view.profile != current.profile
        || current.projects.get(&ticket.project) != Some(&ticket.binding)
        || !current.tickets.contains(ticket)
    {
        return Err(MISSING.into());
    }
    Ok(TerminalHandoff {
        project: ticket.project.clone(),
        state: ticket.state,
        result: Box::new(terminal.clone()),
        reply,
        work_uid: work.work_uid,
        lifecycle: work.state,
        revision: work.revision,
        objective: work.objective,
        checks: work.acceptance_criteria,
        first_protection_failure,
        changes,
    })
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
