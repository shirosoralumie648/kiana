//! Foreground snapshots and delta payloads for a client's active Work view.

use std::collections::{HashMap, HashSet};

use kiana_json::js_object::stringify;
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::envelope::{EventEnvelope, Frame, decode};
use super::errors::ErrorCode;
use super::hello::{MAX_DELTA_BYTES, MAX_DELTA_EVENTS, OFFLINE_AFTER_MS, SNAPSHOT_MAX_WORKS};
use super::partitions::InboxItem;
use super::{MAX_SAFE_SEQ, SCHEMA_VERSION, WireState, safe_seq, serialize_seq};

mod coalesce;

pub use coalesce::{COALESCE_MAX_ENTRIES, COALESCE_WINDOW_MS, coalesce_entries};

wire_enum!("Resolution mode currently reported for the foreground focus.", FocusKind {
    None => "none",
    Applied => "applied",
    Required => "required",
    RepairRequired => "repair_required",
});

/// Holder and Work associated with a focus lease at a specific epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusSlot {
    pub work_uid: String,
    pub focus_epoch: u64,
    pub owner_client_id: String,
    pub lease_expires_at_ms: u64,
}

/// Foreground focus assignment or a choice of candidates when focus is ambiguous.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusResolution {
    None,
    Applied(FocusSlot),
    Required,
    RepairRequired { repair_reason: String },
    UnsupportedState(String),
}

impl Serialize for FocusResolution {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (resolution, extra_fields) = match self {
            Self::None => (FocusKind::None.as_str(), 0),
            Self::Applied(_) => (FocusKind::Applied.as_str(), 4),
            Self::Required => (FocusKind::Required.as_str(), 0),
            Self::RepairRequired { .. } => (FocusKind::RepairRequired.as_str(), 1),
            Self::UnsupportedState(raw) => (raw.as_str(), 0),
        };
        let mut map = serializer.serialize_map(Some(1 + extra_fields))?;
        map.serialize_entry("resolution", resolution)?;
        match self {
            Self::Applied(slot) => {
                map.serialize_entry("work_uid", &slot.work_uid)?;
                map.serialize_entry("focus_epoch", &slot.focus_epoch)?;
                map.serialize_entry("owner_client_id", &slot.owner_client_id)?;
                map.serialize_entry("lease_expires_at_ms", &slot.lease_expires_at_ms)?;
            }
            Self::RepairRequired { repair_reason } => {
                map.serialize_entry("repair_reason", repair_reason)?;
            }
            _ => {}
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for FocusResolution {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let resolution = value["resolution"]
            .as_str()
            .ok_or_else(|| serde::de::Error::custom("missing focus resolution"))?;
        match resolution {
            "none" if value.as_object().is_some_and(|object| object.len() == 1) => Ok(Self::None),
            "none" => Err(serde::de::Error::custom("unexpected fields in empty focus")),
            "applied" => serde_json::from_value(value)
                .map(Self::Applied)
                .map_err(serde::de::Error::custom),
            "required" => Ok(Self::Required),
            "repair_required" => {
                let repair_reason = value["repair_reason"]
                    .as_str()
                    .ok_or_else(|| serde::de::Error::custom("missing focus repair reason"))?;
                Ok(Self::RepairRequired {
                    repair_reason: repair_reason.into(),
                })
            }
            unknown => Ok(Self::UnsupportedState(unknown.into())),
        }
    }
}

/// Work that can be selected as the foreground focus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusCandidate {
    pub work_uid: String,
    pub reference: String,
}

/// Inbox badge totals displayed with the foreground projection.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxCounts {
    pub receipt: u32,
    pub failure: u32,
    pub needs_user: u32,
    pub approval: u32,
    pub unread: u32,
}

wire_enum!("Lifecycle state of a Work on the foreground projection.", WorkLifecycle {
    Open => "Open",
    Running => "Running",
    AwaitingApproval => "AwaitingApproval",
    Submitted => "Submitted",
    Accepted => "Accepted",
    UserAcceptedUnverified => "UserAcceptedUnverified",
    NeedsManualReconciliation => "NeedsManualReconciliation",
    Rejected => "Rejected",
    Closed => "Closed",
    Archived => "Archived",
});

