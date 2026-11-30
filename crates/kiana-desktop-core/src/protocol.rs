use std::{collections::HashSet, sync::OnceLock};

use kiana_session_core::work_protocol::{
    envelope::EventEnvelope,
    errors::{ErrorCode, ProtocolError, SuggestedAction, UiState},
    foreground::{ForegroundReplay, ReplayEffect, ReplayState},
    framing::MAX_LINE_BYTES,
    manifest,
};
use serde::Deserialize;

pub use kiana_session_core::work_protocol::{
    errors::UiError,
    foreground::{ForegroundDelta, ForegroundSnapshot},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncStatus {
    AwaitingSnapshot,
    Current,
    ResyncRequired,
    Offline,
}

#[derive(Debug, Default)]
pub struct ForegroundStateEngine {
    replay: ForegroundReplay,
    resync_required: bool,
}

impl ForegroundStateEngine {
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

    pub fn snapshot(&self) -> Option<&ForegroundSnapshot> {
        self.replay.snapshot()
    }

    pub fn last_seq(&self) -> Option<u64> {
        self.snapshot().map(|snapshot| snapshot.watermark_seq)
    }

    pub fn replay(&self) -> &ForegroundReplay {
        &self.replay
    }

    pub fn is_read_only(&self, work_uid: &str) -> bool {
        self.status() != SyncStatus::Current || self.replay.is_read_only(work_uid)
    }

    pub fn expect_contract(&mut self, work_uid: String, contract_hash: String) {
        self.replay.expect_contract(work_uid, contract_hash);
    }

    pub fn disconnected(&mut self) {
        self.resync_required = false;
        self.replay.disconnected();
    }

    pub fn reconnected(&mut self, received_at_ms: u64) {
        self.resync_required = false;
        self.replay.reconnected(received_at_ms);
    }

    pub fn check_liveness(&mut self, now_ms: u64) -> bool {
        let alive = self.replay.check_liveness(now_ms);
        if !alive {
            self.resync_required = false;
        }
        alive
    }

    pub fn install_snapshot(&mut self, snapshot: ForegroundSnapshot) -> Result<(), ErrorCode> {
        let result = self.replay.install_snapshot(snapshot);
        self.resync_required = result.is_err();
        result
    }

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
        let is_snapshot =
            value.get("type").and_then(serde_json::Value::as_str) == Some("foreground.snapshot");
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

    pub fn receive(
        &mut self,
        event: EventEnvelope,
        received_at_ms: u64,
    ) -> Result<ReplayEffect, ErrorCode> {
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

    fn require_resync<T>(&mut self, error: ErrorCode) -> Result<T, ErrorCode> {
        self.resync_required = true;
        Err(error)
    }
}

#[derive(Debug)]
pub struct OperationMap {
    allowed: HashSet<String>,
}

impl OperationMap {
    pub fn embedded() -> &'static Self {
        static MAP: OnceLock<OperationMap> = OnceLock::new();
        MAP.get_or_init(|| {
            Self::from_json(include_str!(
                "../../../protocol/fixtures/operation_map.json"
            ))
            .expect("valid embedded operation map")
        })
    }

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

pub fn protocol_ui_error(error: &ProtocolError, trace_id: impl Into<String>) -> UiError {
    let (state, action) = match error.code {
        ErrorCode::Conflict | ErrorCode::SessionBusy | ErrorCode::Busy => (UiState::Conflict, None),
        ErrorCode::RetentionExpired | ErrorCode::IdempotencyExpired | ErrorCode::UiRequestGone => {
            (UiState::Expired, None)
        }
        ErrorCode::ResyncRequired | ErrorCode::SeqGap | ErrorCode::LineTooLong => (
            UiState::Offline,
            Some(("foreground.snapshot", "action.resync")),
        ),
        _ => (UiState::Error, None),
    };
    UiError {
        state,
        reason: error.code.as_str().into(),
        message_key: ProtocolError::new(error.code).message_key,
        message_args: error
            .message_args
            .iter()
            .map(|arg| match arg {
                kiana_session_core::work_protocol::errors::MessageArg::Text(text) => {
                    kiana_session_core::work_protocol::errors::MessageArg::Text(
                        crate::redact::redact(text, &[]),
                    )
                }
                _ => arg.clone(),
            })
            .collect(),
        doc_url: None,
        trace_id: crate::redact::redact(&trace_id.into(), &[]),
        retry_after_ms: error
            .data
            .as_ref()
            .and_then(|data| data["retry_after_ms"].as_u64()),
        suggested_action: action.map(|(command, label_key)| SuggestedAction {
            command: command.into(),
            label_key: label_key.into(),
        }),
    }
}
