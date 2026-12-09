//! Foreground snapshot and delta replay, command validation, and protocol errors for the desktop UI.

use std::{collections::HashSet, sync::OnceLock};

use kiana_session_core::work_protocol::{
    envelope::EventEnvelope,
    errors::{ErrorCode, MessageArg, ProtocolError, SuggestedAction, UiState},
    foreground::{ForegroundReplay, ReplayEffect, ReplayState},
    framing::MAX_LINE_BYTES,
    manifest,
};
use serde::Deserialize;

pub use kiana_session_core::work_protocol::{
    errors::UiError,
    foreground::{ForegroundDelta, ForegroundSnapshot},
};

pub use kiana_protocol::mesh_sync::status::SyncStatus;

/// Replays foreground protocol events and disables writes until the client has a current view.
#[derive(Debug, Default)]
pub struct ForegroundStateEngine {
    replay: ForegroundReplay,
    resync_required: bool,
}

impl ForegroundStateEngine {
    /// Reports the current sync state, including whether a fresh snapshot is required.
    pub fn status(&self) -> SyncStatus {
        if self.replay.state() == ReplayState::Offline {
            return SyncStatus::Offline;
        }
        if self.resync_required {
            return SyncStatus::ResyncRequired;
        }
        match self.replay.state() {
            ReplayState::AwaitingSnapshot => SyncStatus::AwaitingSnapshot,
            ReplayState::Current => SyncStatus::Current,
            ReplayState::ResnapshotRequired => SyncStatus::ResyncRequired,
            ReplayState::Offline => SyncStatus::Offline,
        }
    }

    /// Returns the last available foreground snapshot.
    pub fn snapshot(&self) -> Option<&ForegroundSnapshot> {
        self.replay.snapshot()
    }

    /// Returns the sequence watermark of the last available snapshot.
    pub fn last_seq(&self) -> Option<u64> {
        self.snapshot().map(|snapshot| snapshot.watermark_seq)
    }

    /// Borrows the underlying foreground replay state.
    pub fn replay(&self) -> &ForegroundReplay {
        &self.replay
    }

    /// Reports whether sync state or a Work contract mismatch prevents writes.
    pub fn is_read_only(&self, work_uid: &str) -> bool {
        self.status() != SyncStatus::Current || self.replay.is_read_only(work_uid)
    }

    /// Sets the expected contract hash used to validate writes for a Work.
    pub fn expect_contract(&mut self, work_uid: String, contract_hash: String) {
        self.replay.expect_contract(work_uid, contract_hash);
    }

    /// Marks the connection offline and clears any pending resync request.
    pub fn disconnected(&mut self) {
        self.resync_required = false;
        self.replay.disconnected();
    }

    /// Starts replay for a connection restored at the supplied millisecond timestamp.
    pub fn reconnected(&mut self, received_at_ms: u64) {
        self.resync_required = false;
        self.replay.reconnected(received_at_ms);
    }

    /// Checks heartbeat liveness at the supplied millisecond timestamp and updates the sync state.
    pub fn check_liveness(&mut self, now_ms: u64) -> bool {
        let alive = self.replay.check_liveness(now_ms);
        if !alive {
            self.resync_required = false;
        }
        alive
    }

    /// Validates and installs a foreground snapshot, requiring resync if validation fails.
    pub fn install_snapshot(&mut self, snapshot: ForegroundSnapshot) -> Result<(), ErrorCode> {
        let result = self.replay.install_snapshot(snapshot);
        self.resync_required = result.is_err();
        result
    }

    /// Applies a delta to a current snapshot and requests resync if replay fails.
    pub fn apply_delta(&mut self, delta: ForegroundDelta) -> Result<ReplayEffect, ErrorCode> {
        match self.status() {
            SyncStatus::Current => {}
            SyncStatus::AwaitingSnapshot => return self.require_resync(ErrorCode::ResyncRequired),
            SyncStatus::ResyncRequired | SyncStatus::Offline => return Ok(ReplayEffect::Ignored),
        }
        match self.replay.apply_delta(delta) {
            Ok(effect) => Ok(effect),
            Err(error) => self.require_resync(error),
        }
    }

