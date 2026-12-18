//! Project PM continuity across different Works. Only an active handoff can
//! select predecessors. Prior conversation, goals, tool output and paths stay
//! out of the planning request. Cross-project edges convey readiness only.
use super::*;
use crate::subagent::work_store::WorkHeader;
use serde_json::{Value, json};

fn status(ticket: &Ticket, checkout: Option<&str>) -> Option<Value> {
    let r = ticket.receipt.as_ref()?;
    let progress = r.progress.as_ref();
    let version = progress.and_then(|p| p.workspace_revision.as_deref());
    let matches = version
        .filter(|revision| !revision.ends_with("+dirty"))
        .zip(checkout)
        .map(|(then, now)| then == now);
    Some(json!({
        "workId":r.work_id, "state":ticket.state, "phase":r.phase, "evidence":r.evidence,
        "revision":progress.map(|p|p.revision), "checks":progress.and_then(|p|p.checks),
        "blocker":progress.and_then(|p|p.blocker), "checkoutMatches":matches,
    }))
}

/// A recent result is historical evidence only. It must never satisfy the
/// current assignment's acceptance criteria, even for an identical checkout.
pub(crate) fn planning_context(
    manager: &SessionManager,
    header: &WorkHeader,
    checkout: Option<&str>,
) -> Option<Value> {
    let root = session_root(manager)?;
    let target = binding(Path::new(manager.get_cwd())).ok()?;
    let view = projection::snapshot(&root).ok()?;
    let position = view.tickets.iter().position(|ticket| {
        !ticket.outdated
            && ticket.binding == target
            && ticket.state == State::Running
            && ticket
                .receipt
                .as_ref()
                .is_some_and(|r| r.work_uid == header.work_uid && r.work_id == header.work_id.0)
    })?;
    let current = &view.tickets[position];
    let earlier = &view.tickets[..position];
    let mut prerequisites = Vec::new();
    let mut external = 0;
    let mut recent = Vec::new();
    for prior in earlier.iter().rev().filter(|t| !t.outdated) {
        if current.after.contains(&prior.id) {
            if prior.state != State::Accepted {
                return None;
            }
            if prior.binding != target {
                external += 1;
            } else {
                prerequisites.push(status(prior, checkout)?);
            }
        } else if recent.len() < 3
            && current.charter.is_some()
            && current.charter == prior.charter
            && prior.binding == target
            && matches!(
                prior.state,
                State::NeedsReview | State::Accepted | State::Failed
            )
            && let Some(row) = status(prior, checkout)
        {
            recent.push(row);
        }
    }
    if prerequisites.len() + external != current.after.len()
        || (current.charter.is_none() && current.after.is_empty())
    {
        return None;
    }
    Some(json!({
        "charter": current.charter,
        "localPrerequisites":prerequisites, "externalAcceptedCount":external,
        "recentWithinCharter":recent,
    }))
}
