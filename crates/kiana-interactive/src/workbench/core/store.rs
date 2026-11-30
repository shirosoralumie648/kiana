use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use futures::StreamExt;
use kiana_json::js_object::stringify;
use kiana_session_core::work_protocol::{
    MAX_SAFE_SEQ, SCHEMA_VERSION,
    commands::{
        ApprovalDecide, AttentionClaim, FocusRelease, FocusRenew, FocusUse, WorkCommandRequest,
    },
    envelope::{Frame, Request},
    errors::{ErrorCode, MessageArg, ProtocolError, SuggestedAction, UiError, UiState},
    foreground::{
        DeltaEvent, ForegroundDelta, ForegroundEvent, ForegroundReplay, ForegroundSnapshot,
        ReplayEffect,
    },
    hello::{Limits, MAX_DELTA_BYTES, MAX_DELTA_EVENTS},
    manifest,
    partitions::InboxReadParams,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::inbox::InboxView;
use super::source::{ForegroundSource, SourceUpdate, validate_method};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    AwaitingSnapshot,
    Current,
    ResyncRequired,
    Disconnected { last_seq: u64 },
}

type CommandResult = Result<Value, ProtocolError>;

struct Attempt {
    request: Request,
    result: Option<CommandResult>,
}

pub type SharedWorkbenchStore = Rc<RefCell<WorkbenchStore>>;

pub struct WorkbenchStore {
    replay: ForegroundReplay,
    connection: ConnectionState,
    limits: Limits,
    resync_floor: u64,
    writes: CancellationToken,
    configured_read_only: bool,
    access_denied: bool,
    attempts: HashMap<String, Attempt>,
    error: Option<UiError>,
    inbox: InboxView,
    timeline: HashMap<String, Vec<String>>,
}

impl Default for WorkbenchStore {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

impl WorkbenchStore {
    pub fn new(limits: Limits) -> Self {
        Self {
            replay: ForegroundReplay::default(),
            connection: ConnectionState::AwaitingSnapshot,
            limits,
            resync_floor: 0,
            writes: CancellationToken::new(),
            configured_read_only: false,
            access_denied: false,
            attempts: HashMap::new(),
            error: None,
            inbox: InboxView::default(),
            timeline: HashMap::new(),
        }
    }

    pub fn shared(self) -> SharedWorkbenchStore {
        Rc::new(RefCell::new(self))
    }

    pub fn snapshot(&self) -> Option<&ForegroundSnapshot> {
        self.replay.snapshot()
    }

    pub fn connection(&self) -> ConnectionState {
        self.connection
    }

    pub fn last_seq(&self) -> u64 {
        self.snapshot().map_or(0, |snapshot| snapshot.watermark_seq)
    }

    pub fn unknown_events(&self) -> u64 {
        self.replay.unknown_event_count
    }

    pub fn unknown_fields(&self) -> u64 {
        self.replay.unknown_field_count
    }

    pub fn expect_contract(&mut self, work_uid: String, contract_hash: String) {
        self.replay.expect_contract(work_uid, contract_hash);
    }

    pub fn inbox(&self) -> &InboxView {
        &self.inbox
    }

    pub fn set_inbox(&mut self, inbox: InboxView) {
        self.inbox = inbox;
    }

    pub fn timeline(&self, work_uid: &str) -> &[String] {
        self.timeline.get(work_uid).map_or(&[], Vec::as_slice)
    }

    pub fn set_timeline(&mut self, work_uid: String, entries: Vec<String>) {
        self.timeline.insert(work_uid, entries);
    }

    pub fn error(&self) -> Option<&UiError> {
        self.error.as_ref()
    }

    pub fn record_error(&mut self, error: &ProtocolError, trace_id: &str) {
        let mut projected = project_error(error, trace_id);
        if error.code == ErrorCode::CapabilityDenied {
            self.writes.cancel();
            self.access_denied = true;
            projected.reason = "capability_denied".into();
        }
        self.error = Some(projected);
    }