    /// 接收完整的 JSONL 记录，截断或非法记录会要求重新同步。
    pub fn receive_line(
        &mut self,
        line: &[u8],
        received_at_ms: u64,
    ) -> Result<ReplayEffect, ErrorCode> {
        let Some(line) = line.strip_suffix(b"\n") else {
            return self.require_resync(if line.len() > MAX_LINE_BYTES {
                ErrorCode::LineTooLong
            } else {
                ErrorCode::InvalidParams
            });
        };
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.len() > MAX_LINE_BYTES {
            return self.require_resync(ErrorCode::LineTooLong);
        }
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) else {
            return self.require_resync(ErrorCode::InvalidParams);
        };
        let event_type = value
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if self.ignore_while_resyncing(event_type) {
            return Ok(ReplayEffect::Ignored);
        }
        let is_snapshot = event_type == "foreground.snapshot";
        match self.replay.receive_frame(value, received_at_ms) {
            Ok(effect) => {
                if is_snapshot && effect == ReplayEffect::Applied {
                    self.resync_required = false;
                }
                Ok(effect)
            }
            Err(error) => self.require_resync(error),
        }
    }

    /// Replays a decoded event and accepts recovery snapshots and connection events while resyncing.
    pub fn receive(
        &mut self,
        event: EventEnvelope,
        received_at_ms: u64,
    ) -> Result<ReplayEffect, ErrorCode> {
        if self.ignore_while_resyncing(&event.event_type) {
            return Ok(ReplayEffect::Ignored);
        }
        let is_snapshot = event.event_type == "foreground.snapshot";
        match self.replay.receive(event, received_at_ms) {
            Ok(effect) => {
                if is_snapshot && effect == ReplayEffect::Applied {
                    self.resync_required = false;
                }
                Ok(effect)
            }
            Err(error) => self.require_resync(error),
        }
    }

    fn ignore_while_resyncing(&self, event_type: &str) -> bool {
        self.resync_required
            && !matches!(
                event_type,
                "foreground.snapshot" | "server.heartbeat" | "server.connected"
            )
    }

    fn require_resync<T>(&mut self, error: ErrorCode) -> Result<T, ErrorCode> {
        self.resync_required = true;
        Err(error)
    }
}

/// Allowlist of desktop command names derived from the protocol operation map.
#[derive(Debug)]
pub struct OperationMap {
    allowed: HashSet<String>,
}

impl OperationMap {
    /// Returns the operation map compiled into the desktop client.
    pub fn embedded() -> &'static Self {
        static MAP: OnceLock<OperationMap> = OnceLock::new();
        MAP.get_or_init(|| {
            Self::from_json(include_str!(
                "../../../protocol/fixtures/operation_map.json"
            ))
            .expect("valid embedded operation map")
        })
    }

    /// Loads the desktop command allowlist from a JSON operation map.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        #[derive(Deserialize)]
        struct Row {
            operation_id: String,
            wire_command: Option<String>,
            v1_status: String,
        }
        let rows: Vec<Row> = serde_json::from_str(json)?;
        let labels: HashSet<_> = rows.iter().map(|row| row.operation_id.as_str()).collect();
        let allowed = rows
            .iter()
            .filter(|row| row.v1_status == "in")
            .filter_map(|row| row.wire_command.as_deref())
            .chain([
                "approval.decide_batch",
                "config.get",
                "config.set",
                "focus.renew",
            ])
            .filter(|method| !labels.contains(method))
            .map(str::to_owned)
            .collect();
        Ok(Self { allowed })
    }

    /// Rejects unknown commands before the desktop submits them to the host.
    pub fn validate(&self, wire_command: &str) -> Result<(), ErrorCode> {
        if matches!(wire_command, "work.verify" | "work.accept" | "work.reject")
            || manifest()["methods"]
                .get(wire_command)
                .is_some_and(|method| method["deprecated"] == true)
        {
            return Err(ErrorCode::DeprecatedMethod);
        }
        if self.allowed.contains(wire_command) && manifest()["methods"].get(wire_command).is_some()
        {
            return Ok(());
        }
        Err(ErrorCode::CapabilityDenied)
    }
}

/// Converts a protocol failure to a display-safe UI error with the supplied trace ID.
pub fn protocol_ui_error(error: &ProtocolError, trace_id: impl Into<String>) -> UiError {
    let (state, action) = match error.code {
        ErrorCode::Conflict | ErrorCode::SessionBusy | ErrorCode::Busy => (UiState::Conflict, None),
        ErrorCode::RetentionExpired | ErrorCode::IdempotencyExpired | ErrorCode::UiRequestGone => {
            (UiState::Expired, None)
        }
        ErrorCode::ResyncRequired | ErrorCode::SeqGap => (
            UiState::Offline,
            Some(("foreground.snapshot", "action.resync")),
        ),
        _ => (UiState::Error, None),
    };
    let (message_args, retry_after_ms) = if error.code == ErrorCode::LineTooLong {
        (
            vec![MessageArg::Text(format!(
                "A single host frame exceeded the {} MiB limit. Reduce the output size before refreshing.",
                MAX_LINE_BYTES / (1024 * 1024)
            ))],
            None,
        )
    } else {
        (
            error
                .message_args
                .iter()
                .map(|arg| match arg {
                    MessageArg::Text(text) => MessageArg::Text(crate::redact::redact(text, &[])),
                    _ => arg.clone(),
                })
                .collect(),
            error
                .data
                .as_ref()
                .and_then(|data| data["retry_after_ms"].as_u64()),
        )
    };
    UiError {
        state,
        reason: error.code.as_str().into(),
        message_key: ProtocolError::new(error.code).message_key,
        message_args,
        doc_url: None,
        trace_id: crate::redact::redact(&trace_id.into(), &[]),
        retry_after_ms,
        suggested_action: action.map(|(command, label_key)| SuggestedAction {
            command: command.into(),
            label_key: label_key.into(),
        }),
    }
}
