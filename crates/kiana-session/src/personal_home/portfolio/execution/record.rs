//! Record a claimed handoff's outcome and start the next Run.

use super::super::follow_up::undelivered_in;
use super::*;

/// Start a fresh Run on a claimed handoff. The previous Run's receipt (and
/// site check) describe that Run and must not carry into the new claim.
pub(super) fn begin_run(ticket: &mut Ticket) {
    ticket.archive_receipt(None);
    ticket.state = State::Running;
    ticket.reserved_run_id = Some(new_run_id().0);
    ticket.receipt = None;
    ticket.site_check = None;
    ticket.updated_at_ms = timestamp();
}

fn apply_record(
    state: &mut Portfolio,
    ticket: &Ticket,
    status: State,
    receipt: Option<Receipt>,
) -> Result<()> {
    let current = state
        .tickets
        .iter_mut()
        .find(|t| t.id == ticket.id && t.binding == ticket.binding)
        .ok_or("Handoff binding changed.")?;
    if current.state != State::Running || current.reserved_run_id != ticket.reserved_run_id {
        return Err("Handoff is no longer running. Reconcile with the Work ledger.".into());
    }
    if current.reserved_run_id.is_some()
        && receipt
            .as_ref()
            .and_then(|r| r.run_id.as_ref())
            .is_some_and(|id| Some(id) != current.reserved_run_id.as_ref())
    {
        return Err("The worker Run did not match the claimed handoff.".into());
    }
    if status != State::Running {
        current.reserved_run_id = None;
    }
    current.archive_receipt(receipt.as_ref());
    current.receipt = receipt;
    current.state = status;
    current.updated_at_ms = timestamp();
    Ok(())
}

pub(super) fn record(
    root: &Path,
    ticket: &Ticket,
    status: State,
    receipt: Option<Receipt>,
) -> Result<()> {
    update(root, |state| apply_record(state, ticket, status, receipt))
}

/// 写终态前在同一个锁里看还有没有没被 drain 的 follow-up；有就退回排队。
pub(super) fn record_after_run(
    root: &Path,
    ticket: &Ticket,
    status: State,
    receipt: Option<Receipt>,
    delivered: usize,
) -> Result<State> {
    update(root, |state| {
        let status = if undelivered_in(state, ticket, delivered) {
            State::Queued
        } else {
            status
        };
        apply_record(state, ticket, status, receipt)?;
        Ok(status)
    })
}

pub(super) fn failure_reason(session: &AgentSession, work: &WorkHeader) -> Option<&'static str> {
    let run = work.tip_run()?;
    let r = run.terminal_result()?;
    match &r.terminal {
        crate::subagent::WorkTerminal::TimedOut { .. } => Some(kiana_pm_core::reasons::TIMEOUT),
        crate::subagent::WorkTerminal::Failed { error, stop_reason } => {
            if r.work_id == work.work_id
                && r.run_id.as_ref() == Some(&run.run_id)
                && crate::approval_broker::run_stopped_by_expiry(
                    stop_reason.as_deref(),
                    &work.work_uid,
                    work.work_id.0,
                    &run.run_id.0,
                    || session.session_manager().get_branch(None),
                )
            {
                Some(kiana_pm_core::reasons::APPROVAL_EXPIRED)
            } else {
                classify_failure(error, stop_reason.as_deref())
            }
        }
        _ => None,
    }
}