wire_enum!("Current state of a foreground run.", RunState {
    Pending => "Pending",
    Running => "Running",
    AwaitingApproval => "AwaitingApproval",
    Terminal => "Terminal",
});

wire_enum!("Final outcome of a completed foreground run.", TerminalOutcome {
    Success => "Success",
    Failed => "Failed",
    TimedOut => "TimedOut",
    Cancelled => "Cancelled",
    Interrupted => "Interrupted",
});

/// Terminal run outcome attached to the foreground view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunTerminal {
    pub state: WireState<RunState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal: Option<WireState<TerminalOutcome>>,
}

wire_enum!("Current verification or lifecycle status of a receipt.", ReceiptStatus {
    Completed => "Completed",
    Partial => "Partial",
    Failed => "Failed",
    Cancelled => "Cancelled",
    Interrupted => "Interrupted",
});

wire_enum!("Evaluation verdict associated with foreground acceptance.", Verdict {
    Passed => "Passed",
    Failed => "Failed",
    Unverified => "Unverified",
    Unverifiable => "Unverifiable",
    UserAcceptedUnverified => "UserAcceptedUnverified",
    SpecTestConflict => "SpecTestConflict",
});

wire_enum!("Outcome of an acceptance gate.", GateOutcome {
    Accept => "Accept",
    Reject => "Reject",
    StaySubmitted => "StaySubmitted",
    Superseded => "Superseded",
    NeedsManualReconciliation => "NeedsManualReconciliation",
    SpecTestConflict => "SpecTestConflict",
});

/// Evidence that the available test result conflicts with the Work specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecTestConflict {
    pub frozen_clause_refs: Vec<String>,
    pub reproduction_evidence_refs: Vec<String>,
}

/// Foreground acceptance state, observation, and optional conflict details.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptanceView {
    pub verdict: Option<WireState<Verdict>>,
    pub gate_outcome: Option<WireState<GateOutcome>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec_test_conflict: Option<SpecTestConflict>,
}

impl AcceptanceView {
    fn is_unsupported(&self) -> bool {
        unsupported(&self.verdict) || unsupported(&self.gate_outcome)
    }

    /// Checks that acceptance state and evidence fields form a consistent projection.
    pub fn validate(&self) -> Result<(), ErrorCode> {
        let conflict = self.verdict == Some(Verdict::SpecTestConflict.into())
            || self.gate_outcome == Some(GateOutcome::SpecTestConflict.into());
        if conflict
            && (self.verdict != Some(Verdict::SpecTestConflict.into())
                || self.gate_outcome != Some(GateOutcome::SpecTestConflict.into())
                || self.spec_test_conflict.as_ref().is_none_or(|evidence| {
                    evidence.frozen_clause_refs.is_empty()
                        || evidence.reproduction_evidence_refs.is_empty()
                }))
        {
            return Err(ErrorCode::InvalidParams);
        }
        Ok(())
    }
}

/// Budget consumption displayed with a foreground Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetSummary {
    pub used_micro_usd: u64,
    pub limit_micro_usd: Option<u64>,
}

/// Currently pending attention associated with a foreground Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionSummary {
    pub blocking: u32,
    pub open: u32,
}

wire_enum!("Strategy selected for routing a Work operation.", RoutingStrategy {
    SingleAgent => "SingleAgent",
    PmWorkers => "PmWorkers",
});

/// Routing strategy and decision metadata displayed for a foreground Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DynamicRouting {
    pub strategy: WireState<RoutingStrategy>,
    pub fallback_reason: Option<String>,
}

impl Default for DynamicRouting {
    fn default() -> Self {
        Self {
            strategy: RoutingStrategy::SingleAgent.into(),
            fallback_reason: None,
        }
    }
}

/// Current local recovery status for the foreground Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalRepair {
    pub scope: Vec<String>,
    pub generation: u64,
}

/// Dependency between activities included in a deadlock report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitForEdge {
    pub waiting_on: String,
    pub blocked: String,
}

/// Cycle and participants reported for a deadlocked Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeadlockDetected {
    pub wait_for_cycle: Vec<WaitForEdge>,
}

