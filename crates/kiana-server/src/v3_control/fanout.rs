//! Manages retained events, client subscriptions, and bounded delivery queues.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use kiana_session_core::work_protocol::{
    MAX_SAFE_SEQ, SCHEMA_VERSION, TRANSPORT_VERSION,
    envelope::{EventEnvelope, EventKind},
    errors::ErrorCode,
    foreground::{ForegroundSnapshot, Heartbeat, Overflow},
    hello::EventRetention,
};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::traits::{Fact, ProtocolResult, wire_error};

const COALESCE_WINDOW_MS: u64 = 30_000;
const COALESCE_MAX_ENTRIES: usize = 20;
const SNAPSHOT_REF: &str = "foreground.snapshot";

#[derive(Clone)]
struct Queued {
    event: Arc<EventEnvelope>,
    first_seq: u64,
    at_ms: u64,
    entries: usize,
    delta: bool,
    lane: String,
}

/// Delivery and overflow counters for one client event queue.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct QueueStats {
    pub queue_depth: usize,
    pub dropped_delta_count: u64,
    pub resync_count: u64,
    pub paused: bool,
}

#[derive(Default)]
struct Queue {
    pending: VecDeque<Queued>,
    overflow: Option<Arc<EventEnvelope>>,
    stats: QueueStats,
}

struct Client {
    capacity: usize,
    queue: Mutex<Queue>,
    notify: Notify,
}

impl Client {
    fn pause(&self, queue: &mut Queue, dropped_from_seq: u64, watermark: u64) {
        queue.stats.dropped_delta_count += queue
            .pending
            .drain(..)
            .filter(|event| event.delta)
            .map(|event| event.entries as u64)
            .sum::<u64>();
        queue.stats.resync_count += 1;
        queue.stats.paused = true;
        queue.overflow = Some(Arc::new(session_event(
            "overflow",
            watermark,
            json!(Overflow {
                dropped_from_seq,
                resnapshot_required: true,
                snapshot_ref: SNAPSHOT_REF.into(),
            }),
        )));
        self.notify.notify_one();
    }

    fn push(&self, queued: Queued) {
        let mut queue = crate::lock_unpoisoned(&self.queue);
        if queue.stats.paused {
            if queued.delta {
                queue.stats.dropped_delta_count += queued.entries as u64;
            }
            return;
        }
        if queued.delta
            && let Some(last) = queue.pending.back_mut()
            && last.delta
            && last.lane == queued.lane
            && last.entries + queued.entries <= COALESCE_MAX_ENTRIES
            && queued.at_ms.saturating_sub(last.at_ms) <= COALESCE_WINDOW_MS
        {
            let old = std::mem::replace(&mut last.event, queued.event);
            let event = Arc::make_mut(&mut last.event);
            let mut events = old.payload["events"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if let Some(next) = event.payload["events"].as_array() {
                events.extend(next.iter().cloned());
            }
            for field in ["ids", "invalidates", "evidence_refs"] {
                let mut union = Vec::new();
                for id in events
                    .iter()
                    .filter_map(|event| event[field].as_array())
                    .flatten()
                {
                    if !union.contains(id) {
                        union.push(id.clone());
                    }
                }
                if let Some(final_event) = events.last_mut() {
                    final_event[field] = Value::Array(union);
                }
            }
            event.payload["from_seq"] = old.payload["from_seq"].clone();
            event.payload["events"] = Value::Array(events);
            last.entries += queued.entries;
            return;
        }

        if queue.pending.len() == self.capacity {
            if queued.delta {
                queue.stats.dropped_delta_count += queued.entries as u64;
            }
            let dropped_from_seq = queue
                .pending
                .front()
                .map_or(queued.first_seq, |first| first.first_seq);
            self.pause(&mut queue, dropped_from_seq, queued.event.seq);
            return;
        }
        queue.pending.push_back(queued);
        self.notify.notify_one();
    }
}

/// Handle to the ordered event queue for a subscribed control client.
#[derive(Clone)]
pub struct Subscription(Arc<Client>);

impl Subscription {
    /// Takes the next available event without waiting.
    pub fn try_recv(&self) -> Option<Arc<EventEnvelope>> {
        let mut queue = crate::lock_unpoisoned(&self.0.queue);
        queue
            .overflow
            .take()
            .or_else(|| queue.pending.pop_front().map(|event| event.event))
    }

