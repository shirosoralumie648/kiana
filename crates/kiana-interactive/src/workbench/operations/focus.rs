use std::collections::{HashMap, HashSet};

use kiana_session_core::work_protocol::{
    WireState,
    commands::{
        ApprovalRequest, ApprovalState, FOCUS_RENEW_MS, FOCUS_TTL_MS, FocusRelease, FocusRenew,
        FocusUse, RecoveryAction, RecoveryProposal, WriteState,
    },
    envelope::Request,
    errors::{ErrorCode, ProtocolError},
    foreground::{
        FocusCandidate, FocusKind, FocusResolution, FocusSlot, ForegroundReplay,
        ForegroundSnapshot, ReplayState,
    },
    hello::RECONNECT_BACKOFF_MS,
    sanitize::{DeepLink, LinkResolution, resolve_link},
};
use serde_json::json;

use super::{
    i18n::{Locale, MessageKey as Key, state_key},
    request,
};

pub struct FocusLeaseManager {
    client_id: String,
    resolution: FocusResolution,
    epoch: u64,
    read_only: bool,
    next_renew_at_ms: Option<u64>,
    view_pin: Option<String>,
    preselection: Option<DeepLink>,
}

impl FocusLeaseManager {
    pub fn new(client_id: String) -> Self {
        Self {
            client_id,
            resolution: FocusResolution::None,
            epoch: 0,
            read_only: true,
            next_renew_at_ms: None,
            view_pin: None,
            preselection: None,
        }
    }

    /// Install an authoritative focus response or snapshot. `now_ms` uses server time.
    pub fn sync(
        &mut self,
        resolution: FocusResolution,
        epoch: u64,
        now_ms: u64,
        read_only: bool,
    ) -> Result<(), ProtocolError> {
        if epoch < self.epoch
            || matches!(&resolution, FocusResolution::Applied(slot) if slot.focus_epoch != epoch)
        {
            return Err(self.conflict(now_ms));
        }
        let owned_deadline = match &resolution {
            FocusResolution::Applied(slot)
                if slot.owner_client_id == self.client_id && !read_only =>
            {
                Some(slot.lease_expires_at_ms)
            }
            _ => None,
        };
        self.next_renew_at_ms =
            owned_deadline.map(|deadline| deadline.saturating_sub(FOCUS_TTL_MS - FOCUS_RENEW_MS));
        self.resolution = resolution;
        self.epoch = epoch;
        self.read_only = read_only;
        Ok(())
    }

    pub fn disconnected(&mut self) {
        self.read_only = true;
        self.next_renew_at_ms = None;
    }

    pub fn resolution(&self) -> &FocusResolution {
        &self.resolution
    }

    pub fn label(&self, locale: Locale) -> String {
        let kind = match self.resolution {
            FocusResolution::None => FocusKind::None,
            FocusResolution::Applied(_) => FocusKind::Applied,
            FocusResolution::Required => FocusKind::Required,
            FocusResolution::RepairRequired { .. } => FocusKind::RepairRequired,
            FocusResolution::UnsupportedState(_) => return locale.text(Key::Unsupported),
        };
        locale.text(state_key("FocusKind", kind.as_str()))
    }

    pub fn active_slot(&self, now_ms: u64) -> Option<&FocusSlot> {
        match &self.resolution {
            FocusResolution::Applied(slot) if now_ms < slot.lease_expires_at_ms => Some(slot),
            _ => None,
        }
    }

    pub fn steering_epoch(&self, work_uid: &str, now_ms: u64) -> Option<u64> {
        if self.read_only {
            return None;
        }
        self.active_slot(now_ms)
            .filter(|slot| slot.owner_client_id == self.client_id && slot.work_uid == work_uid)
            .map(|slot| slot.focus_epoch)
    }