/// Failure information exposed in foreground activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureEvent {
    pub probe_id: String,
    pub observed_at_ms: u64,
    pub message_key: String,
    pub message_args: Vec<String>,
    pub evidence_refs: Vec<String>,
}

/// Client-visible state for one Work in the foreground snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkForegroundView {
    pub work_uid: String,
    pub header_revision: u64,
    pub lifecycle: WireState<WorkLifecycle>,
    pub run_terminal: RunTerminal,
    #[serde(deserialize_with = "super::required_option")]
    pub last_receipt_status: Option<WireState<ReceiptStatus>>,
    pub acceptance: AcceptanceView,
    pub budget_summary: BudgetSummary,
    pub attention_summary: AttentionSummary,
    pub timeline_cursor: String,
    #[serde(deserialize_with = "safe_seq", serialize_with = "serialize_seq")]
    pub as_of_seq: u64,
    pub incomplete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing: Option<DynamicRouting>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_repair: Option<LocalRepair>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadlock_detected: Option<DeadlockDetected>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_event: Option<FailureEvent>,
}

fn unsupported<T>(field: &Option<WireState<T>>) -> bool {
    field.as_ref().is_some_and(WireState::is_unsupported)
}

impl WorkForegroundView {
    /// Reports whether an unknown state prevents the client from fully interpreting the projection.
    pub fn is_unsupported(&self) -> bool {
        self.lifecycle.is_unsupported()
            || self.run_terminal.state.is_unsupported()
            || unsupported(&self.run_terminal.terminal)
            || unsupported(&self.last_receipt_status)
            || self.acceptance.is_unsupported()
            || self
                .routing
                .as_ref()
                .is_some_and(|r| r.strategy.is_unsupported())
    }

    /// Returns the Work's current routing projection.
    pub fn routing(&self) -> DynamicRouting {
        self.routing.clone().unwrap_or_default()
    }

    /// Returns the localization key for an unsupported foreground state, if present.
    pub fn unsupported_label_key(&self) -> Option<&'static str> {
        self.is_unsupported().then_some("state.unsupported")
    }

    fn validate(&self) -> Result<(), ErrorCode> {
        self.acceptance.validate()?;
        if self.work_uid.is_empty() {
            return Err(ErrorCode::InvalidParams);
        }
        if let WireState::Known(state) = self.run_terminal.state
            && (state == RunState::Terminal) != self.run_terminal.terminal.is_some()
        {
            return Err(ErrorCode::InvalidParams);
        }
        Ok(())
    }
}

/// Complete foreground projection at a specified event sequence watermark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForegroundSnapshot {
    pub schema_version: u32,
    pub session_id: String,
    #[serde(deserialize_with = "safe_seq", serialize_with = "serialize_seq")]
    pub watermark_seq: u64,
    pub focus: FocusResolution,
    pub candidates: Vec<FocusCandidate>,
    pub inbox_counts: InboxCounts,
    pub work_views: Vec<WorkForegroundView>,
    pub incomplete: bool,
}

impl ForegroundSnapshot {
    fn validate(&self) -> Result<(), ErrorCode> {
        if self.schema_version < SCHEMA_VERSION {
            return Err(ErrorCode::UnsupportedSchema);
        }
        if self.watermark_seq > MAX_SAFE_SEQ
            || self.work_views.len() > SNAPSHOT_MAX_WORKS
            || (self.focus == FocusResolution::Required && self.candidates.is_empty())
        {
            return Err(ErrorCode::InvalidParams);
        }
        let mut ids = HashSet::new();
        for view in &self.work_views {
            view.validate()?;
            if view.as_of_seq > self.watermark_seq || !ids.insert(&view.work_uid) {
                return Err(ErrorCode::InvalidParams);
            }
        }
        Ok(())
    }
}

wire_enum!("Known event names used to update the foreground view.", ForegroundEventType {
    FocusChanged => "focus_changed",
    EntryAppended => "entry_appended",
    InboxAdded => "inbox_added",
    InboxRead => "inbox_read",
    ReceiptStatusChanged => "receipt_status_changed",
});

/// Delta payload carrying the updated focus assignment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusChanged {
    pub focus: FocusResolution,
    pub candidates: Vec<FocusCandidate>,
}

