//! Decision receipts are written before calling the local approval endpoint.
use super::*;
use crate::executor::journal::{ApprovalReceipt, Replay};
use kiana_protocol::mesh_sync::relay::work::{WorkApprovalOutcome, WorkDecision};

impl Supervisor {
    pub(super) fn prune_approvals(&mut self, now: u64) -> Result<(), String> {
        if self.approvals.receipts.iter().any(|r| r.expires_at <= now) {
            self.approvals.prune_expired(now);
            self.files
                .save_approvals(&self.approvals)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub(super) fn flush_approvals(&mut self, now: u64) {
        if self.socket.is_none() || now < self.approvals_due {
            return;
        }
        for receipt in &self.approvals.receipts {
            if !receipt.acknowledged
                && receipt.expires_at > now.max(self.approvals.watermark)
                && self.approval_peers.contains(&receipt.task_id)
            {
                stream(
                    &self.socket,
                    &receipt.task_id,
                    WorkMessage::ApprovalResultV2 {
                        request_id: receipt.request_id.clone(),
                        decision_id: receipt.decision_id.clone(),
                        outcome: receipt.outcome,
                    },
                );
            }
        }
        self.approvals_due = now + 5_000;
    }

    pub(super) async fn approval_message(
        &mut self,
        task_id: &str,
        message: WorkMessage,
    ) -> Result<(), String> {
        match message {
            WorkMessage::ApprovalCapabilityProbeV2 {} => {
                self.approval_peers.insert(task_id.to_owned());
                if let Some(active) = self.active.get_mut(task_id) {
                    active.sent_cards.clear();
                }
                stream(&self.socket, task_id, WorkMessage::ApprovalCapabilityV2 {});
                self.approvals_due = 0;
            }
            WorkMessage::ApprovalReceiptAckV2 {
                request_id,
                decision_id,
            } => {
                if self.approval_peers.contains(task_id)
                    && let Some(receipt) = self.approvals.receipts.iter_mut().find(|r| {
                        r.task_id == task_id
                            && r.request_id == request_id
                            && r.decision_id == decision_id
                    })
                {
                    receipt.acknowledged = true;
                    self.files
                        .save_approvals(&self.approvals)
                        .map_err(|e| e.to_string())?;
                }
            }
            WorkMessage::ApprovalPresenceQuery {
                probe_id,
                request_id,
                instance_id,
            } => {
                use kiana_protocol::mesh_sync::relay::work::WorkApprovalPresence;
                use kiana_server::daemon::dispatch_approvals::{self, ApprovalPresence};
                if probe_id.is_empty()
                    || probe_id.len() > 128
                    || request_id.is_empty()
                    || request_id.len() > 128
                    || instance_id.is_empty()
                    || instance_id.len() > 128
                {
                    return Ok(());
                }
                let presence = if let Some(active) = self.active.get(task_id)
                    && active.expires > now_ms()
                    && !active.invalid_cards.contains(&request_id)
                    && let Some(card) = active.cards.iter().find(|card| {
                        card.request_id == request_id
                            && card.instance_id.as_deref() == Some(instance_id.as_str())
                    }) {
                    if card.expires_at <= now_ms() {
                        WorkApprovalPresence::NotPending
                    } else {
                        match dispatch_approvals::verify_pending(&active.inbox, card).await {
                            ApprovalPresence::Pending
                                if card.expires_at > now_ms() && active.expires > now_ms() =>
                            {
                                WorkApprovalPresence::Pending
                            }
                            ApprovalPresence::Pending => WorkApprovalPresence::NotPending,
                            ApprovalPresence::NotPending => WorkApprovalPresence::NotPending,
                            ApprovalPresence::Unknown => WorkApprovalPresence::Unknown,
                        }
                    }
                } else {
                    WorkApprovalPresence::Unknown
                };
                stream(
                    &self.socket,
                    task_id,
                    WorkMessage::ApprovalPresenceResult {
                        probe_id,
                        request_id,
                        instance_id,
                        presence,
                    },
                );
            }
            WorkMessage::ApprovalDecisionV2 {
                request_id,
                instance_id,
                decision_id,
                decision,
                reason,
            } => {
                self.approval_decide(
                    task_id,
                    request_id,
                    instance_id,
                    decision_id,
                    decision,
                    reason,
                )
                .await?;
            }
            _ => {}
        }
        self.flush();
        Ok(())
    }

    async fn approval_decide(
        &mut self,
        task_id: &str,
        request_id: String,
        instance_id: String,
        decision_id: String,
        decision: WorkDecision,
        reason: Option<String>,
    ) -> Result<(), String> {
        self.verify_user()?;
        if !self.approval_peers.contains(task_id) {
            return Ok(());
        }
        let now = now_ms().max(self.approvals.watermark);
        if self.approvals.prune_expired(now) {
            self.files
                .save_approvals(&self.approvals)
                .map_err(|e| e.to_string())?;
        }
        match self
            .approvals
            .replay(task_id, &request_id, &decision_id, &instance_id, decision)
        {
            Replay::Conflict => return Ok(()),
            Replay::Repeat => {
                if let Some(receipt) = self
                    .approvals
                    .receipts
                    .iter_mut()
                    .find(|r| r.task_id == task_id && r.request_id == request_id)
                {
                    receipt.acknowledged = false;
                    self.files
                        .save_approvals(&self.approvals)
                        .map_err(|e| e.to_string())?;
                    self.approvals_due = 0;
                }
                return Ok(());
            }
            Replay::New => {}
        }
        if self.approvals.receipts.len() >= 4096 {
            self.journal.last_error = Some("approval_receipt_capacity".into());
            self.files.save(&mut self.journal)?;
            kiana_core::tracing::warn!(target: "kiana::executor", "approval_receipt_capacity task_id={task_id}");
            return Ok(());
        }
        let Some(entry) = self
            .journal
            .tasks
            .iter()
            .find(|e| e.task_id == task_id && e.expires_at > now)
        else {
            return Ok(());
        };
        if request_id.is_empty()
            || decision_id.is_empty()
            || request_id.len() > 128
            || decision_id.len() > 128
        {
            return Ok(());
        }
        self.approvals.receipts.push(ApprovalReceipt {
            task_id: task_id.into(),
            request_id: request_id.clone(),
            decision_id,
            instance_id: instance_id.clone(),
            decision,
            outcome: WorkApprovalOutcome::Unknown,
            acknowledged: false,
            expires_at: entry.expires_at,
        });
        // Persist the unknown state before any call that could apply the decision.
        self.files
            .save_approvals(&self.approvals)
            .map_err(|e| e.to_string())?;
        if let Some(active) = self.active.get(task_id)
            && active.cards.iter().any(|card| {
                card.request_id == request_id
                    && card.instance_id.as_deref() == Some(instance_id.as_str())
            })
            && active.decide(&request_id, decision, reason).await
            && let Some(receipt) = self.approvals.receipts.last_mut()
        {
            receipt.outcome = WorkApprovalOutcome::Applied;
        }
        self.files
            .save_approvals(&self.approvals)
            .map_err(|e| e.to_string())?;
        self.approvals_due = 0;
        Ok(())
    }
}

pub(super) fn legacy_projection(message: &mut WorkMessage, negotiated: bool) {
    if !negotiated && let WorkMessage::ApprovalRequest(card) = message {
        card.instance_id = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_projection_omits_instance_only_before_negotiation() {
        let card = WorkApproval {
            request_id: "r".into(),
            instance_id: Some("opaque".into()),
            ticket_id: "t".into(),
            project: "p".into(),
            work_id: 1,
            run_id: "run".into(),
            tool: "tool".into(),
            summary: "summary".into(),
            reason: "request".into(),
            expires_at: 100,
            allow_once: true,
            allow_ticket: false,
        };
        let mut legacy = WorkMessage::ApprovalRequest(card.clone());
        legacy_projection(&mut legacy, false);
        assert!(matches!(
            legacy,
            WorkMessage::ApprovalRequest(WorkApproval {
                instance_id: None,
                ..
            })
        ));
        let mut modern = WorkMessage::ApprovalRequest(card.clone());
        legacy_projection(&mut modern, true);
        assert_eq!(modern, WorkMessage::ApprovalRequest(card));
    }
}