    /// The caller supplies authoritative root candidates from the foreground snapshot.
    pub fn shortcuts<'a>(
        &self,
        candidates: &'a [FocusCandidate],
        sub_pm_work_uids: &HashSet<&str>,
    ) -> Vec<&'a FocusCandidate> {
        if self.read_only || self.resolution != FocusResolution::Required {
            return Vec::new();
        }
        candidates
            .iter()
            .filter(|candidate| !sub_pm_work_uids.contains(candidate.work_uid.as_str()))
            .take(9)
            .collect()
    }

    pub fn select(
        &self,
        id: &str,
        work_uid: &str,
        is_root_work: bool,
        now_ms: u64,
        idempotency_key: &str,
    ) -> Result<Request, ProtocolError> {
        self.check_writable()?;
        if !is_root_work || work_uid.trim().is_empty() || idempotency_key.trim().is_empty() {
            return Err(ProtocolError::new(ErrorCode::InvalidParams));
        }
        if self
            .active_slot(now_ms)
            .is_some_and(|slot| slot.owner_client_id != self.client_id)
        {
            return Err(self.conflict(now_ms));
        }
        request(
            id,
            "focus.use",
            &FocusUse {
                work_uid: work_uid.into(),
                expected_focus_epoch: self.epoch,
                idempotency_key: Some(idempotency_key.into()),
            },
        )
        .map_err(ProtocolError::new)
    }

    /// Prepare an explicit takeover. WP21 v3 accepts focus.use once the held lease
    /// has expired or its owner has released it.
    pub fn prepare_takeover(
        &self,
        work_uid: &str,
        is_root_work: bool,
        now_ms: u64,
    ) -> Option<Takeover> {
        self.check_writable().ok()?;
        let slot = self.active_slot(now_ms)?;
        (is_root_work && !work_uid.trim().is_empty() && slot.owner_client_id != self.client_id)
            .then(|| Takeover {
                focus_epoch: slot.focus_epoch,
                work_uid: work_uid.into(),
            })
    }

    pub fn confirm_takeover(
        &self,
        takeover: Takeover,
        id: &str,
        now_ms: u64,
        idempotency_key: &str,
    ) -> Result<Request, ProtocolError> {
        if self.epoch != takeover.focus_epoch {
            return Err(self.conflict(now_ms));
        }
        self.select(id, &takeover.work_uid, true, now_ms, idempotency_key)
    }

    /// Poll from the host's timer. A request in flight will not be sent every frame.
    pub fn renew_if_due(&mut self, id: &str, now_ms: u64) -> Result<Option<Request>, ErrorCode> {
        let due = self.next_renew_at_ms.is_some_and(|due| now_ms >= due);
        let Some(slot) = self
            .active_slot(now_ms)
            .filter(|slot| due && !self.read_only && slot.owner_client_id == self.client_id)
        else {
            return Ok(None);
        };
        let renewal = request(
            id,
            "focus.renew",
            &FocusRenew {
                expected_focus_epoch: slot.focus_epoch,
                idempotency_key: None,
            },
        )?;
        self.next_renew_at_ms = Some(now_ms.saturating_add(FOCUS_RENEW_MS));
        Ok(Some(renewal))
    }

    pub fn release(
        &self,
        id: &str,
        now_ms: u64,
        idempotency_key: &str,
    ) -> Result<Request, ProtocolError> {
        self.check_writable()?;
        let Some(slot) = self
            .active_slot(now_ms)
            .filter(|slot| slot.owner_client_id == self.client_id)
        else {
            return Err(self.conflict(now_ms));
        };
        if idempotency_key.trim().is_empty() {
            return Err(ProtocolError::new(ErrorCode::InvalidParams));
        }
        request(
            id,
            "focus.release",
            &FocusRelease {
                expected_focus_epoch: slot.focus_epoch,
                idempotency_key: Some(idempotency_key.into()),
            },
        )
        .map_err(ProtocolError::new)
    }

    pub fn set_pin(&mut self, work_uid: Option<String>) {
        self.view_pin = work_uid;
    }

    pub fn pin(&self) -> Option<&str> {
        self.view_pin.as_deref()
    }

    pub fn preselect(
        &mut self,
        raw: &str,
        lookup: impl FnOnce(&DeepLink) -> LinkResolution,
    ) -> LinkResolution {
        let (resolution, selection) = resolve_link(raw, lookup);
        self.preselection = selection;
        resolution
    }

    pub fn preselection(&self) -> Option<&DeepLink> {
        self.preselection.as_ref()
    }

    pub fn link_label(locale: Locale, resolution: LinkResolution) -> String {
        locale.text(state_key("LinkResolution", resolution.as_str()))
    }

    fn check_writable(&self) -> Result<(), ProtocolError> {
        if self.read_only || matches!(self.resolution, FocusResolution::UnsupportedState(_)) {
            return Err(ProtocolError::new(ErrorCode::CapabilityDenied));
        }
        if matches!(self.resolution, FocusResolution::RepairRequired { .. }) {
            return Err(ProtocolError::new(ErrorCode::FocusRepairRequired));
        }
        Ok(())
    }

    fn conflict(&self, now_ms: u64) -> ProtocolError {
        let slot = self.active_slot(now_ms);
        ProtocolError::with_data(
            ErrorCode::Conflict,
            json!({
                "reason": "focus_epoch_mismatch",
                "current": {
                    "focus_epoch": self.epoch,
                    "work_uid": slot.map(|slot| &slot.work_uid),
                    "owner_client_id": slot.map(|slot| &slot.owner_client_id),
                }
            }),
        )
    }
}

#[must_use]
pub struct Takeover {
    focus_epoch: u64,
    work_uid: String,
}

/// Transport state for a remote client. Pending writes contain correlation IDs only.
pub struct DisconnectGuard {
    replay: ForegroundReplay,
    writes: HashMap<String, WriteState>,
    restart_confirmation: bool,
    enabled: bool,
    read_only: bool,
}

impl DisconnectGuard {
    pub fn new(enabled: bool, read_only: bool) -> Self {
        Self {
            replay: ForegroundReplay::default(),
            writes: HashMap::new(),
            restart_confirmation: false,
            enabled,
            read_only,
        }
    }