/// Delta payload announcing an appended Work activity entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryAppended {
    pub entry_ids: Vec<String>,
    pub timeline_cursor: String,
    pub work_view: Option<Box<WorkForegroundView>>,
}

/// Delta payload for a new inbox item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxAdded {
    pub item: InboxItem,
    pub counts: InboxCounts,
}

/// Delta payload carrying read state changes for an inbox item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxReadEvent {
    pub id: String,
    pub counts: InboxCounts,
}

/// Delta payload carrying the updated status of a receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptStatusChanged {
    pub receipt_id: String,
    #[serde(deserialize_with = "super::required_option")]
    pub status: Option<WireState<ReceiptStatus>>,
}

/// Known typed event payloads that change the foreground view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum ForegroundEvent {
    FocusChanged(FocusChanged),
    EntryAppended(EntryAppended),
    InboxAdded(InboxAdded),
    InboxRead(InboxReadEvent),
    ReceiptStatusChanged(ReceiptStatusChanged),
}

/// One typed or extensible event within a foreground delta.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeltaEvent {
    pub work_uid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contract_hash: Option<String>,
    #[serde(deserialize_with = "safe_seq", serialize_with = "serialize_seq")]
    pub seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u64>,
    #[serde(default)]
    pub ids: Vec<String>,
    #[serde(default)]
    pub invalidates: Vec<String>,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    #[serde(rename = "type")]
    pub event_type: String,
    pub payload: Value,
}

impl DeltaEvent {
    /// Decodes a recognized event payload and leaves unknown event types unprojected.
    pub fn typed(&self) -> Result<Option<ForegroundEvent>, ErrorCode> {
        let Some(kind) = ForegroundEventType::ALL
            .iter()
            .find(|kind| kind.as_str() == self.event_type)
        else {
            return Ok(None);
        };
        let payload = self.payload.clone();
        let event = match kind {
            ForegroundEventType::FocusChanged => ForegroundEvent::FocusChanged(decode(payload)?),
            ForegroundEventType::EntryAppended => ForegroundEvent::EntryAppended(decode(payload)?),
            ForegroundEventType::InboxAdded => ForegroundEvent::InboxAdded(decode(payload)?),
            ForegroundEventType::InboxRead => ForegroundEvent::InboxRead(decode(payload)?),
            ForegroundEventType::ReceiptStatusChanged => {
                ForegroundEvent::ReceiptStatusChanged(decode(payload)?)
            }
        };
        Ok(Some(event))
    }
}

/// Ordered client updates between foreground sequence watermarks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ForegroundDelta {
    #[serde(deserialize_with = "safe_seq", serialize_with = "serialize_seq")]
    pub from_seq: u64,
    #[serde(deserialize_with = "safe_seq", serialize_with = "serialize_seq")]
    pub to_seq: u64,
    pub events: Vec<DeltaEvent>,
}

/// Liveness event carrying the current event watermark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heartbeat {
    #[serde(deserialize_with = "safe_seq", serialize_with = "serialize_seq")]
    pub last_seq: u64,
    pub server_time_ms: u64,
}

/// Queue overflow notification indicating which updates may require replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overflow {
    pub dropped_from_seq: u64,
    pub resnapshot_required: bool,
    pub snapshot_ref: String,
}

/// Typed dynamic routing, local repair, and failure updates for a foreground Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum DynamicWorkEvent {
    RoutingChanged(DynamicRouting),
    LocalRepair(LocalRepair),
    DeadlockDetected(DeadlockDetected),
    FailureEvent(FailureEvent),
}

wire_enum!("Client state while reconciling snapshots and incremental events.", ReplayState {
    AwaitingSnapshot => "awaiting_snapshot",
    Current => "current",
    ResnapshotRequired => "resnapshot_required",
    Offline => "offline",
});

wire_enum!("Observable effect of processing a foreground event or delta.", ReplayEffect {
    Applied => "applied",
    Ignored => "ignored",
    Heartbeat => "heartbeat",
});

/// Replay state is a projection. Applying a frame never writes a ledger entry.
#[derive(Debug)]
pub struct ForegroundReplay {
    state: ReplayState,
    snapshot: Option<ForegroundSnapshot>,
    lanes: HashMap<String, u64>,
    contracts: HashMap<String, String>,
    read_only_works: HashSet<String>,
    inbox: Vec<InboxItem>,
    last_frame_at_ms: Option<u64>,
    schema_read_only: bool,
    pub unknown_event_count: u64,
    pub unknown_field_count: u64,
}