    pub fn is_read_only(&self, work_uid: &str) -> bool {
        self.configured_read_only
            || self.connection != ConnectionState::Current
            || self.replay.is_read_only(work_uid)
            || self.snapshot().is_none_or(|snapshot| snapshot.incomplete)
            || self.is_access_denied()
    }

    pub fn is_access_denied(&self) -> bool {
        self.access_denied
    }

    pub fn set_read_only(&mut self, read_only: bool) {
        if read_only != self.configured_read_only {
            self.writes.cancel();
            self.writes = CancellationToken::new();
            self.configured_read_only = read_only;
        }
    }

    pub fn disconnect(&mut self) {
        self.writes.cancel();
        self.replay.disconnected();
        self.connection = ConnectionState::Disconnected {
            last_seq: self.last_seq(),
        };
        self.error = Some(offline_error());
    }

    pub fn check_liveness(&mut self, now_ms: u64) {
        if !self.replay.check_liveness(now_ms) {
            self.disconnect();
        }
    }

    pub fn install_snapshot(&mut self, snapshot: ForegroundSnapshot) -> Result<(), ProtocolError> {
        self.check_snapshot(&snapshot)?;
        self.replay
            .install_snapshot(snapshot)
            .map_err(ProtocolError::new)?;
        self.snapshot_installed();
        Ok(())
    }

    fn check_snapshot(&mut self, snapshot: &ForegroundSnapshot) -> Result<(), ProtocolError> {
        if snapshot.schema_version < SCHEMA_VERSION {
            self.freeze_for_resync(self.last_seq());
            return Err(ProtocolError::new(ErrorCode::UnsupportedSchema));
        }
        if (self.connection == ConnectionState::ResyncRequired
            && snapshot.watermark_seq < self.resync_floor)
            || self.snapshot().is_some_and(|old| {
                old.session_id == snapshot.session_id && old.watermark_seq > snapshot.watermark_seq
            })
        {
            return self.resync(self.last_seq());
        }
        Ok(())
    }

    fn snapshot_installed(&mut self) {
        self.connection = ConnectionState::Current;
        self.access_denied = false;
        self.resync_floor = 0;
        if self.writes.is_cancelled() {
            self.writes = CancellationToken::new();
        }
        self.inbox = InboxView::default();
        self.timeline.clear();
        self.error = None;
    }

    pub fn apply_delta(&mut self, delta: ForegroundDelta) -> Result<ReplayEffect, ProtocolError> {
        if self.connection != ConnectionState::Current {
            return Ok(ReplayEffect::Ignored);
        }
        let to_seq = delta.to_seq;
        let wire = match serde_json::to_value(&delta) {
            Ok(wire) => wire,
            Err(_) => return self.resync(self.last_seq()),
        };
        self.check_delta(&wire)?;
        let changes = self.projected_changes(&delta)?;
        let applied = match self.replay.apply_delta(delta) {
            Ok(effect) => effect,
            Err(_) => return self.resync(to_seq),
        };
        if applied == ReplayEffect::Applied {
            self.apply_projected_changes(changes);
        }
        Ok(applied)
    }

    pub fn receive_frame(
        &mut self,
        frame: Value,
        now_ms: u64,
    ) -> Result<ReplayEffect, ProtocolError> {
        if matches!(self.connection, ConnectionState::Disconnected { .. }) {
            return Ok(ReplayEffect::Ignored);
        }
        let trace_id = frame["trace_id"].as_str().unwrap_or_default().to_owned();
        let outcome = self.apply_frame(frame, now_ms);
        if let Err(error) = &outcome {
            self.record_error(error, &trace_id);
        }
        outcome
    }

