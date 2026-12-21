use super::*;

// Only project fields already persisted in the reviewed handoff. An assignment
// names a team member; an unassigned project is not evidence of a route.
fn routing(ticket: &Ticket) -> Option<Value> {
    if ticket.outdated {
        return None;
    }
    let assignment = ticket.assignment.as_ref()?;
    let member: String = assignment
        .member
        .chars()
        .filter(|ch| !ch.is_control() && !matches!(*ch, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'))
        .collect();
    let member = member.trim();
    if member.is_empty() {
        return None;
    }
    Some(json!({"decision": format!("团队派工给 {member}")}))
}

// A worker's check results are not the independent ledger verdict. Require a
// recorded run and matching lifecycle, and do not present superseded contracts
// as the current verdict. Old receipts lacking a run stay unknown.
fn acceptance(ticket: &Ticket) -> Option<Value> {
    if ticket.outdated {
        return None;
    }
    let receipt = ticket.receipt.as_ref()?;
    receipt.run_id.as_ref().filter(|id| !id.is_empty())?;
    let status = match (ticket.state, receipt.lifecycle.as_str()) {
        (State::Accepted, "accepted") => "accepted",
        (State::NeedsReview, "rejected") => "rejected",
        _ => return None,
    };
    Some(json!({"status": status}))
}

pub(super) fn attach(value: &mut Value, ticket: &Ticket) {
    if let Some(route) = routing(ticket) {
        value["routing"] = route;
    }
    if let Some(verdict) = acceptance(ticket) {
        value["acceptance"] = verdict;
    }
}

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;