impl Default for ForegroundReplay {
    fn default() -> Self {
        Self {
            state: ReplayState::AwaitingSnapshot,
            snapshot: None,
            lanes: HashMap::new(),
            contracts: HashMap::new(),
            read_only_works: HashSet::new(),
            inbox: vec![],
            last_frame_at_ms: None,
            schema_read_only: false,
            unknown_event_count: 0,
            unknown_field_count: 0,
        }
    }
}

impl ForegroundReplay {
    /// Returns the replay machine's current state.
    pub fn state(&self) -> ReplayState {
        self.state
    }

    /// Borrows the last installed foreground snapshot.
    pub fn snapshot(&self) -> Option<&ForegroundSnapshot> {
        self.snapshot.as_ref()
    }

    /// Borrows the current inbox projection.
    pub fn inbox(&self) -> &[InboxItem] {
        &self.inbox
    }

    /// Returns the last observed sequence for the specified Work lane.
    pub fn lane_seq(&self, work_uid: &str) -> Option<u64> {
        self.lanes.get(work_uid).copied()
    }

    /// Reports whether the replay state or contract binding prevents writing to the named Work.
    pub fn is_read_only(&self, work_uid: &str) -> bool {
        self.state != ReplayState::Current
            || self.schema_read_only
            || self.read_only_works.contains(work_uid)
            || self.snapshot.as_ref().is_some_and(|s| {
                s.work_views
                    .iter()
                    .any(|view| view.work_uid == work_uid && view.is_unsupported())
            })
    }

    /// Records the hash that the named Work must match before writes can proceed.
    pub fn expect_contract(&mut self, work_uid: String, contract_hash: String) {
        self.contracts.insert(work_uid, contract_hash);
    }

    /// Marks foreground replay offline after losing the transport.
    pub fn disconnected(&mut self) {
        self.state = ReplayState::Offline;
    }

    /// Restarts replay in the awaiting-snapshot state and updates liveness timing.
    pub fn reconnected(&mut self, received_at_ms: u64) {
        self.state = ReplayState::AwaitingSnapshot;
        self.last_frame_at_ms = Some(received_at_ms);
    }

    /// Checks for missing heartbeats and updates the replay state when the server goes offline.
    pub fn check_liveness(&mut self, now_ms: u64) -> bool {
        if self
            .last_frame_at_ms
            .is_some_and(|last| now_ms.saturating_sub(last) >= OFFLINE_AFTER_MS)
        {
            self.disconnected();
        }
        self.state != ReplayState::Offline
    }

    /// Validates snapshot compatibility and resets replay to its watermark.
    pub fn install_snapshot(&mut self, mut snapshot: ForegroundSnapshot) -> Result<(), ErrorCode> {
        snapshot.validate()?;
        if self.snapshot.as_ref().is_some_and(|old| {
            old.session_id == snapshot.session_id && old.watermark_seq > snapshot.watermark_seq
        }) {
            return self.resync();
        }
        if self
            .snapshot
            .as_ref()
            .is_some_and(|old| old.session_id != snapshot.session_id)
        {
            self.read_only_works.clear();
            self.contracts.clear();
            self.schema_read_only = false;
        }
        self.schema_read_only |= snapshot.schema_version > SCHEMA_VERSION;
        snapshot.incomplete |= matches!(snapshot.focus, FocusResolution::UnsupportedState(_));
        for view in &mut snapshot.work_views {
            view.incomplete |= view.is_unsupported();
        }
        self.lanes.clear();
        self.inbox.clear();
        self.snapshot = Some(snapshot);
        self.state = ReplayState::Current;
        Ok(())
    }

    /// Receives a typed event envelope and applies it to replay at the recorded receipt time.
    pub fn receive(
        &mut self,
        event: EventEnvelope,
        received_at_ms: u64,
    ) -> Result<ReplayEffect, ErrorCode> {
        event.validate()?;
        self.last_frame_at_ms = Some(received_at_ms);
        let newer_schema = event.schema_version > SCHEMA_VERSION;
        let effect = self.apply_envelope(event)?;
        if effect == ReplayEffect::Applied {
            self.schema_read_only |= newer_schema;
        }
        Ok(effect)
    }