    fn apply_frame(&mut self, frame: Value, now_ms: u64) -> Result<ReplayEffect, ProtocolError> {
        let raw = &frame["payload"];
        let watermark = frame["watermark"].as_u64().unwrap_or_default();
        let event = match Frame::decode(frame.clone()) {
            Ok(Frame::Event(event)) => event,
            Err(ErrorCode::UnsupportedSchema) => {
                self.freeze_for_resync(self.last_seq());
                return Err(ProtocolError::new(ErrorCode::UnsupportedSchema));
            }
            Ok(_) => return Err(ProtocolError::new(ErrorCode::InvalidParams)),
            Err(code) => return Err(ProtocolError::new(code)),
        };
        if event.event_type == "foreground.snapshot" {
            let snapshot: ForegroundSnapshot =
                event.decode_payload().map_err(ProtocolError::new)?;
            self.check_snapshot(&snapshot)?;
            let result = self
                .replay
                .receive_frame(frame, now_ms)
                .map_err(ProtocolError::new)?;
            self.snapshot_installed();
            return Ok(result);
        }
        if self.connection == ConnectionState::ResyncRequired {
            return Ok(ReplayEffect::Ignored);
        }
        if event.event_type == "overflow" {
            return self.resync(watermark);
        }
        if self.connection == ConnectionState::Current
            && manifest()["events"].get(&event.event_type).is_none()
            && (raw["required"] == true || frame["required"] == true)
        {
            return self.resync(watermark);
        }
        let is_delta = event.event_type == "foreground.delta";
        if self.connection == ConnectionState::Current && is_delta {
            // Check the original payload before typed decoding discards additive fields.
            if !self.check_delta(raw)? {
                return Ok(ReplayEffect::Ignored);
            }
        }
        let changes = if self.connection == ConnectionState::Current && is_delta {
            let delta: ForegroundDelta = match event.decode_payload() {
                Ok(delta) => delta,
                Err(_) => return self.resync(watermark),
            };
            self.projected_changes(&delta)?
        } else {
            vec![]
        };
        match self.replay.receive_frame(frame, now_ms) {
            Ok(effect) => {
                if effect == ReplayEffect::Applied {
                    self.apply_projected_changes(changes);
                }
                Ok(effect)
            }
            Err(code) if is_delta || code == ErrorCode::ResyncRequired => self.resync(watermark),
            Err(code) => Err(ProtocolError::new(code)),
        }
    }

    fn check_delta(&mut self, wire: &Value) -> Result<bool, ProtocolError> {
        let event_limit = MAX_DELTA_EVENTS
            .min(self.limits.delta_max_events)
            .min(self.limits.event_retention.max_events);
        let byte_limit = MAX_DELTA_BYTES
            .min(self.limits.delta_max_bytes)
            .min(self.limits.max_line_bytes);
        let last_seq = self.last_seq();
        let Some(events) = wire["events"].as_array() else {
            return self.resync(last_seq);
        };
        let from_seq = wire["from_seq"].as_u64();
        let to_seq = wire["to_seq"].as_u64().filter(|seq| *seq <= MAX_SAFE_SEQ);
        let (Some(from_seq), Some(to_seq)) = (from_seq, to_seq) else {
            return self.resync(to_seq.unwrap_or(last_seq));
        };
        if from_seq > to_seq || events.len() > event_limit || stringify(wire).len() > byte_limit {
            return self.resync(to_seq);
        }
        // Mirror `ForegroundReplay::apply_delta`: ignore already-applied duplicate/stale deltas.
        if to_seq < last_seq || (to_seq == last_seq && from_seq < last_seq) {
            return Ok(false);
        }
        let incompatible = from_seq != last_seq
            || to_seq - last_seq > self.limits.event_retention.max_events as u64
            || events.iter().any(|event| {
                (event["required"] == true || event["payload"]["required"] == true)
                    && event["type"]
                        .as_str()
                        .is_none_or(|name| manifest()["foreground_events"].get(name).is_none())
            });
        if incompatible {
            return self.resync(to_seq);
        }
        Ok(true)
    }