    pub fn configure(&mut self, enabled: bool, read_only: bool) {
        self.enabled = enabled;
        self.read_only = read_only;
    }

    pub fn replay(&self) -> &ForegroundReplay {
        &self.replay
    }

    pub fn apply_delta(
        &mut self,
        delta: kiana_session_core::work_protocol::foreground::ForegroundDelta,
    ) -> Result<(), ErrorCode> {
        self.replay.apply_delta(delta).map(|_| ())
    }

    pub fn install(&mut self, snapshot: ForegroundSnapshot) -> Result<(), ErrorCode> {
        self.replay.install_snapshot(snapshot)
    }

    pub fn banner(&self, locale: Locale) -> Option<String> {
        if !self.enabled {
            None
        } else if self.replay.state() == ReplayState::Offline {
            Some(locale.text(Key::Offline))
        } else if self.read_only
            || self.restart_confirmation
            || self.replay.state() != ReplayState::Current
        {
            Some(locale.text(Key::ReadOnly))
        } else {
            None
        }
    }

    pub fn can_write(&self, work_uid: &str) -> bool {
        self.enabled
            && !self.read_only
            && !self.restart_confirmation
            && !self.replay.is_read_only(work_uid)
    }

    pub fn begin_write(&mut self, id: String, work_uid: &str) -> Result<(), ErrorCode> {
        if !self.can_write(work_uid) {
            return Err(ErrorCode::CapabilityDenied);
        }
        if id.trim().is_empty() {
            return Err(ErrorCode::InvalidParams);
        }
        if self.writes.contains_key(&id) {
            return Err(ErrorCode::Conflict);
        }
        self.writes.insert(id, WriteState::Held);
        Ok(())
    }

    pub fn write_state(&self, id: &str) -> Option<WriteState> {
        self.writes.get(id).copied()
    }

    pub fn settle_write(&mut self, id: &str, result: Result<(), &ProtocolError>) {
        if let Some(state @ (WriteState::Held | WriteState::Unknown)) = self.writes.get_mut(id) {
            *state = match result {
                Ok(()) => WriteState::Committed,
                Err(error) if error.code == ErrorCode::Timeout => WriteState::Unknown,
                Err(_) => WriteState::Failed,
            };
        }
    }

    pub fn disconnected(&mut self) {
        self.replay.disconnected();
        for state in self.writes.values_mut() {
            *state = state.after_disconnect();
        }
    }

    pub fn reconnected(&mut self, now_ms: u64) {
        self.replay.reconnected(now_ms);
    }

    pub fn server_restarted(&mut self, now_ms: u64) {
        self.disconnected();
        self.replay = ForegroundReplay::default();
        self.replay.reconnected(now_ms);
        self.restart_confirmation = true;
    }

    pub fn confirm_restart(&mut self) -> bool {
        if self.replay.state() != ReplayState::Current || !self.restart_confirmation {
            return false;
        }
        self.restart_confirmation = false;
        true
    }

    pub fn retry_after_ms(attempt: usize) -> u64 {
        RECONNECT_BACKOFF_MS[attempt.min(RECONNECT_BACKOFF_MS.len() - 1)]
    }

    pub fn approval_actionable(&self, approval: &ApprovalRequest, now_ms: u64) -> bool {
        self.can_write(&approval.binding.work_uid)
            && now_ms < approval.deadline_at_ms
            && approval.status == WireState::Known(ApprovalState::Pending)
    }
}

/// A single, explicit recovery selection from the proposals issued for this incident.
pub struct RecoverySelection<'a> {
    proposals: &'a [RecoveryProposal],
    selected: Option<&'a RecoveryProposal>,
    expires_at_ms: u64,
    submitted: bool,
}

impl<'a> RecoverySelection<'a> {
    pub fn new(proposals: &'a [RecoveryProposal], expires_at_ms: u64) -> Self {
        Self {
            proposals,
            selected: None,
            expires_at_ms,
            submitted: false,
        }
    }

    pub fn choose(&mut self, action: RecoveryAction) -> Result<(), ErrorCode> {
        if self.submitted {
            return Err(ErrorCode::Conflict);
        }
        let proposal = self
            .proposals
            .iter()
            .find(|proposal| proposal.action == action);
        self.selected = proposal;
        proposal.map(|_| ()).ok_or(ErrorCode::NotFound)
    }

    pub fn confirm(
        &mut self,
        confirmations: u32,
        now_ms: u64,
    ) -> Result<RecoveryAction, ErrorCode> {
        if self.submitted || now_ms >= self.expires_at_ms {
            return Err(ErrorCode::Conflict);
        }
        let proposal = self.selected.ok_or(ErrorCode::InvalidParams)?;
        let floor = if proposal.action == RecoveryAction::RestoreWorkspace {
            2
        } else {
            1
        };
        if confirmations < proposal.confirmations.max(floor) {
            return Err(ErrorCode::InvalidParams);
        }
        self.submitted = true;
        Ok(proposal.action)
    }
}
