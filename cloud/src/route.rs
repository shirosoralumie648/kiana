//! Routing is bound once per account and task. Only the two admitted peers
//! can send follow-ups. This record deliberately contains no payload text.
use crate::domain::{safe_label, valid_id};
use kiana_protocol::mesh_sync::relay::{
    MeshTaskDispatch, MeshWireFrame as Frame,
    work::{WorkDispatch, WorkMessage},
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone)]
pub struct Route {
    pub from: String,
    pub to: String,
    pub expires: u64,
    pub encrypted: bool,
    pub work: bool,
    pub finished: bool,
    /// Durable retry state for PM cancellation. The task ID is needed to
    /// reconstruct the control frame after a device reconnects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_cancel: Option<PendingCancel>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingCancel {
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_attempt_at: Option<u64>,
}

impl PendingCancel {
    pub fn due(&self, now: u64) -> bool {
        self.last_attempt_at
            .is_none_or(|last| now.saturating_sub(last) >= 60_000)
    }
}

impl Route {
    pub fn start(sender: &str, task: &MeshTaskDispatch, now: u64) -> Option<Self> {
        if !safe_label(&task.task_id, 128)
            || !valid_id(&task.device_id)
            || task.device_id == sender
            || task.expires_at <= now
            || task.expires_at > now + 7 * 86_400_000
            || !task.required_capabilities.contains(&task.capability)
            || task.required_capabilities.len() > 4
            || task.summary.len() > 2048
        {
            return None;
        }
        let (encrypted, work) = match (&task.payload, &task.envelope) {
            (None, Some(envelope)) if envelope.validate().is_ok() => (true, false),
            (Some(payload), None) => (
                false,
                serde_json::from_value::<WorkDispatch>(serde_json::Value::Object(payload.clone()))
                    .is_ok(),
            ),
            _ => return None,
        };
        Some(Self {
            from: sender.to_owned(),
            to: task.device_id.clone(),
            expires: task.expires_at,
            encrypted,
            work,
            finished: false,
            pending_cancel: None,
        })
    }

    // Caller has already checked the route endpoints, direction and expiry.
    // Only the endpoints own the ledger binding a receipt to its decision.
    pub(crate) fn late_approval(&self, message: Option<&WorkMessage>, account_pm: bool) -> bool {
        if !self.work {
            return false;
        }
        match message {
            Some(
                WorkMessage::ApprovalResultV2 {
                    request_id,
                    decision_id,
                    ..
                }
                | WorkMessage::ApprovalReceiptAckV2 {
                    request_id,
                    decision_id,
                },
            ) => !request_id.is_empty() && !decision_id.is_empty(),
            Some(WorkMessage::ApprovalCapabilityV2 {}) => account_pm,
            _ => false,
        }
    }

    pub fn destination(&self, sender: &str, frame: &Frame) -> Option<&str> {
        let outbound = self.from == sender;
        if !outbound && self.to != sender {
            return None;
        }
        let allowed = match frame {
            Frame::TaskCancel { .. } => outbound,
            Frame::E2eeCiphertext { envelope, .. } => self.encrypted && envelope.validate().is_ok(),
            Frame::TaskResult {
                output,
                error_message,
                ..
            } => !outbound && (!self.encrypted || output.is_none() && error_message.is_none()),
            Frame::StreamChunk { content, .. } if !self.encrypted => {
                match WorkMessage::parse(content) {
                    Ok(WorkMessage::TaskAck {}) => false,
                    Ok(
                        WorkMessage::ApprovalDecision { .. }
                        | WorkMessage::ApprovalDecisionV2 { .. }
                        | WorkMessage::ApprovalCapabilityProbeV2 {}
                        | WorkMessage::ApprovalPresenceQuery { .. }
                        | WorkMessage::ApprovalReceiptAckV2 { .. },
                    ) => outbound && self.work,
                    Ok(_) => !outbound && self.work,
                    Err(_) => !outbound && !self.work,
                }
            }
            Frame::StepUpChallenge {
                approval_device_id, ..
            } => !outbound && *approval_device_id == self.from,
            Frame::StepUpDecision {
                approval_device_id, ..
            } => outbound && *approval_device_id == self.from,
            _ => false,
        };
        allowed.then_some(if outbound { &self.to } else { &self.from })
    }
}