    /// Decodes and applies a received frame, updating liveness and projection state as appropriate.
    pub fn receive_frame(
        &mut self,
        frame: Value,
        received_at_ms: u64,
    ) -> Result<ReplayEffect, ErrorCode> {
        let unknown = unknown_fields("EventEnvelope", &frame);
        let Frame::Event(event) = Frame::decode(frame)? else {
            return Err(ErrorCode::InvalidParams);
        };
        let effect = self.receive(event, received_at_ms)?;
        self.unknown_field_count += unknown;
        Ok(effect)
    }

    fn apply_envelope(&mut self, event: EventEnvelope) -> Result<ReplayEffect, ErrorCode> {
        let payload = event.payload;
        match event.event_type.as_str() {
            "server.heartbeat" | "server.connected" => {
                let _: Heartbeat = decode(payload)?;
                return Ok(ReplayEffect::Heartbeat);
            }
            "foreground.snapshot" => {
                if self.state == ReplayState::Offline {
                    return Ok(ReplayEffect::Ignored);
                }
                let unknown = unknown_fields("ForegroundSnapshot", &payload);
                let snapshot: ForegroundSnapshot = decode(payload)?;
                if snapshot.watermark_seq != event.watermark
                    || snapshot.schema_version != event.schema_version
                {
                    return Err(ErrorCode::InvalidParams);
                }
                self.install_snapshot(snapshot)?;
                self.unknown_field_count += unknown;
                return Ok(ReplayEffect::Applied);
            }
            _ => {}
        }
        if self.state != ReplayState::Current {
            return Ok(ReplayEffect::Ignored);
        }
        if event.event_type == "foreground.delta" {
            if stringify(&payload).len() > MAX_DELTA_BYTES {
                return self.resync();
            }
            let unknown = unknown_fields("ForegroundDelta", &payload);
            let delta: ForegroundDelta = decode(payload)?;
            if delta.to_seq != event.watermark {
                return Err(ErrorCode::InvalidParams);
            }
            let effect = self.apply_delta(delta)?;
            self.unknown_field_count += unknown;
            return Ok(effect);
        }
        let last = self
            .snapshot
            .as_ref()
            .expect("current snapshot")
            .watermark_seq;
        if event.event_type == "overflow" {
            let overflow: Overflow = decode(payload)?;
            if !overflow.resnapshot_required {
                return Err(ErrorCode::InvalidParams);
            }
            return self.resync();
        }
        if event.watermark < last
            || self
                .lanes
                .get(&event.work_uid)
                .is_some_and(|seq| event.seq <= *seq)
        {
            return Ok(ReplayEffect::Ignored);
        }
        let spec = &super::manifest()["events"][&event.event_type];
        let unknown_fields = spec["payload"]
            .as_str()
            .map_or(0, |name| unknown_fields(name, &payload));
        let dynamic = match event.event_type.as_str() {
            "work.routing_changed" => Some(DynamicWorkEvent::RoutingChanged(decode(payload)?)),
            "work.local_repair" => Some(DynamicWorkEvent::LocalRepair(decode(payload)?)),
            "work.deadlock_detected" => Some(DynamicWorkEvent::DeadlockDetected(decode(payload)?)),
            "work.failure_event" => Some(DynamicWorkEvent::FailureEvent(decode(payload)?)),
            _ => None,
        };
        self.lanes.insert(event.work_uid.clone(), event.seq);
        self.unknown_field_count += unknown_fields;
        if self.check_contract(&event.work_uid, Some(&event.contract_hash)) {
            match dynamic {
                Some(DynamicWorkEvent::RoutingChanged(routing)) => {
                    self.update_view(&event.work_uid, event.seq, |view| {
                        view.routing = Some(routing)
                    });
                }
                Some(DynamicWorkEvent::LocalRepair(repair)) => {
                    self.update_view(&event.work_uid, event.seq, |view| {
                        if view
                            .local_repair
                            .as_ref()
                            .is_none_or(|old| old.generation <= repair.generation)
                        {
                            view.local_repair = Some(repair);
                        }
                    });
                }
                Some(DynamicWorkEvent::DeadlockDetected(deadlock)) => {
                    self.update_view(&event.work_uid, event.seq, |view| {
                        view.deadlock_detected = Some(deadlock)
                    });
                }
                Some(DynamicWorkEvent::FailureEvent(failure)) => {
                    self.update_view(&event.work_uid, event.seq, |view| {
                        view.failure_event = Some(failure)
                    });
                }
                _ => {}
            }
        }
        // Standalone fact events may arrive ahead of their authoritative foreground delta.
        // Their sequence stays in the lane; only foreground frames and unknown types carry
        // the foreground cursor forward.
        if spec.is_null() {
            self.unknown_event_count += 1;
            self.snapshot
                .as_mut()
                .expect("current snapshot")
                .watermark_seq = event.watermark;
        }
        Ok(ReplayEffect::Applied)
    }

