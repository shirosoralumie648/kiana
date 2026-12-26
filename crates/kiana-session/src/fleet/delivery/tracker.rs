//! Request confirmation tracker for Fleet message delivery states.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};

use kiana_agent_core::agent::{PendingMessageKind, WeakAgent};
use kiana_agent_core::types::{AgentMessage, StreamFn};
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Context, Message, StopReason, UserContent,
    UserContentBlock, UserMessage, UserRole,
};

use crate::approval_broker::now_ms;

use super::super::*;

const REPLY_EXCERPT_CHARS: usize = 200;

fn render_message_text(message: &FleetMessage) -> String {
    let mut text = message.text.clone();
    for anchor in &message.anchors {
        text.push_str(&format!("\n- {}:{}", anchor.path, anchor.line));
    }
    text
}

fn user_text(content: &UserContent) -> String {
    match content {
        UserContent::Text(text) => text.clone(),
        UserContent::Blocks(blocks) => blocks
            .iter()
            .filter_map(|block| match block {
                UserContentBlock::Text(text) => Some(text.text.as_str()),
                UserContentBlock::Image(_) => None,
            })
            .collect::<Vec<_>>()
            .join(""),
    }
}

fn user_timestamp(message: &AgentMessage) -> Option<i64> {
    match message {
        AgentMessage::Standard(Message::User(user)) => Some(user.timestamp),
        _ => None,
    }
}

fn assistant_excerpt(assistant: &AssistantMessage) -> Option<String> {
    let mut text = String::new();
    for block in &assistant.content {
        if let AssistantContentBlock::Text(content) = block {
            text.push_str(&content.text);
        }
    }
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    Some(text.chars().take(REPLY_EXCERPT_CHARS).collect())
}

enum TrackerEvent {
    Sent {
        message_id: uuid::Uuid,
        turn: u32,
        at_ms: u64,
    },
    TurnEnded {
        turn: u32,
        message_ids: Vec<uuid::Uuid>,
        stop_reason: StopReason,
        excerpt: Option<String>,
        at_ms: u64,
    },
}

/// Tracks the local turn number and timestamp fingerprints that confirm which
/// messages were included in each request without issuing any extra model call.
pub(in crate::fleet) struct RequestTracker {
    turn: u32,
    fingerprints: BTreeMap<i64, (uuid::Uuid, String)>,
    sent_ids: BTreeSet<uuid::Uuid>,
    turn_ids: BTreeMap<u32, Vec<uuid::Uuid>>,
    events: Vec<TrackerEvent>,
}

impl RequestTracker {
    pub(in crate::fleet) fn new(base_turn: u32) -> Self {
        Self {
            // 每一轮开始时 `record_turn_start` 会加 1。
            turn: base_turn,
            fingerprints: BTreeMap::new(),
            sent_ids: BTreeSet::new(),
            turn_ids: BTreeMap::new(),
            events: Vec::new(),
        }
    }
}

pub(in crate::fleet) fn record_turn_start(tracker: &Mutex<RequestTracker>) {
    let mut tracker = tracker.lock().unwrap_or_else(|error| error.into_inner());
    tracker.turn = tracker.turn.saturating_add(1);
}

pub(in crate::fleet) fn record_turn_end(tracker: &Mutex<RequestTracker>, message: &AgentMessage) {
    let assistant = message.as_assistant();
    let stop_reason = assistant.map_or(StopReason::Stop, |assistant| assistant.stop_reason);
    let excerpt = assistant.and_then(assistant_excerpt);
    let at_ms = now_ms();
    let mut tracker = tracker.lock().unwrap_or_else(|error| error.into_inner());
    let turn = tracker.turn;
    let message_ids = tracker.turn_ids.remove(&turn).unwrap_or_default();
    if message_ids.is_empty() {
        return;
    }
    tracker.events.push(TrackerEvent::TurnEnded {
        turn,
        message_ids,
        stop_reason,
        excerpt,
        at_ms,
    });
}