    fn projected_changes(
        &mut self,
        delta: &ForegroundDelta,
    ) -> Result<Vec<(DeltaEvent, ForegroundEvent)>, ProtocolError> {
        let last = self.last_seq();
        let mut events = delta.events.iter().collect::<Vec<_>>();
        events.sort_by_key(|event| event.seq);
        let mut lanes = HashMap::new();
        let mut changes = Vec::new();
        for event in events {
            let previous = lanes.entry(event.work_uid.as_str()).or_insert_with(|| {
                self.replay
                    .lane_seq(&event.work_uid)
                    .unwrap_or(last)
                    .max(last)
            });
            if event.seq <= *previous {
                continue;
            }
            *previous = event.seq;
            match event.typed() {
                Ok(Some(change)) => changes.push((event.clone(), change)),
                Ok(None) => {}
                Err(_) => return self.resync(delta.to_seq),
            }
        }
        Ok(changes)
    }

    fn apply_projected_changes(&mut self, changes: Vec<(DeltaEvent, ForegroundEvent)>) {
        for (event, change) in changes {
            match change {
                ForegroundEvent::EntryAppended(entry)
                    if self.snapshot().is_some_and(|snapshot| {
                        snapshot.work_views.iter().any(|work| {
                            work.work_uid == event.work_uid && work.as_of_seq >= event.seq
                        })
                    }) =>
                {
                    let entries = self.timeline.entry(event.work_uid).or_default();
                    for id in entry.entry_ids {
                        if !entries.contains(&id) {
                            entries.push(id);
                        }
                    }
                }
                ForegroundEvent::InboxAdded(added) => {
                    self.inbox.project_added(added.item, &event.payload);
                }
                ForegroundEvent::InboxRead(read) => self.inbox.project_read(&read.id),
                _ => {}
            }
        }
    }

    fn resync<T>(&mut self, min_seq: u64) -> Result<T, ProtocolError> {
        self.freeze_for_resync(min_seq);
        let error = ProtocolError::new(ErrorCode::ResyncRequired);
        self.error = Some(project_error(&error, ""));
        Err(error)
    }

    fn freeze_for_resync(&mut self, min_seq: u64) {
        self.writes.cancel();
        self.connection = ConnectionState::ResyncRequired;
        self.resync_floor = self.resync_floor.max(min_seq).max(self.last_seq());
    }
}

/// Owns the source and the view projection. Run on the host's LocalSet.
pub struct Workbench {
    pub store: SharedWorkbenchStore,
    source: Rc<dyn ForegroundSource>,
}

impl Workbench {
    pub fn new(source: Rc<dyn ForegroundSource>, store: SharedWorkbenchStore) -> Self {
        Self { source, store }
    }

