//! Approval capabilities are scoped to one controller connection and Work route.
//! The persisted account desk owns decision identities, never this socket.
use super::{Frame, core, mpsc};
use kiana_protocol::mesh_sync::relay::work::WorkMessage;
use std::collections::BTreeMap;

pub(super) struct Connection {
    pub(super) sender: mpsc::Sender<Frame>,
    negotiated: BTreeMap<String, bool>,
}

impl Connection {
    pub(super) fn new(sender: mpsc::Sender<Frame>) -> Self {
        Self {
            sender,
            negotiated: BTreeMap::new(),
        }
    }

    pub(super) fn ready(&self, id: &str) -> bool {
        self.negotiated.get(id) == Some(&true)
    }

    fn control(&self, id: &str, message: WorkMessage) -> bool {
        if let Ok(frame) = message.frame(id)
            && self.sender.try_send(frame).is_ok()
        {
            return true;
        }
        kiana_core::tracing::warn!("PM approval control delivery unavailable");
        false
    }

    pub(super) fn refresh(&mut self, desk: &core::Desk, now: u64) {
        self.negotiated.retain(|id, _| {
            desk.ticket(id)
                .is_some_and(|t| t.state.active() && t.expires_at > now)
        });
        for ticket in &desk.tickets {
            if ticket.device.is_some()
                && ticket.state.active()
                && ticket.expires_at > now
                && (!ticket.approvals.is_empty() || !ticket.pending_approvals.is_empty())
                && !self.negotiated.contains_key(&ticket.task_id)
                && self.control(&ticket.task_id, WorkMessage::ApprovalCapabilityProbeV2 {})
            {
                self.negotiated.insert(ticket.task_id.clone(), false);
            }
        }
    }

    pub(super) fn capability(&mut self, id: &str) {
        if let Some(ready) = self.negotiated.get_mut(id) {
            *ready = true;
        }
    }

    pub(super) fn legacy_card(&mut self, id: &str, replay: bool) {
        if replay || self.ready(id) {
            self.negotiated.remove(id);
        }
    }

    pub(super) fn after_commit(&mut self, ticket: &core::Ticket, message: WorkMessage, now: u64) {
        if ticket.expires_at <= now {
            return;
        }
        let id = &ticket.task_id;
        if let WorkMessage::ApprovalResultV2 {
            request_id,
            decision_id,
            outcome,
        } = message
            && ticket.knows_approval_receipt(&request_id, &decision_id, outcome)
        {
            self.control(
                id,
                WorkMessage::ApprovalReceiptAckV2 {
                    request_id,
                    decision_id,
                },
            );
        }
    }

    pub(super) fn outbound(&self, state: &core::Desk, job: core::Outbound) -> Result<Frame, u16> {
        let Frame::StreamChunk { task_id, content } = &job.frame else {
            return Ok(job.frame);
        };
        let ticket = state.ticket(task_id).ok_or(409u16)?;
        if !self.ready(task_id) || ticket.device.as_deref() != Some(job.device.as_str()) {
            return Err(409);
        }
        let message = WorkMessage::parse(content).map_err(|_| 409u16)?;
        decision(&ticket.pending_approvals, message)?
            .frame(task_id)
            .map_err(|_| 409)
    }
}

fn decision(pending: &[core::PendingApproval], message: WorkMessage) -> Result<WorkMessage, u16> {
    let WorkMessage::ApprovalDecision {
        request_id,
        decision,
        reason,
    } = message
    else {
        return Err(409);
    };
    let entry = pending
        .iter()
        .find(|p| p.request_id == request_id && p.decision == decision)
        .ok_or(409u16)?;
    Ok(WorkMessage::ApprovalDecisionV2 {
        request_id,
        instance_id: entry.instance_id.clone().ok_or(409u16)?,
        decision_id: entry.decision_id.clone(),
        decision,
        reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_protocol::mesh_sync::relay::work::WorkDecision;

    #[test]
    fn decision_uses_the_committed_instance_and_preserves_the_users_reason() {
        let mut pending = core::PendingApproval {
            request_id: "card".into(),
            decision_id: "cmd".into(),
            instance_id: Some("current".into()),
            decision: WorkDecision::Deny,
            submitted_at: 1,
        };
        let action = WorkMessage::ApprovalDecision {
            request_id: "card".into(),
            decision: WorkDecision::Deny,
            reason: Some("先检查".into()),
        };
        assert_eq!(
            decision(std::slice::from_ref(&pending), action.clone()).unwrap(),
            WorkMessage::ApprovalDecisionV2 {
                request_id: "card".into(),
                instance_id: "current".into(),
                decision_id: "cmd".into(),
                decision: WorkDecision::Deny,
                reason: Some("先检查".into())
            }
        );
        pending.decision = WorkDecision::Once;
        assert!(decision(std::slice::from_ref(&pending), action.clone()).is_err());
        pending.decision = WorkDecision::Deny;
        pending.instance_id = None;
        assert!(decision(&[pending], action).is_err());
    }

    #[test]
    fn capability_is_task_and_connection_scoped() {
        let (sender, _rx) = mpsc::channel(1);
        let mut peer = Connection::new(sender.clone());
        peer.capability("task");
        assert!(!peer.ready("task"));
        peer.negotiated.insert("task".into(), false);
        peer.capability("task");
        assert!(peer.ready("task"));
        assert!(!peer.ready("other"));
        assert!(!Connection::new(sender).ready("task"));
        peer.legacy_card("task", false);
        assert!(!peer.ready("task"));
        // A probe queued just before disconnect never reached the executor.
        peer.negotiated.insert("task".into(), false);
        peer.legacy_card("task", false);
        assert!(peer.negotiated.contains_key("task"));
        peer.legacy_card("task", true);
        assert!(!peer.negotiated.contains_key("task"));
    }

    #[test]
    fn only_matching_durable_results_get_an_ack_before_expiry() {
        use kiana_protocol::mesh_sync::relay::work::WorkApprovalOutcome;
        let (sender, mut rx) = mpsc::channel(2);
        let mut peer = Connection::new(sender);
        let ticket: core::Ticket = serde_json::from_value(serde_json::json!({
            "taskId":"task","device":"worker","objective":"test","acceptanceCriteria":[],
            "access":"write","network":false,"state":"accepted","expiresAt":10,"updatedAt":4,
            "approvals":[],"approvalReceipts":[{"requestId":"r","decisionId":"d","outcome":"applied"}]
        })).unwrap();
        let result = |id: &str| WorkMessage::ApprovalResultV2 {
            request_id: "r".into(),
            decision_id: id.into(),
            outcome: WorkApprovalOutcome::Applied,
        };
        peer.after_commit(&ticket, result("other"), 9);
        peer.after_commit(&ticket, result("d"), 10);
        assert!(rx.try_recv().is_err());
        for _ in 0..2 {
            peer.after_commit(&ticket, result("d"), 9);
            let Frame::StreamChunk { task_id, content } = rx.try_recv().unwrap() else {
                panic!("missing ACK")
            };
            assert_eq!(task_id, "task");
            assert_eq!(
                WorkMessage::parse(&content).unwrap(),
                WorkMessage::ApprovalReceiptAckV2 {
                    request_id: "r".into(),
                    decision_id: "d".into()
                }
            );
        }
    }
}