fn record_sent_messages(tracker: &Mutex<RequestTracker>, context: &Context) {
    let mut tracker = tracker.lock().unwrap_or_else(|error| error.into_inner());
    let turn = tracker.turn;
    let mut active = Vec::new();
    let mut sent = Vec::new();
    for message in &context.messages {
        let Message::User(user) = message else {
            continue;
        };
        let Some((id, text)) = tracker.fingerprints.get(&user.timestamp).cloned() else {
            continue;
        };
        if text != user_text(&user.content) {
            continue;
        }
        if !active.contains(&id) {
            active.push(id);
        }
        if tracker.sent_ids.insert(id) {
            sent.push(id);
        }
    }
    if active.is_empty() {
        return;
    }
    tracker.turn_ids.insert(turn, active);
    if sent.is_empty() {
        return;
    }
    let at_ms = now_ms();
    for message_id in sent {
        tracker.events.push(TrackerEvent::Sent {
            message_id,
            turn,
            at_ms,
        });
    }
}

/// Wraps the provider stream to confirm message inclusion right before dispatch.
pub(in crate::fleet) fn tracked_stream(
    inner: StreamFn,
    tracker: Arc<Mutex<RequestTracker>>,
) -> StreamFn {
    Arc::new(move |model, context, options| {
        record_sent_messages(&tracker, context.as_context());
        inner(model, context, options)
    })
}

/// Seeds timestamp fingerprints for messages still pending in the agent transcript.
pub(in crate::fleet) fn seed_delivery_tracker(
    fleet: &Fleet,
    agent: AgentId,
    tracker: &Mutex<RequestTracker>,
) {
    let log = fleet.0.deliveries.borrow();
    let mut tracker = tracker.lock().unwrap_or_else(|error| error.into_inner());
    for record in &log.records {
        if record.status.to != agent || record.status.reply.is_some() {
            continue;
        }
        if !matches!(
            record.status.state,
            MessageDeliveryState::AgentQueued | MessageDeliveryState::SentWithRequest
        ) {
            continue;
        }
        let (Some(timestamp), Some(message)) = (record.agent_timestamp, record.message.as_ref())
        else {
            continue;
        };
        tracker
            .fingerprints
            .insert(timestamp, (message.id, render_message_text(message)));
    }
}

/// Hands queued messages to the agent, steering first, and records their local
/// queue state. Returns false only when no live agent exists yet.
pub(in crate::fleet) fn deliver_pending(
    fleet: Option<&Fleet>,
    live: &Mutex<Option<WeakAgent>>,
    pending: &mut VecDeque<FleetMessage>,
    tracker: &Mutex<RequestTracker>,
) -> bool {
    let agent = live
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
        .and_then(WeakAgent::upgrade);
    let Some(agent) = agent else { return false };
    let messages: Vec<FleetMessage> = pending.drain(..).collect();
    let mut steers = Vec::new();
    let mut sends = Vec::new();
    for message in messages {
        match message.kind {
            MessageKind::Steer => steers.push(message),
            MessageKind::Send => sends.push(message),
        }
    }
    let mut delivered = 0usize;
    for message in steers.into_iter().chain(sends) {
        let (timestamp, text) = match fleet {
            Some(fleet) => {
                let Some(timestamp) = fleet.mark_agent_queued(message.id) else {
                    continue;
                };
                (timestamp, render_message_text(&message))
            }
            None => (
                i64::try_from(now_ms()).unwrap_or(i64::MAX),
                render_message_text(&message),
            ),
        };
        let input = AgentMessage::Standard(Message::User(UserMessage {
            role: UserRole::User,
            content: UserContent::Text(text.clone()),
            timestamp,
        }));
        match message.kind {
            MessageKind::Steer => {
                agent.enqueue_tracked_message(PendingMessageKind::Steering, input);
            }
            MessageKind::Send => {
                agent.enqueue_tracked_message(PendingMessageKind::FollowUp, input);
            }
        }
        tracker
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .fingerprints
            .insert(timestamp, (message.id, text));
        delivered += 1;
    }
    if let Some(fleet) = fleet
        && delivered > 0
    {
        let _ = fleet.flush_checkpoint();
    }
    true
}

