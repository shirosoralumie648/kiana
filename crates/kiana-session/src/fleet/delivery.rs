//! Queryable Fleet message delivery state, waiting summaries, and request confirmation.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::approval_broker::now_ms;

use super::scope::validate_scope;
use super::*;

mod tracker;

pub(super) use tracker::{
    RequestTracker, deliver_pending, flush_tracker, reconcile_deliveries, record_turn_end,
    record_turn_start, seed_delivery_tracker, tracked_stream,
};

const MAX_MAILBOX: usize = 32;
const MAX_MESSAGE_BYTES: usize = 16 * 1024;
const MAX_ANCHORS: usize = 32;
const MAX_HOPS: u8 = 8;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct DeliveryRecord {
    pub(super) status: MessageDeliveryStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) message: Option<FleetMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) agent_timestamp: Option<i64>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct DeliveryLog {
    #[serde(default)]
    pub(super) records: Vec<DeliveryRecord>,
    #[serde(default)]
    pub(super) next_sequence: u64,
    #[serde(default)]
    pub(super) next_timestamp: i64,
}

impl DeliveryLog {
    fn allocate_timestamp(&mut self, now: u64) -> i64 {
        let floor = i64::try_from(now).unwrap_or(i64::MAX).saturating_add(1);
        let timestamp = self.next_timestamp.max(floor);
        self.next_timestamp = timestamp.saturating_add(1);
        timestamp
    }

    fn record(
        &mut self,
        message: &FleetMessage,
        state: MessageDeliveryState,
        now: u64,
    ) -> MessageDeliveryStatus {
        self.next_sequence = self.next_sequence.saturating_add(1);
        let status = MessageDeliveryStatus {
            message_id: message.id,
            from: message.from,
            to: message.to,
            kind: message.kind,
            state,
            sequence: self.next_sequence,
            queued_at_ms: (state == MessageDeliveryState::Queued).then_some(now),
            updated_at_ms: now,
            agent_queued_at_ms: None,
            sent_at_ms: None,
            request_turn: None,
            reply: None,
        };
        self.records.push(DeliveryRecord {
            status: status.clone(),
            message: Some(message.clone()),
            agent_timestamp: None,
        });
        status
    }

    fn forget(&mut self, id: uuid::Uuid) {
        self.records.retain(|record| record.status.message_id != id);
    }

    fn waiting(&self, agent: AgentId, now: u64) -> MessageWaitSummary {
        let mut waiting = 0;
        let mut queued = 0;
        let mut agent_queued = 0;
        let mut oldest: Option<u64> = None;
        for record in &self.records {
            if record.status.to != agent || !record.status.state.is_waiting() {
                continue;
            }
            waiting += 1;
            match record.status.state {
                MessageDeliveryState::Queued => queued += 1,
                MessageDeliveryState::AgentQueued => agent_queued += 1,
                _ => {}
            }
            if let Some(at) = record.status.queued_at_ms {
                oldest = Some(oldest.map_or(at, |current| current.min(at)));
            }
        }
        MessageWaitSummary {
            agent_id: agent,
            waiting,
            queued,
            agent_queued,
            oldest_queued_at_ms: oldest,
            oldest_waiting_ms: oldest.map(|at| now.saturating_sub(at)),
        }
    }