    /// Waits for the next event until the client is cancelled or the queue closes.
    pub async fn recv(&self, cancel: &CancellationToken) -> Option<Arc<EventEnvelope>> {
        loop {
            let notified = self.0.notify.notified();
            if let Some(event) = self.try_recv() {
                return Some(event);
            }
            tokio::select! {
                biased;
                () = cancel.cancelled() => return None,
                () = notified => {}
            }
        }
    }

    /// Returns counters for this subscription's queue.
    pub fn stats(&self) -> QueueStats {
        let queue = crate::lock_unpoisoned(&self.0.queue);
        QueueStats {
            queue_depth: queue.pending.len() + usize::from(queue.overflow.is_some()),
            ..queue.stats
        }
    }
}

#[derive(Default)]
struct State {
    seq: u64,
    history: VecDeque<Queued>,
    clients: HashMap<String, std::sync::Weak<Client>>,
}

impl State {
    fn has_gap(&self, since: u64) -> bool {
        since < self.seq
            && self
                .history
                .front()
                .is_none_or(|event| since + 1 < event.first_seq)
    }
}

/// Retains sequenced events and distributes them to bounded client queues.
pub struct Fanout {
    state: Mutex<State>,
    retention: EventRetention,
}

impl Fanout {
    /// Creates an empty event feed with the requested retention settings.
    pub fn new(retention: EventRetention) -> Self {
        Self {
            state: Mutex::new(State::default()),
            retention,
        }
    }

    /// Returns the most recent sequence number assigned to an event.
    pub fn watermark(&self) -> u64 {
        crate::lock_unpoisoned(&self.state).seq
    }

    /// Subscribes a client and queues retained events from its requested resume sequence.
    pub fn subscribe(
        &self,
        client_id: &str,
        capacity: usize,
        since: u64,
        now_ms: u64,
    ) -> ProtocolResult<Subscription> {
        let mut state = crate::lock_unpoisoned(&self.state);
        self.prune(&mut state, now_ms);
        if since > state.seq || state.has_gap(since) {
            return Err(wire_error(ErrorCode::SeqGap));
        }
        let client = Arc::new(Client {
            capacity: capacity.max(1),
            queue: Mutex::new(Queue::default()),
            notify: Notify::new(),
        });
        for queued in state.history.iter().filter(|event| event.event.seq > since) {
            client.push(queued.clone());
        }
        state
            .clients
            .insert(client_id.into(), Arc::downgrade(&client));
        Ok(Subscription(client))
    }

    /// Removes the client subscription from the event feed.
    pub fn unsubscribe(&self, client_id: &str) {
        crate::lock_unpoisoned(&self.state)
            .clients
            .remove(client_id);
    }

    /// Resets delivery for a client after sending a snapshot at the supplied sequence.
    pub fn resnapshot(&self, client_id: &str, seq: u64, now_ms: u64) {
        let mut state = crate::lock_unpoisoned(&self.state);
        self.prune(&mut state, now_ms);
        if let Some(client) = state
            .clients
            .get(client_id)
            .and_then(std::sync::Weak::upgrade)
        {
            let mut queue = crate::lock_unpoisoned(&client.queue);
            if state.has_gap(seq) {
                client.pause(&mut queue, seq + 1, state.seq);
                return;
            }
            let paused = queue.stats.paused;
            queue.pending.retain(|event| event.event.seq > seq);
            queue.overflow = None;
            queue.stats.paused = false;
            drop(queue);
            // A paused client may have missed facts generated while its snapshot was building.
            if paused {
                for queued in state.history.iter().filter(|event| event.event.seq > seq) {
                    client.push(queued.clone());
                }
            }
        }
    }

    fn prune(&self, state: &mut State, now_ms: u64) {
        while state.history.len() > self.retention.max_events
            || state
                .history
                .front()
                .is_some_and(|event| now_ms.saturating_sub(event.at_ms) > self.retention.max_age_ms)
        {
            state.history.pop_front();
        }
    }