    pub async fn reload_snapshot(&self) -> Result<(), ProtocolError> {
        let cancel = self.source.cancellation_token();
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ProtocolError::new(ErrorCode::NotInitialized)),
            result = self.source.snapshot() => result,
        };
        match result.and_then(|snapshot| self.store.borrow_mut().install_snapshot(snapshot)) {
            Ok(()) => Ok(()),
            Err(error) => {
                let mut store = self.store.borrow_mut();
                if store.error().is_none() || error.code == ErrorCode::CapabilityDenied {
                    store.record_error(&error, "");
                }
                Err(error)
            }
        }
    }

    pub async fn reconnect(&self) -> Result<(), ProtocolError> {
        // Stay read-only until the source actually returns and installs a snapshot.
        self.reload_snapshot().await
    }

    pub async fn apply_update(
        &self,
        update: Result<SourceUpdate, ProtocolError>,
        now_ms: u64,
    ) -> Result<ReplayEffect, ProtocolError> {
        let result = match update {
            Ok(SourceUpdate::Frame(frame)) => self.store.borrow_mut().receive_frame(frame, now_ms),
            Ok(SourceUpdate::Disconnected) => {
                self.store.borrow_mut().disconnect();
                Ok(ReplayEffect::Ignored)
            }
            Err(error) => {
                let mut store = self.store.borrow_mut();
                if error.code == ErrorCode::ResyncRequired
                    && !matches!(store.connection(), ConnectionState::Disconnected { .. })
                {
                    let last = store.last_seq();
                    store.freeze_for_resync(last.saturating_add(1).min(MAX_SAFE_SEQ));
                }
                store.record_error(&error, "");
                Err(error)
            }
        };
        if matches!(&result, Err(error) if error.code == ErrorCode::ResyncRequired)
            && self.store.borrow().connection() == ConnectionState::ResyncRequired
        {
            // Preserve the triggering error when the source has no new snapshot yet.
            let _ = self.reload_snapshot().await;
        }
        result
    }

    pub fn subscribe(&self) -> super::source::Subscription {
        self.source.subscribe()
    }

    pub async fn run(&self, now_ms: impl Fn() -> u64) {
        let mut updates = self.subscribe();
        let token = self.source.cancellation_token();
        loop {
            let next = tokio::select! {
                biased;
                _ = token.cancelled() => break,
                next = updates.next() => next,
            };
            let Some(update) = next else { break };
            let _ = self.apply_update(update, now_ms()).await;
        }
        if token.is_cancelled() {
            self.store.borrow_mut().disconnect();
        }
    }

    pub fn cancel(&self) {
        self.source.cancel();
        self.store.borrow_mut().disconnect();
    }

    pub async fn read(&self, request: Request) -> CommandResult {
        validate_method(&request, false)?;
        let cancel = self.source.cancellation_token();
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ProtocolError::new(ErrorCode::NotInitialized)),
            result = self.source.read(request) => result,
        }
    }

    pub async fn refresh_inbox(&self, params: &InboxReadParams) -> Result<bool, ProtocolError> {
        let Some((as_of_seq, inbox)) = InboxView::read_page(self, params).await? else {
            return Ok(false);
        };
        let mut store = self.store.borrow_mut();
        if store.connection != ConnectionState::Current
            || as_of_seq != store.last_seq()
            || store.is_access_denied()
        {
            return Ok(false);
        }
        store.inbox = inbox;
        Ok(true)
    }

    pub async fn command(&self, request: Request) -> CommandResult {
        validate_method(&request, true)?;
        let source_token = self.source.cancellation_token();
        let (key, write_token) = {
            let mut store = self.store.borrow_mut();
            let work_uid = request
                .params
                .get("work_uid")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if source_token.is_cancelled() || store.is_read_only(work_uid) {
                return Err(ProtocolError::new(ErrorCode::CapabilityDenied));
            }
            match request.method.as_str() {
                "work.command" => {
                    request
                        .decode_params::<WorkCommandRequest>()
                        .and_then(|command| {
                            command.validate()?;
                            command.expected_revision.ok_or(ErrorCode::InvalidParams)?;
                            Ok(())
                        })
                }
                "focus.use" => request.decode_params::<FocusUse>().and_then(|focus| {
                    if focus.work_uid.is_empty() {
                        Err(ErrorCode::InvalidParams)
                    } else {
                        Ok(())
                    }
                }),
                "focus.renew" => request.decode_params::<FocusRenew>().map(|_| ()),
                "focus.release" => request.decode_params::<FocusRelease>().map(|_| ()),
                "approval.decide" => request.decode_params::<ApprovalDecide>().map(|_| ()),
                "attention.claim" => request.decode_params::<AttentionClaim>().map(|_| ()),
                _ => Ok(()),
            }
            .map_err(ProtocolError::new)?;
            let key = request
                .params
                .get("idempotency_key")
                .and_then(Value::as_str)
                .filter(|key| !key.is_empty())
                .ok_or_else(|| ProtocolError::new(ErrorCode::InvalidParams))?
                .to_owned();
            if let Some(attempt) = store.attempts.get(&key) {
                if attempt.request.method != request.method
                    || attempt.request.params != request.params
                {
                    return Err(ProtocolError::new(ErrorCode::IdempotencyMismatch));
                }
                return attempt.result.clone().unwrap_or_else(|| Err(unconfirmed()));
            }
            store.attempts.insert(
                key.clone(),
                Attempt {
                    request: request.clone(),
                    result: None,
                },
            );
            (key, store.writes.clone())
        };
        let result = tokio::select! {
            biased;
            _ = source_token.cancelled() => return Err(unconfirmed()),
            _ = write_token.cancelled() => return Err(unconfirmed()),
            result = self.source.command(request) => result,
        };
        if source_token.is_cancelled() || write_token.is_cancelled() {
            return Err(unconfirmed());
        }
        self.store
            .borrow_mut()
            .attempts
            .get_mut(&key)
            .expect("reserved key")
            .result = Some(result.clone());
        result
    }
}

