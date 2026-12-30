//! Serialize immutable handoff contracts under the portfolio lock.
use super::*;

pub(super) struct Request<'a> {
    pub(super) delivery: Option<plan::Delivery>,
    pub(super) device: Option<DeviceScope>,
    pub(super) alias: &'a str,
    pub(super) objective: &'a str,
    pub(super) checks: Vec<String>,
    pub(super) incoming: Option<&'a str>,
    pub(super) after: Vec<String>,
    pub(super) view: Option<&'a DeskView>,
    pub(super) team: Option<AssignedTicket<'a>>,
    pub(super) origin: Vec<Quote>,
}

pub(super) fn queue_request(root: &Path, request: Request<'_>) -> Result<String> {
    update(root, |state| enqueue_locked(state, request))
}

pub(super) fn enqueue_locked(state: &mut Portfolio, request: Request<'_>) -> Result<String> {
    let Request {
        alias,
        objective,
        checks,
        incoming,
        delivery,
        mut after,
        view,
        team,
        device,
        mut origin,
    } = request;
    let objective = objective.trim();
    validate_brief(objective, &checks)?;
    if !origin.is_empty() && !origin.iter().all(Quote::valid) {
        return Err("Invalid origin quote.".into());
    }
    after.sort_unstable();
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
        state.version = state.version.max(teams::VERSION);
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
    if let Some(id) = merge_active_ticket(
        state,
        &MergeTicket {
            target: &target,
            objective,
            checks: &checks,
            delivery: delivery.as_ref(),
            after: &after,
            incoming,
        },
        &mut origin,
    )? {
        return Ok(id);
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
            .ok_or("The portfolio is full. Resolve existing handoffs before dispatching more.")?;
        state.tickets.remove(index);
    }
    let id = incoming
        .map(str::to_owned)
        .unwrap_or_else(create_session_id);
    if !origin.is_empty() {
        state.version = state.version.max(origin::VERSION);
    }
    let now = timestamp();
    state.tickets.push(Ticket {
        id: id.clone(),
        project: alias.into(),
        binding: target,
        created_at_ms: now,
        updated_at_ms: now,
        objective: objective.into(),
        acceptance_criteria: checks,
        objective_item: None,
        check_items: Vec::new(),
        opinions: Vec::new(),
        origin,
        delivery,
        after,
        charter: state.charters.get(alias).map(|c| c.stamp.clone()),
        outdated: false,
        state: State::Queued,
        reserved_run_id: None,
        receipt: None,
        receipt_history: Vec::new(),
        site_check: None,
        device,
        assignment: team.map(|job| job.assignment),
    });
    Ok(id)
}

struct MergeTicket<'a> {
    target: &'a str,
    objective: &'a str,
    checks: &'a [String],
    delivery: Option<&'a plan::Delivery>,
    after: &'a [String],
    incoming: Option<&'a str>,
}

fn merge_active_ticket(
    state: &mut Portfolio,
    candidate: &MergeTicket<'_>,
    origin: &mut Vec<Quote>,
) -> Result<Option<String>> {
    let target = candidate.target;
    let objective = candidate.objective;
    let checks = candidate.checks;
    let delivery = candidate.delivery;
    let after = candidate.after;
    let incoming = candidate.incoming;
    let Some(index) = state.tickets.iter().position(|ticket| {
        ticket.binding == target
            && ticket.state.active()
            && ticket.objective == objective
            && ticket.acceptance_criteria.as_slice() == checks
            && ticket.delivery.as_ref() == delivery
    }) else {
        return Ok(None);
    };
    let (id, changed) = {
        let ticket = &mut state.tickets[index];
        if ticket.outdated {
            return Err(
                "An earlier handoff needs a charter review. Cancel it before reissuing.".into(),
            );
        }
        if ticket.after.as_slice() != after {
            return Err("An equivalent handoff already exists with different prerequisites. Review the original.".into());
        }
        if incoming.is_some() || ticket.assignment.is_some() {
            return Err("An equivalent task is already queued or running.".into());
        }
        let mut changed = false;
        for quote in origin.drain(..) {
            if !ticket.origin.contains(&quote) {
                ticket.origin.push(quote);
                changed = true;
            }
        }
        if changed {
            ticket.updated_at_ms = timestamp();
        }
        (ticket.id.clone(), changed)
    };
    if changed {
        state.version = state.version.max(origin::VERSION);
    }
    Ok(Some(id))
}