    /// Replays an ordered foreground delta subject to sequence and contract checks.
    pub fn apply_delta(&mut self, delta: ForegroundDelta) -> Result<ReplayEffect, ErrorCode> {
        if self.state != ReplayState::Current {
            return Ok(ReplayEffect::Ignored);
        }
        let last = self
            .snapshot
            .as_ref()
            .expect("current snapshot")
            .watermark_seq;
        if delta.events.len() > MAX_DELTA_EVENTS
            || delta.to_seq > MAX_SAFE_SEQ
            || delta.from_seq > delta.to_seq
            || wire_bytes(&delta)? > MAX_DELTA_BYTES
        {
            return self.resync();
        }
        if delta.to_seq < last || (delta.to_seq == last && delta.from_seq < last) {
            return Ok(ReplayEffect::Ignored);
        }
        if delta.from_seq != last {
            return self.resync();
        }

        let mut events = delta.events;
        events.sort_by_key(|event| event.seq);
        let mut seen = HashSet::new();
        let mut validated = Vec::new();
        let mut unknown_fields = 0;
        for event in &events {
            if event.seq > delta.to_seq {
                return self.resync();
            }
            if event.seq <= last
                || self
                    .lanes
                    .get(&event.work_uid)
                    .is_some_and(|seq| event.seq <= *seq)
                || !seen.insert((&event.work_uid, event.seq))
            {
                continue;
            }
            let typed = event.typed()?;
            if let Some(shape) =
                super::manifest()["foreground_events"][&event.event_type]["payload"].as_str()
            {
                unknown_fields += self::unknown_fields(shape, &event.payload);
            }
            match &typed {
                Some(ForegroundEvent::FocusChanged(change))
                    if change.focus == FocusResolution::Required
                        && change.candidates.is_empty() =>
                {
                    return Err(ErrorCode::InvalidParams);
                }
                Some(ForegroundEvent::EntryAppended(entry)) => {
                    if let Some(view) = &entry.work_view {
                        view.validate()?;
                        if view.work_uid != event.work_uid || view.as_of_seq > event.seq {
                            return Err(ErrorCode::InvalidParams);
                        }
                    }
                }
                _ => {}
            }
            validated.push((event, typed));
        }
        self.unknown_field_count += unknown_fields;

        for (event, typed) in validated {
            let lane = self.lanes.entry(event.work_uid.clone()).or_default();
            *lane = (*lane).max(event.seq);
            if !self.check_contract(&event.work_uid, event.contract_hash.as_deref()) {
                continue;
            }
            self.apply_change(event, typed);
        }
        self.snapshot
            .as_mut()
            .expect("current snapshot")
            .watermark_seq = delta.to_seq;
        Ok(ReplayEffect::Applied)
    }

    fn resync<T>(&mut self) -> Result<T, ErrorCode> {
        self.state = ReplayState::ResnapshotRequired;
        Err(ErrorCode::ResyncRequired)
    }

    fn check_contract(&mut self, work_uid: &str, hash: Option<&str>) -> bool {
        if work_uid.is_empty() {
            return true;
        }
        if let Some(hash) = hash {
            let expected = self
                .contracts
                .entry(work_uid.to_owned())
                .or_insert_with(|| hash.to_owned());
            if expected != hash {
                self.read_only_works.insert(work_uid.to_owned());
            }
        }
        !self.read_only_works.contains(work_uid)
    }