fn sync_delivery_tracker(fleet: &Fleet, tracker: &Mutex<RequestTracker>) -> bool {
    let events = {
        let mut tracker = tracker.lock().unwrap_or_else(|error| error.into_inner());
        std::mem::take(&mut tracker.events)
    };
    let mut changed = false;
    for event in events {
        match event {
            TrackerEvent::Sent {
                message_id,
                turn,
                at_ms,
            } => changed |= fleet.mark_sent(message_id, turn, at_ms),
            TrackerEvent::TurnEnded {
                turn,
                message_ids,
                stop_reason,
                excerpt,
                at_ms,
            } => {
                for message_id in message_ids {
                    if stop_reason == StopReason::Error {
                        changed |= fleet.mark_interrupted(message_id, at_ms);
                    } else if !matches!(stop_reason, StopReason::ToolUse | StopReason::Aborted)
                        && let Some(excerpt) = &excerpt
                    {
                        changed |= fleet.mark_reply(message_id, turn, excerpt.clone(), at_ms);
                    }
                }
            }
        }
    }
    changed
}

fn reclaim_paused_deliveries(
    fleet: &Fleet,
    agent: AgentId,
    history: &[AgentMessage],
    pending: &mut VecDeque<FleetMessage>,
) -> bool {
    let timestamps: BTreeSet<i64> = history.iter().filter_map(user_timestamp).collect();
    let now = now_ms();
    let (mut reset, updates) = {
        let mut log = fleet.0.deliveries.borrow_mut();
        let mut reset = Vec::new();
        let mut updates = Vec::new();
        for record in &mut log.records {
            if record.status.to != agent || record.status.state != MessageDeliveryState::AgentQueued
            {
                continue;
            }
            if record
                .agent_timestamp
                .is_some_and(|timestamp| timestamps.contains(&timestamp))
            {
                continue;
            }
            record.status.state = MessageDeliveryState::Queued;
            record.status.agent_queued_at_ms = None;
            record.status.updated_at_ms = now;
            record.agent_timestamp = None;
            if let Some(message) = record.message.clone() {
                reset.push((record.status.sequence, message));
            }
            updates.push(record.status.clone());
        }
        (reset, updates)
    };
    if updates.is_empty() {
        return false;
    }
    reset.sort_by_key(|(sequence, _)| *sequence);
    for (_, message) in reset.into_iter().rev() {
        if !pending.iter().any(|pending| pending.id == message.id) {
            pending.push_front(message);
        }
    }
    for status in &updates {
        fleet.emit_delivery_update(status, now);
    }
    true
}

/// Applies confirmed request events and, when pausing or reconfiguring, returns
/// messages that never reached the transcript to the waiting queue in order.
pub(in crate::fleet) fn reconcile_deliveries(
    fleet: Option<&Fleet>,
    tracker: &Mutex<RequestTracker>,
    agent: AgentId,
    history_messages: &[AgentMessage],
    pending: &mut VecDeque<FleetMessage>,
    reclaim: bool,
) {
    let Some(fleet) = fleet else { return };
    let mut changed = sync_delivery_tracker(fleet, tracker);
    if reclaim {
        changed |= reclaim_paused_deliveries(fleet, agent, history_messages, pending);
    }
    if changed {
        let _ = fleet.flush_checkpoint();
    }
}

/// Applies tracker events observed mid-run so status queries stay current.
pub(in crate::fleet) fn flush_tracker(fleet: Option<&Fleet>, tracker: &Mutex<RequestTracker>) {
    if let Some(fleet) = fleet
        && sync_delivery_tracker(fleet, tracker)
    {
        let _ = fleet.flush_checkpoint();
    }
}