    /// Rebuild mailbox order and records after loading a checkpoint. Duplicate
    /// message ids collapse to one entry, waiting messages return to `queued`,
    /// and messages sent without an answer are reported as ended rather than in flight.
    pub(super) fn reconcile_restored(
        &mut self,
        entries: &mut BTreeMap<AgentId, AgentEntry>,
        now: u64,
    ) {
        for (agent_id, entry) in entries.iter_mut() {
            let mut state = entry.state.borrow_mut();
            let mut seen = BTreeSet::new();
            let mut mailbox = VecDeque::new();
            for message in state.mailbox.drain(..) {
                if seen.insert(message.id) {
                    mailbox.push_back(message);
                }
            }
            for message in &mailbox {
                if self
                    .records
                    .iter()
                    .any(|record| record.status.message_id == message.id)
                {
                    continue;
                }
                self.next_sequence = self.next_sequence.saturating_add(1);
                self.records.push(DeliveryRecord {
                    status: MessageDeliveryStatus {
                        message_id: message.id,
                        from: message.from,
                        to: message.to,
                        kind: message.kind,
                        state: MessageDeliveryState::Queued,
                        sequence: self.next_sequence,
                        queued_at_ms: Some(now),
                        updated_at_ms: now,
                        agent_queued_at_ms: None,
                        sent_at_ms: None,
                        request_turn: None,
                        reply: None,
                    },
                    message: Some(message.clone()),
                    agent_timestamp: None,
                });
            }
            let terminal = state.status.is_terminal();
            for record in &mut self.records {
                if record.status.to != *agent_id {
                    continue;
                }
                match record.status.state {
                    MessageDeliveryState::AgentQueued => {
                        record.status.state = MessageDeliveryState::Queued;
                        record.status.agent_queued_at_ms = None;
                        record.status.updated_at_ms = now;
                        record.agent_timestamp = None;
                    }
                    MessageDeliveryState::SentWithRequest if record.status.reply.is_none() => {
                        record.status.state = MessageDeliveryState::AgentEnded;
                        record.status.updated_at_ms = now;
                        record.agent_timestamp = None;
                    }
                    _ => {}
                }
                if !terminal
                    && record.status.state == MessageDeliveryState::Queued
                    && let Some(message) = record.message.clone()
                    && seen.insert(message.id)
                {
                    mailbox.push_back(message);
                }
            }
            let mut ordered: Vec<FleetMessage> = mailbox.into_iter().collect();
            if !terminal {
                ordered.sort_by_key(|message| {
                    self.records
                        .iter()
                        .find(|record| record.status.message_id == message.id)
                        .map(|record| record.status.sequence)
                        .unwrap_or(u64::MAX)
                });
            }
            state.mailbox = ordered.into();
        }
    }
}

impl Fleet {
    /// Queues a message and returns its delivery status even when the mailbox is full.
    pub fn send_tracked(
        &self,
        from: Option<AgentId>,
        to: AgentId,
        text: impl Into<String>,
        anchors: Vec<MessageAnchor>,
    ) -> Result<MessageDeliveryStatus, FleetError> {
        self.enqueue_status(from, to, MessageKind::Send, text.into(), anchors)
    }

    /// Queues a steering message and returns its delivery status even when the mailbox is full.
    pub fn steer_tracked(
        &self,
        from: Option<AgentId>,
        to: AgentId,
        text: impl Into<String>,
        anchors: Vec<MessageAnchor>,
    ) -> Result<MessageDeliveryStatus, FleetError> {
        self.enqueue_status(from, to, MessageKind::Steer, text.into(), anchors)
    }