pub fn task_id(frame: &Frame) -> Option<&str> {
    match frame {
        Frame::TaskCancel { task_id }
        | Frame::StreamChunk { task_id, .. }
        | Frame::E2eeCiphertext { task_id, .. }
        | Frame::TaskResult { task_id, .. }
        | Frame::StepUpChallenge { task_id, .. }
        | Frame::StepUpDecision { task_id, .. } => safe_label(task_id, 128).then_some(task_id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_protocol::mesh_sync::relay::{MeshCapability, MeshOperation, MeshTaskStatus};

    fn task() -> MeshTaskDispatch {
        MeshTaskDispatch {
            task_id: "ticket1".into(),
            device_id: uuid::Uuid::new_v4().to_string(),
            expires_at: 10_000,
            ephemeral: false,
            capability: MeshCapability::Filesystem,
            required_capabilities: vec![MeshCapability::Filesystem],
            operation: MeshOperation::Read,
            summary: "inspect".into(),
            payload: Some(Default::default()),
            envelope: None,
        }
    }

    #[test]
    fn only_the_assigned_device_can_return_results() {
        let task = task();
        assert!(Route::start(&task.device_id, &task, 1).is_none());
        assert!(Route::start("A", &task, 10_000).is_none());
        let mut route = Route::start("A", &task, 1).unwrap();
        let result = Frame::TaskResult {
            task_id: task.task_id,
            status: MeshTaskStatus::Completed,
            output: Some(true.into()),
            error_message: None,
        };
        assert_eq!(task_id(&result), Some("ticket1"));
        assert_eq!(route.destination(&route.to, &result), Some("A"));
        assert!(route.destination("A", &result).is_none());
        assert!(route.destination("C", &result).is_none());
        route.encrypted = true;
        assert!(route.destination(&route.to, &result).is_none());
    }

    #[test]
    fn clients_cannot_forge_receipt_acknowledgments() {
        let mut route = Route::start("pm", &task(), 1).unwrap();
        route.work = true;
        let ack = WorkMessage::TaskAck {}.frame("ticket1").unwrap();
        assert!(route.destination("pm", &ack).is_none());
        assert!(route.destination(&route.to, &ack).is_none());
    }

    #[test]
    fn approval_presence_messages_are_direction_bound() {
        use kiana_protocol::mesh_sync::relay::work::WorkApprovalPresence;
        let mut route = Route::start("pm", &task(), 1).unwrap();
        route.work = true;
        let query = WorkMessage::ApprovalPresenceQuery {
            probe_id: "p".into(),
            request_id: "r".into(),
            instance_id: "i".into(),
        }
        .frame("ticket1")
        .unwrap();
        let result = WorkMessage::ApprovalPresenceResult {
            probe_id: "p".into(),
            request_id: "r".into(),
            instance_id: "i".into(),
            presence: WorkApprovalPresence::Pending,
        }
        .frame("ticket1")
        .unwrap();
        assert_eq!(route.destination("pm", &query), Some(route.to.as_str()));
        assert!(route.destination(&route.to, &query).is_none());
        assert_eq!(route.destination(&route.to, &result), Some("pm"));
        assert!(route.destination("pm", &result).is_none());
    }

    #[test]
    fn approval_receipt_messages_are_direction_bound() {
        use kiana_protocol::mesh_sync::relay::work::WorkApprovalOutcome;
        let mut route = Route::start("pm", &task(), 1).unwrap();
        route.work = true;
        let probe = WorkMessage::ApprovalCapabilityProbeV2 {}
            .frame("ticket1")
            .unwrap();
        let result = WorkMessage::ApprovalResultV2 {
            request_id: "r".into(),
            decision_id: "d".into(),
            outcome: WorkApprovalOutcome::Unknown,
        }
        .frame("ticket1")
        .unwrap();
        let ack = WorkMessage::ApprovalReceiptAckV2 {
            request_id: "r".into(),
            decision_id: "d".into(),
        }
        .frame("ticket1")
        .unwrap();
        assert_eq!(route.destination("pm", &probe), Some(route.to.as_str()));
        assert!(route.destination(&route.to, &probe).is_none());
        assert_eq!(route.destination(&route.to, &result), Some("pm"));
        assert!(route.destination("pm", &result).is_none());
        assert_eq!(route.destination("pm", &ack), Some(route.to.as_str()));
        assert!(route.destination(&route.to, &ack).is_none());
    }

    #[test]
    fn finished_work_only_relays_receipts_and_existing_account_negotiation() {
        use kiana_protocol::mesh_sync::relay::work::{WorkApprovalOutcome, WorkDecision};
        let mut route = Route::start("host", &task(), 1).unwrap();
        route.finished = true;
        let receipt = WorkMessage::ApprovalResultV2 {
            request_id: "r".into(),
            decision_id: "d".into(),
            outcome: WorkApprovalOutcome::Applied,
        };
        let ack = WorkMessage::ApprovalReceiptAckV2 {
            request_id: "r".into(),
            decision_id: "d".into(),
        };
        let decision = WorkMessage::ApprovalDecisionV2 {
            request_id: "r".into(),
            instance_id: "i".into(),
            decision_id: "d".into(),
            decision: WorkDecision::Once,
            reason: None,
        };
        assert!(!route.late_approval(Some(&receipt), false));
        route.work = true;
        assert!(route.late_approval(Some(&receipt), false));
        assert!(route.late_approval(Some(&ack), false));
        assert!(!route.late_approval(Some(&decision), false));
        assert!(!route.late_approval(Some(&WorkMessage::ApprovalCapabilityProbeV2 {}), false));
        let capability = WorkMessage::ApprovalCapabilityV2 {};
        assert!(!route.late_approval(Some(&capability), false));
        assert!(route.late_approval(Some(&capability), true));
        assert!(!route.late_approval(None, true));
    }

    #[test]
    fn pending_pm_cancel_survives_storage_round_trip_and_retries() {
        let mut route = Route::start("personal-pm", &task(), 1).unwrap();
        route.pending_cancel = Some(PendingCancel {
            task_id: "ticket1".into(),
            last_attempt_at: Some(100),
        });
        let saved = serde_json::to_value(&route).unwrap();
        let restored: Route = serde_json::from_value(saved).unwrap();
        let pending = restored.pending_cancel.unwrap();
        assert_eq!(pending.task_id, "ticket1");
        assert!(!pending.due(60_099));
        assert!(pending.due(60_100));

        let mut old_record = serde_json::to_value(route).unwrap();
        old_record.as_object_mut().unwrap().remove("pending_cancel");
        let old: Route = serde_json::from_value(old_record).unwrap();
        assert!(old.pending_cancel.is_none());
    }
}