fn unconfirmed() -> ProtocolError {
    ProtocolError::with_data(ErrorCode::Conflict, json!({"reason": "write_unconfirmed"}))
}

fn offline_error() -> UiError {
    let mut error = project_error(&ProtocolError::new(ErrorCode::NotInitialized), "");
    error.state = UiState::Offline;
    error.reason = "offline".into();
    error.message_key = "empty.offline".into();
    error.suggested_action = Some(action("hello", "action.reconnect"));
    error
}

fn action(command: &str, label_key: &str) -> SuggestedAction {
    SuggestedAction {
        command: command.into(),
        label_key: label_key.into(),
    }
}

pub fn project_error(error: &ProtocolError, trace_id: &str) -> UiError {
    let data = error.data.as_deref().unwrap_or(&Value::Null);
    let (state, suggested_action) = match error.code {
        ErrorCode::Conflict | ErrorCode::StaleClaim => (
            if error.code == ErrorCode::StaleClaim {
                UiState::Expired
            } else {
                UiState::Conflict
            },
            action("/work status", "action.view_current"),
        ),
        ErrorCode::ResyncRequired | ErrorCode::SeqGap => (
            UiState::Error,
            action("foreground.snapshot", "action.reload_snapshot"),
        ),
        ErrorCode::CapabilityDenied => (
            UiState::Error,
            action("auth.status", "action.request_access"),
        ),
        ErrorCode::NotFound => (UiState::Error, action("/work list", "action.open_work")),
        ErrorCode::RateLimited => (UiState::Error, action("retry", "action.retry")),
        ErrorCode::UnsupportedSchema => (UiState::Error, action("hello", "action.check_protocol")),
        _ => (UiState::Error, action("/work", "action.view_workbench")),
    };
    let reason = error
        .code
        .as_str()
        .trim_start_matches("E_")
        .to_ascii_lowercase();
    let retry_after_ms = data["retry_after_ms"].as_u64();
    let mut message_args = error.message_args.clone();
    if let Some(current) = data["current"].as_object() {
        let fields = [
            "work_uid",
            "revision",
            "owner_epoch",
            "focus_epoch",
            "claim_epoch",
            "owner_client_id",
            "decision_seq",
            "expires_at_ms",
            "status",
            "generation",
        ];
        let current = fields
            .into_iter()
            .filter_map(|key| {
                current
                    .get(key)
                    .filter(|value| !value.is_object() && !value.is_array())
                    .map(|value| {
                        let value = value.as_str().map_or_else(
                            || value.clone(),
                            |text| Value::String(kiana_tui::sanitizer::sanitize_single_line(text)),
                        );
                        (key.to_owned(), value)
                    })
            })
            .collect::<serde_json::Map<_, _>>();
        message_args.push(MessageArg::Text(stringify(&Value::Object(current))));
    }
    if let Some(retry) = retry_after_ms {
        message_args.push(MessageArg::Number(retry.into()));
    }
    UiError {
        state,
        reason: data["reason"].as_str().unwrap_or(&reason).to_owned(),
        message_key: error.message_key.clone(),
        message_args,
        doc_url: data["doc_url"].as_str().map(str::to_owned),
        trace_id: data["trace_id"].as_str().unwrap_or(trace_id).to_owned(),
        retry_after_ms,
        suggested_action: Some(suggested_action),
    }
}