    /// Assigns a sequence to a domain fact, retains it, and distributes it to subscribers.
    pub fn publish(
        &self,
        fact: Fact,
        origin: &str,
        trace_id: &str,
        now_ms: u64,
    ) -> ProtocolResult<u64> {
        let mut state = crate::lock_unpoisoned(&self.state);
        let seq = (state.seq + 1).min(MAX_SAFE_SEQ);
        if seq == state.seq {
            return Err(wire_error(ErrorCode::Capacity));
        }
        let delta = fact.event_type == "entry_appended";
        let foreground = matches!(
            fact.event_type,
            "entry_appended"
                | "focus_changed"
                | "inbox_added"
                | "inbox_read"
                | "receipt_status_changed"
        );
        let mut payload = fact.payload;
        if let Some(view) = payload.get_mut("work_view").filter(|view| view.is_object()) {
            view["as_of_seq"] = json!(seq);
        }
        let mut event = session_event(
            if foreground {
                "foreground.delta"
            } else {
                fact.event_type
            },
            seq,
            if foreground {
                let (work_uid, contract_hash, revision, owner_epoch) =
                    fact.work.as_ref().map_or(("", "", 0, 0), |work| {
                        (
                            work.work_uid.as_str(),
                            work.contract_hash.as_str(),
                            work.revision,
                            work.owner_epoch,
                        )
                    });
                json!({"from_seq": state.seq, "to_seq": seq, "events": [{
                    "type": fact.event_type, "seq": seq, "work_uid": work_uid,
                    "contract_hash": (!contract_hash.is_empty()).then_some(contract_hash),
                    "revision": revision, "owner_epoch": owner_epoch, "at_ms": now_ms,
                    "ids": payload["ids"].as_array().cloned().unwrap_or_default(),
                    "invalidates": payload["invalidates"].as_array().cloned().unwrap_or_default(),
                    "evidence_refs": payload["evidence_refs"].as_array().cloned().unwrap_or_default(),
                    "payload": payload,
                }]})
            } else {
                payload
            },
        );
        if foreground
            && event.payload["events"][0]["contract_hash"].is_null()
            && let Some(inner) = event.payload["events"][0].as_object_mut()
        {
            inner.remove("contract_hash");
        }
        event.origin = origin.into();
        event.trace_id = trace_id.into();
        let lane = fact
            .work
            .as_ref()
            .map(|work| work.work_uid.clone())
            .unwrap_or_default();
        if let Some(work) = fact.work
            && !foreground
        {
            event.work_uid = work.work_uid;
            event.contract_hash = work.contract_hash;
            event.revision = work.revision;
            event.owner_epoch = work.owner_epoch;
        }
        event.validate().map_err(wire_error)?;
        let queued = Queued {
            event: Arc::new(event),
            first_seq: seq,
            at_ms: now_ms,
            entries: 1,
            delta,
            lane,
        };
        state.seq = seq;
        state.history.push_back(queued.clone());
        self.prune(&mut state, now_ms);
        state.clients.retain(|_, weak| {
            if let Some(client) = weak.upgrade() {
                client.push(queued.clone());
                true
            } else {
                false
            }
        });
        Ok(seq)
    }

    /// Builds a heartbeat carrying the feed's current sequence watermark.
    pub fn heartbeat(&self, now_ms: u64) -> EventEnvelope {
        heartbeat_at(self.watermark(), now_ms)
    }
}

/// Builds a heartbeat for an explicitly supplied watermark and timestamp.
pub fn heartbeat_at(last_seq: u64, now_ms: u64) -> EventEnvelope {
    session_event(
        "server.heartbeat",
        last_seq,
        json!(Heartbeat {
            last_seq,
            server_time_ms: now_ms,
        }),
    )
}

/// Wraps a foreground snapshot with its sequence watermark for delivery.
pub fn snapshot_event(snapshot: &ForegroundSnapshot) -> EventEnvelope {
    session_event(
        "foreground.snapshot",
        snapshot.watermark_seq,
        json!(snapshot),
    )
}

fn session_event(event_type: &str, seq: u64, payload: Value) -> EventEnvelope {
    EventEnvelope {
        v: TRANSPORT_VERSION,
        schema_version: SCHEMA_VERSION,
        kind: EventKind::Event,
        event_type: event_type.into(),
        work_uid: String::new(),
        contract_hash: String::new(),
        revision: 0,
        owner_epoch: 0,
        seq,
        watermark: seq,
        origin: "srv".into(),
        ids: Vec::new(),
        invalidates: Vec::new(),
        evidence_refs: Vec::new(),
        payload,
        trace_id: uuid::Uuid::new_v4().to_string(),
    }
}