    fn apply_change(&mut self, event: &DeltaEvent, change: Option<ForegroundEvent>) {
        let snapshot = self.snapshot.as_mut().expect("current snapshot");
        match change {
            Some(ForegroundEvent::FocusChanged(change)) => {
                snapshot.focus = change.focus;
                snapshot.candidates = change.candidates;
                snapshot.incomplete |=
                    matches!(snapshot.focus, FocusResolution::UnsupportedState(_));
            }
            Some(ForegroundEvent::EntryAppended(change)) => {
                if let Some(view) = change.work_view {
                    let mut view = *view;
                    view.incomplete |= view.is_unsupported();
                    if let Some(current) = snapshot
                        .work_views
                        .iter_mut()
                        .find(|work| work.work_uid == event.work_uid)
                    {
                        if current.as_of_seq <= view.as_of_seq {
                            *current = view;
                        }
                    } else if snapshot.work_views.len() < SNAPSHOT_MAX_WORKS {
                        snapshot.work_views.push(view);
                    } else {
                        snapshot.incomplete = true;
                    }
                }
                self.update_view(&event.work_uid, event.seq, |view| {
                    view.timeline_cursor = change.timeline_cursor
                });
            }
            Some(ForegroundEvent::InboxAdded(change)) => {
                if !self.inbox.iter().any(|item| {
                    item.id == change.item.id || item.dedup_key == change.item.dedup_key
                }) {
                    self.inbox.push(change.item);
                }
                snapshot.inbox_counts = change.counts;
            }
            Some(ForegroundEvent::InboxRead(change)) => {
                if let Some(item) = self.inbox.iter_mut().find(|item| item.id == change.id) {
                    item.read = true;
                }
                snapshot.inbox_counts = change.counts;
            }
            Some(ForegroundEvent::ReceiptStatusChanged(change)) => {
                self.update_view(&event.work_uid, event.seq, |view| {
                    view.last_receipt_status = change.status
                });
            }
            None => self.unknown_event_count += 1,
        }
    }

    fn update_view(
        &mut self,
        work_uid: &str,
        seq: u64,
        update: impl FnOnce(&mut WorkForegroundView),
    ) {
        let snapshot = self.snapshot.as_mut().expect("current snapshot");
        if let Some(view) = snapshot
            .work_views
            .iter_mut()
            .find(|view| view.work_uid == work_uid)
            && view.as_of_seq <= seq
        {
            update(view);
            view.as_of_seq = seq;
            view.incomplete |= view.is_unsupported();
        }
    }
}

fn wire_bytes(value: &impl Serialize) -> Result<usize, ErrorCode> {
    let value = serde_json::to_value(value).map_err(|_| ErrorCode::InvalidParams)?;
    Ok(stringify(&value).len())
}

fn unknown_fields(name: &str, value: &Value) -> u64 {
    count_unknown_fields(&super::manifest()["types"][name], value)
}

fn count_unknown_fields(schema: &Value, value: &Value) -> u64 {
    if let Some(reference) = schema["$ref"]
        .as_str()
        .and_then(|name| name.strip_prefix("#/$defs/"))
    {
        return unknown_fields(reference, value);
    }
    if let Some(options) = schema["oneOf"]
        .as_array()
        .or_else(|| schema["anyOf"].as_array())
    {
        return options
            .iter()
            .find(|option| {
                option["type"] != "null"
                    && option["properties"].as_object().is_none_or(|fields| {
                        fields.iter().all(|(key, schema)| {
                            schema
                                .get("const")
                                .is_none_or(|constant| constant == &value[key])
                        })
                    })
            })
            .map_or(0, |option| count_unknown_fields(option, value));
    }
    if let (Some(fields), Some(object)) = (schema["properties"].as_object(), value.as_object()) {
        return object
            .iter()
            .map(|(key, val)| {
                fields
                    .get(key)
                    .map_or(1, |field| count_unknown_fields(field, val))
            })
            .sum();
    }
    if let (Some(items), Some(values)) = (schema.get("items"), value.as_array()) {
        return values
            .iter()
            .map(|value| count_unknown_fields(items, value))
            .sum();
    }
    0
}
