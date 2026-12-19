//! Session-local fast mode preference, provider eligibility, and cooldowns.

use std::time::Duration;

use crate::timers::Instant;
use serde_json::Value;

use crate::types::Model;

pub const FAST_MODE_BETA_HEADER: &str = "fast-mode-2026-02-01";
pub const FAST_MODE_SHORT_RETRY_THRESHOLD_MS: u64 = 20_000;
pub const FAST_MODE_COOLDOWN_FLOOR_MS: u64 = 600_000;
pub const FAST_MODE_FALLBACK_HOLD_MS: u64 = 1_800_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastModeUnavailableReason {
    ModelDoesNotSupportFastMode,
    NotEnabledForAccount,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastModeState {
    Off,
    On,
    Cooldown { remaining_ms: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastModeRateLimitAction {
    RetryFast { delay_ms: u64 },
    EnterCooldown { cooldown_ms: u64 },
}

pub fn model_supports_fast_mode(model: &Model) -> bool {
    model
        .compat
        .as_ref()
        .and_then(|compat| compat.get("supportsFastMode"))
        .and_then(Value::as_bool)
        == Some(true)
}

pub fn is_fast_mode_not_enabled_error(status: Option<u16>, message: &str) -> bool {
    status == Some(400) && message.contains("Fast mode is not enabled")
}

#[derive(Debug)]
pub struct FastModeRuntime {
    user_enabled: bool,
    per_session_opt_in: bool,
    session_disabled_reason: Option<FastModeUnavailableReason>,
    cooldown_until: Option<Instant>,
}

impl FastModeRuntime {
    pub fn new(settings_enabled: bool, per_session_opt_in: bool) -> Self {
        Self {
            user_enabled: settings_enabled && !per_session_opt_in,
            per_session_opt_in,
            session_disabled_reason: None,
            cooldown_until: None,
        }
    }

    pub fn per_session_opt_in(&self) -> bool {
        self.per_session_opt_in
    }

    pub fn unavailable_reason(&self, model: Option<&Model>) -> Option<FastModeUnavailableReason> {
        self.session_disabled_reason.or_else(|| {
            (!model.is_some_and(model_supports_fast_mode))
                .then_some(FastModeUnavailableReason::ModelDoesNotSupportFastMode)
        })
    }

    pub fn state(&self, model: Option<&Model>) -> FastModeState {
        if !self.user_enabled || self.unavailable_reason(model).is_some() {
            return FastModeState::Off;
        }
        if let Some(until) = self.cooldown_until {
            let remaining = until.saturating_duration_since(Instant::now());
            if !remaining.is_zero() {
                return FastModeState::Cooldown {
                    remaining_ms: remaining.as_nanos().div_ceil(1_000_000) as u64,
                };
            }
        }
        FastModeState::On
    }

    pub fn is_effective_for(&self, model: &Model) -> bool {
        self.state(Some(model)) == FastModeState::On
    }

    pub fn set_enabled(
        &mut self,
        enabled: bool,
        model: Option<&Model>,
    ) -> Result<FastModeState, String> {
        if enabled && let Some(reason) = self.unavailable_reason(model) {
            return Err(match reason {
                FastModeUnavailableReason::ModelDoesNotSupportFastMode => match model {
                    Some(model) => format!("Fast mode is not available for {}", model.name),
                    None => "Fast mode is not available without a model".into(),
                },
                FastModeUnavailableReason::NotEnabledForAccount => {
                    "Fast mode is not enabled for this account".into()
                }
            });
        }
        self.user_enabled = enabled;
        Ok(self.state(model))
    }

    pub fn handle_rate_limit(&mut self, retry_after_ms: Option<u64>) -> FastModeRateLimitAction {
        if let Some(delay_ms) = retry_after_ms
            && delay_ms < FAST_MODE_SHORT_RETRY_THRESHOLD_MS
        {
            return FastModeRateLimitAction::RetryFast { delay_ms };
        }
        let cooldown_ms = retry_after_ms
            .unwrap_or(FAST_MODE_FALLBACK_HOLD_MS)
            .max(FAST_MODE_COOLDOWN_FLOOR_MS);
        self.cooldown_until = Some(Instant::now() + Duration::from_millis(cooldown_ms));
        FastModeRateLimitAction::EnterCooldown { cooldown_ms }
    }

    pub fn handle_not_enabled_error(&mut self) {
        self.session_disabled_reason = Some(FastModeUnavailableReason::NotEnabledForAccount);
        self.cooldown_until = None;
    }
}