    pub(super) fn enqueue_status(
        &self,
        from: Option<AgentId>,
        to: AgentId,
        kind: MessageKind,
        text: String,
        anchors: Vec<MessageAnchor>,
    ) -> Result<MessageDeliveryStatus, FleetError> {
        let payload_size = anchors.iter().fold(text.len(), |size, anchor| {
            size.saturating_add(anchor.path.len())
                .saturating_add(size_of::<u32>())
        });
        if text.trim().is_empty() || payload_size > MAX_MESSAGE_BYTES || anchors.len() > MAX_ANCHORS
        {
            return Err(FleetError::Invalid("invalid fleet message size".into()));
        }
        for anchor in &anchors {
            validate_scope(std::slice::from_ref(&anchor.path))?;
            if anchor.line == 0 || anchor.path.contains('*') {
                return Err(FleetError::Invalid(
                    "message anchors require a file and positive line".into(),
                ));
            }
        }
        let hop = if let Some(from) = from {
            let sender = self.entry(from)?;
            let state = sender.state.borrow();
            if state.status != AgentStatus::Running || from == to {
                return Err(FleetError::Invalid("sender must be a running peer".into()));
            }
            state.message_hop.saturating_add(1)
        } else {
            0
        };
        if hop > MAX_HOPS {
            return Err(FleetError::HopLimit);
        }
        let entry = self.entry(to)?;
        let message = FleetMessage {
            id: uuid::Uuid::new_v4(),
            from,
            to,
            kind,
            text,
            anchors,
            hop,
        };
        let now = now_ms();
        let full = {
            let mut state = entry.state.borrow_mut();
            if !matches!(state.status, AgentStatus::Running | AgentStatus::Paused) {
                return Err(bad_status("receive a message", state.status));
            }
            if state.mailbox.len() >= MAX_MAILBOX {
                true
            } else {
                state.mailbox.push_back(message.clone());
                false
            }
        };
        if full {
            let status = self.0.deliveries.borrow_mut().record(
                &message,
                MessageDeliveryState::MailboxFull,
                now,
            );
            let _ = self.flush_checkpoint();
            self.emit_delivery_update(&status, now);
            return Ok(status);
        }
        let id = message.id;
        let event = match kind {
            MessageKind::Send => AuditKind::Send,
            MessageKind::Steer => AuditKind::Steer,
        };
        let audit_length = self.0.audit.borrow().len();
        self.record(&entry, event, Some(message.clone()));
        let status =
            self.0
                .deliveries
                .borrow_mut()
                .record(&message, MessageDeliveryState::Queued, now);
        if let Err(error) = self.flush_checkpoint() {
            entry.state.borrow_mut().mailbox.pop_back();
            self.0.audit.borrow_mut().truncate(audit_length);
            self.0.deliveries.borrow_mut().forget(id);
            return Err(error);
        }
        entry.changed.notify_waiters();
        self.emit(FleetEvent::MessageQueued {
            agent_id: to,
            message_id: id,
            message_kind: kind,
        });
        self.emit_delivery_update(&status, now);
        Ok(status)
    }

    /// Returns delivery state for the original message id.
    pub fn message_delivery(
        &self,
        message_id: uuid::Uuid,
    ) -> Result<MessageDeliveryStatus, FleetError> {
        self.0
            .deliveries
            .borrow()
            .records
            .iter()
            .find(|record| record.status.message_id == message_id)
            .map(|record| record.status.clone())
            .ok_or_else(|| FleetError::Invalid(format!("unknown fleet message {message_id}")))
    }

    /// Returns delivery states in enqueue order, optionally filtered to one recipient.
    pub fn message_deliveries(&self, agent: Option<AgentId>) -> Vec<MessageDeliveryStatus> {
        let mut statuses: Vec<_> = self
            .0
            .deliveries
            .borrow()
            .records
            .iter()
            .filter(|record| agent.is_none_or(|agent| record.status.to == agent))
            .map(|record| record.status.clone())
            .collect();
        statuses.sort_by_key(|status| status.sequence);
        statuses
    }

    /// Returns how many messages still wait for the agent and how long the oldest has waited.
    pub fn message_waiting(&self, agent: AgentId) -> Result<MessageWaitSummary, FleetError> {
        self.entry(agent)?;
        let now = now_ms();
        Ok(self.0.deliveries.borrow().waiting(agent, now))
    }

    pub(super) fn mark_agent_queued(&self, id: uuid::Uuid) -> Option<i64> {
        let now = now_ms();
        let (timestamp, status) = {
            let mut log = self.0.deliveries.borrow_mut();
            let timestamp = log.allocate_timestamp(now);
            let record = log
                .records
                .iter_mut()
                .find(|record| record.status.message_id == id)?;
            if record.status.state != MessageDeliveryState::Queued {
                return None;
            }
            record.status.state = MessageDeliveryState::AgentQueued;
            record.status.agent_queued_at_ms = Some(now);
            record.status.updated_at_ms = now;
            record.agent_timestamp = Some(timestamp);
            (timestamp, record.status.clone())
        };
        self.emit_delivery_update(&status, now);
        Some(timestamp)
    }

