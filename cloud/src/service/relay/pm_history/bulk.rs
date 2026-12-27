use super::*;
use kiana_pm_core::Store;
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BatchCancel {
    task_ids: Vec<String>,
    expected_revision: u64,
    confirmed: bool,
}

impl Account {
    /// Bulk cancel only work that has not been assigned to any executor.
    /// A stale confirmation is rejected before changing any ticket.
    pub(in crate::service::relay) async fn cancel_queued(
        &self,
        mut req: Request,
        account: &str,
    ) -> Api {
        let input: BatchCancel = body(&mut req, 4096).await?;
        if !input.confirmed
            || input.task_ids.is_empty()
            || input.task_ids.len() > 12
            || input.task_ids.iter().any(|id| !operation_id(id))
        {
            return Err(INVALID);
        }
        let ids: BTreeSet<_> = input.task_ids.iter().map(String::as_str).collect();
        if ids.len() != input.task_ids.len() {
            return Err(INVALID);
        }
        let _guard = self.pm_lock.lock().await;
        let mut desk = self.load().await?;
        if desk.revision != input.expected_revision
            || ids.iter().any(|id| {
                desk.ticket(id).is_none_or(|ticket| {
                    ticket.state != kiana_pm_core::State::Queued || ticket.device.is_some()
                })
            })
        {
            return Err(Fault(409, "pm_state_changed"));
        }
        // All listed tickets are checked from one locked revision. The commit
        // below has no outbound effects because none were ever assigned.
        let at = now();
        for ticket in &mut desk.tickets {
            if ids.contains(ticket.task_id.as_str()) {
                ticket.state = kiana_pm_core::State::Cancelled;
                ticket.updated_at = at;
                ticket.attention = None;
                ticket.approvals.clear();
            }
        }
        desk.revision = desk.revision.saturating_add(1);
        self.save(&desk).await?;
        let devices = self.pm_devices(account).await?;
        json(self.snapshot_with_planner(&desk, &devices).await)
    }
}
