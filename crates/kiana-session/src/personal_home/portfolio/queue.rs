//! Serialize immutable handoff contracts under the portfolio lock.
use super::*;

pub(super) struct Request<'a> {
    pub(super) alias: &'a str,
    pub(super) objective: &'a str,
    pub(super) checks: Vec<String>,
    pub(super) incoming: Option<&'a str>,
    pub(super) after: Vec<String>,
    pub(super) view: Option<&'a DeskView>,
    pub(super) team: Option<AssignedTicket<'a>>,
}

pub(super) fn queue_request(root: &Path, request: Request<'_>) -> Result<String> {
    let Request {
        alias,
        objective,
        checks,
        incoming,
        mut after,
        view,
        team,
    } = request;
    let objective = objective.trim();
    validate_brief(objective, &checks)?;
    after.sort_unstable();
    update(root, |state| {
        let target = dispatch_target(state, alias, &after, view)?;
        if let Some(job) = &team {
            job.check(state, alias)?;
            if let Some(t) = state.tickets.iter().find(|t| t.id == job.id) {
                return if t.assignment.as_ref() == Some(&job.assignment)
                    && t.binding == target
                    && t.objective == objective
                    && t.acceptance_criteria == checks
                    && t.after == after
                {
                    Ok(t.id.clone())
                } else {
                    Err("同一任务已有不同的派工记录。".into())
                };
            }
            state.version = teams::VERSION;
        }
        if let Some(id) = incoming {
            if !valid_offer(id) {
                return Err("Invalid incoming offer ID.".into());
            }
            let consumed = state
                .consumed_offers
                .as_mut()
                .ok_or("Missing offer history.")?;
            if state.tickets.iter().any(|t| t.id == id) || !consumed.insert(id.to_owned()) {
                return Err("This request has already been received. See work portfolio.".into());
            }
        }
        if let Some(ticket) = state.tickets.iter().find(|ticket| {
            ticket.binding == target
                && ticket.state.active()
                && ticket.objective == objective
                && ticket.acceptance_criteria == checks
        }) {
            if ticket.outdated {
                return Err(
                    "An earlier handoff needs a charter review. Cancel it before reissuing.".into(),
                );
            }
            if ticket.after != after {
                return Err("An equivalent handoff already exists with different prerequisites. Review the original.".into());
            }
            if incoming.is_some() || ticket.assignment.is_some() {
                return Err("An equivalent task is already queued or running.".into());
            }
            return Ok(ticket.id.clone());
        }
        if state.tickets.len() == MAX_TICKETS {
            let index = state
                .tickets
                .iter()
                .position(|t| {
                    !t.state.active()
                        && t.state != State::NeedsReview
                        && !after.contains(&t.id)
                        && !state
                            .tickets
                            .iter()
                            .any(|other| other.after.contains(&t.id))
                })
                .ok_or(
                    "The portfolio is full. Resolve existing handoffs before dispatching more.",
                )?;
            state.tickets.remove(index);
        }
        let id = incoming
            .map(str::to_owned)
            .unwrap_or_else(create_session_id);
        let now = timestamp();
        state.tickets.push(Ticket {
            id: id.clone(),
            project: alias.into(),
            binding: target,
            created_at_ms: now,
            updated_at_ms: now,
            objective: objective.into(),
            acceptance_criteria: checks,
            after,
            charter: state.charters.get(alias).map(|c| c.stamp.clone()),
            outdated: false,
            state: State::Queued,
            reserved_run_id: None,
            receipt: None,
            site_check: None,
            assignment: team.map(|job| job.assignment),
        });
        Ok(id)
    })
}