    pub(super) fn mark_sent(&self, id: uuid::Uuid, turn: u32, at_ms: u64) -> bool {
        let (changed, status) = {
            let mut log = self.0.deliveries.borrow_mut();
            let Some(record) = log
                .records
                .iter_mut()
                .find(|record| record.status.message_id == id)
            else {
                return false;
            };
            let changed = match record.status.state {
                MessageDeliveryState::AgentQueued => {
                    record.status.state = MessageDeliveryState::SentWithRequest;
                    record.status.sent_at_ms = Some(at_ms);
                    record.status.request_turn = Some(turn);
                    record.status.updated_at_ms = at_ms;
                    true
                }
                MessageDeliveryState::SentWithRequest if record.status.reply.is_none() => {
                    record.status.sent_at_ms.get_or_insert(at_ms);
                    record.status.request_turn = Some(turn);
                    record.status.updated_at_ms = at_ms;
                    true
                }
                _ => false,
            };
            (changed, record.status.clone())
        };
        if changed {
            self.emit_delivery_update(&status, at_ms);
        }
        changed
    }

    pub(super) fn mark_interrupted(&self, id: uuid::Uuid, at_ms: u64) -> bool {
        let (changed, status) = {
            let mut log = self.0.deliveries.borrow_mut();
            let Some(record) = log
                .records
                .iter_mut()
                .find(|record| record.status.message_id == id)
            else {
                return false;
            };
            let changed = record.status.state == MessageDeliveryState::SentWithRequest
                && record.status.reply.is_none();
            if changed {
                record.status.state = MessageDeliveryState::ConnectionInterrupted;
                record.status.updated_at_ms = at_ms;
            }
            (changed, record.status.clone())
        };
        if changed {
            self.emit_delivery_update(&status, at_ms);
        }
        changed
    }

    pub(super) fn mark_reply(
        &self,
        id: uuid::Uuid,
        turn: u32,
        excerpt: String,
        at_ms: u64,
    ) -> bool {
        let (changed, status) = {
            let mut log = self.0.deliveries.borrow_mut();
            let Some(record) = log
                .records
                .iter_mut()
                .find(|record| record.status.message_id == id)
            else {
                return false;
            };
            let changed = record.status.reply.is_none()
                && matches!(
                    record.status.state,
                    MessageDeliveryState::SentWithRequest
                        | MessageDeliveryState::ConnectionInterrupted
                );
            if changed {
                record.status.reply = Some(MessageDeliveryReply {
                    turn,
                    excerpt,
                    replied_at_ms: at_ms,
                });
                record.status.updated_at_ms = at_ms;
            }
            (changed, record.status.clone())
        };
        if changed {
            self.emit_delivery_update(&status, at_ms);
        }
        changed
    }

    /// Marks messages that will never reach a request as ended once the agent is terminal.
    pub(super) fn settle_terminal(&self, agent: AgentId) {
        let terminal = self
            .0
            .entries
            .borrow()
            .get(&agent)
            .is_some_and(|entry| entry.state.borrow().status.is_terminal());
        if !terminal {
            return;
        }
        let now = now_ms();
        let updates = {
            let mut log = self.0.deliveries.borrow_mut();
            let mut updates = Vec::new();
            for record in &mut log.records {
                if record.status.to != agent {
                    continue;
                }
                let ended = matches!(
                    record.status.state,
                    MessageDeliveryState::Queued | MessageDeliveryState::AgentQueued
                ) || (record.status.state == MessageDeliveryState::SentWithRequest
                    && record.status.reply.is_none());
                if ended {
                    record.status.state = MessageDeliveryState::AgentEnded;
                    record.status.updated_at_ms = now;
                    record.agent_timestamp = None;
                    updates.push(record.status.clone());
                }
            }
            updates
        };
        for status in &updates {
            self.emit_delivery_update(status, now);
        }
    }

    fn emit_delivery_update(&self, status: &MessageDeliveryStatus, now: u64) {
        let (waiting, oldest) = {
            let log = self.0.deliveries.borrow();
            let summary = log.waiting(status.to, now);
            (summary.waiting, summary.oldest_waiting_ms)
        };
        self.emit(FleetEvent::MessageDeliveryUpdated {
            agent_id: status.to,
            message_id: status.message_id,
            message_kind: status.kind,
            state: status.state,
            waiting,
            oldest_waiting_ms: oldest,
        });
    }
}
