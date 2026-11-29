use std::collections::HashMap;

use kiana_session_core::work_protocol::{
    WireState,
    commands::WorkCommand,
    envelope::Request,
    errors::ErrorCode,
    partitions::{BudgetNode, BudgetSnapshot, WorkReadParams},
};
use serde_json::json;

use super::{
    WriteTarget,
    governance::BUDGET_RELEASE,
    i18n::{Locale, MessageKey as Key, append_line, display_ref, state_key},
    request,
};

pub const VERIFICATION_RESERVE_PERCENT: u64 = 15;
pub const RESERVATION_TTL_MS: u64 = 120_000;
pub const MAX_DEGRADATION: u8 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedgerAmounts {
    pub verification_reserve_micro_usd: u64,
    pub in_flight_micro_usd: u64,
    pub settled_micro_usd: u64,
}

/// Optional ledger metadata supplied by the host when present in its budget source.
#[derive(Debug, Default)]
pub struct BudgetDetails<'a> {
    pub amounts: HashMap<&'a str, LedgerAmounts>,
    pub degradation: Option<u8>,
    pub blocked: bool,
    pub exhausted_partial: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemainingSource {
    BudgetSnapshot,
    SettledAndInFlight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveRemaining<'a> {
    pub micro_usd: u64,
    pub budget_id: &'a str,
    pub source: RemainingSource,
}

pub struct BudgetPanel<'a> {
    snapshot: Option<&'a BudgetSnapshot>,
    details: BudgetDetails<'a>,
}

impl<'a> BudgetPanel<'a> {
    pub fn new(snapshot: Option<&'a BudgetSnapshot>, details: BudgetDetails<'a>) -> Self {
        Self { snapshot, details }
    }

    pub fn read(id: &str, params: &WorkReadParams) -> Result<Request, ErrorCode> {
        request(id, "budget.get", params)
    }

    fn remaining(
        &self,
        node: &'a BudgetNode,
        protect_reserve: bool,
    ) -> Option<EffectiveRemaining<'a>> {
        let limit = node.limit_micro_usd?;
        let (used, source) = self.details.amounts.get(node.budget_id.as_str()).map_or(
            (node.used_micro_usd, RemainingSource::BudgetSnapshot),
            |amounts| {
                let consumed = amounts
                    .settled_micro_usd
                    .saturating_add(amounts.in_flight_micro_usd);
                let consumed = if protect_reserve {
                    consumed.saturating_add(amounts.verification_reserve_micro_usd)
                } else {
                    consumed
                };
                (consumed, RemainingSource::SettledAndInFlight)
            },
        );
        Some(EffectiveRemaining {
            micro_usd: limit.saturating_sub(used),
            budget_id: &node.budget_id,
            source,
        })
    }

    pub fn effective_remaining(&self, budget_id: &str) -> Option<EffectiveRemaining<'a>> {
        self.remaining_for(budget_id, false)
    }

    /// Check a proposed ordinary reservation against the displayed ledger.
    /// The server still authorizes and settles the reservation.
    pub fn can_quote_reservation(&self, budget_id: &str, micro_usd: u64) -> bool {
        micro_usd > 0
            && self
                .remaining_for(budget_id, true)
                .is_some_and(|remaining| micro_usd <= remaining.micro_usd)
    }

    fn remaining_for(
        &self,
        budget_id: &str,
        protect_reserve: bool,
    ) -> Option<EffectiveRemaining<'a>> {
        let mut stack = vec![(&self.snapshot?.root, None, true)];
        while let Some((node, ancestor, reserve_known)) = stack.pop() {
            let reserve_known = reserve_known
                && (!protect_reserve
                    || node.limit_micro_usd.is_none()
                    || self.details.amounts.contains_key(node.budget_id.as_str()));
            let remaining = tightest(ancestor, self.remaining(node, protect_reserve));
            if node.budget_id == budget_id {
                return remaining.filter(|_| reserve_known);
            }
            stack.extend(
                node.children
                    .iter()
                    .rev()
                    .map(|child| (child, remaining, reserve_known)),
            );
        }
        None
    }

    pub fn action_labels(&self, locale: Locale) -> Vec<String> {
        if self.details.blocked && self.snapshot.is_some() {
            BudgetAction::ALL
                .iter()
                .map(|action| locale.text(action.key()))
                .collect()
        } else {
            Vec::new()
        }
    }

    pub fn prepare(
        &self,
        target: WriteTarget<'a>,
        action: BudgetAction,
    ) -> Result<BudgetConfirmation<'a>, ErrorCode> {
        if !self.details.blocked || self.snapshot.is_none_or(|s| s.work_uid != target.work_uid) {
            return Err(ErrorCode::CapabilityDenied);
        }
        Ok(BudgetConfirmation { target, action })
    }

    pub fn render(&self, locale: Locale) -> String {
        let unknown = locale.text(Key::Unknown);
        let Some(snapshot) = self.snapshot else {
            return unknown;
        };
        let mut output = locale.format(Key::Budget, &[&display_ref(&snapshot.work_uid)]);
        output.push('\n');
        append_line(&mut output, &locale.text(Key::BudgetThresholds));
        let mut stack = vec![(&snapshot.root, None, 0usize)];
        while let Some((node, ancestor, depth)) = stack.pop() {
            let remaining = tightest(ancestor, self.remaining(node, false));
            let limit = amount(node.limit_micro_usd, &unknown);
            let indent = "  ".repeat(depth.min(8));
            let label = locale.format(
                Key::BudgetKnown,
                &[
                    &display_ref(&node.budget_id),
                    &node.used_micro_usd.to_string(),
                    &limit,
                ],
            );
            let threshold = match (&node.threshold, node.limit_micro_usd) {
                (WireState::Known(state), Some(_)) => {
                    locale.text(state_key("BudgetThreshold", state.as_str()))
                }
                (WireState::UnsupportedState(_), _) => locale.text(Key::Unsupported),
                _ => unknown.clone(),
            };
            append_line(&mut output, &format!("{indent}{label} · {threshold}"));
            if let Some(remaining) = remaining {
                let source = match remaining.source {
                    RemainingSource::BudgetSnapshot => "budget.get",
                    RemainingSource::SettledAndInFlight => "ledger",
                };
                append_line(
                    &mut output,
                    &locale.format(
                        Key::BudgetRemaining,
                        &[
                            &remaining.micro_usd.to_string(),
                            &display_ref(remaining.budget_id),
                            source,
                        ],
                    ),
                );
            } else {
                append_line(
                    &mut output,
                    &locale.format(Key::BudgetRemaining, &[&unknown, &unknown, &unknown]),
                );
            }
            let amounts = self.details.amounts.get(node.budget_id.as_str());
            append_line(
                &mut output,
                &locale.format(
                    Key::BudgetReserve,
                    &[&amount(
                        amounts.map(|a| a.verification_reserve_micro_usd),
                        &unknown,
                    )],
                ),
            );
            append_line(
                &mut output,
                &locale.format(
                    Key::BudgetSettlement,
                    &[
                        &amount(amounts.map(|a| a.in_flight_micro_usd), &unknown),
                        &amount(amounts.map(|a| a.settled_micro_usd), &unknown),
                    ],
                ),
            );
            stack.extend(
                node.children
                    .iter()
                    .rev()
                    .map(|child| (child, remaining, depth + 1)),
            );
        }
        let level = self
            .details
            .degradation
            .filter(|n| *n <= MAX_DEGRADATION)
            .map_or(unknown, |n| n.to_string());
        append_line(
            &mut output,
            &locale.format(Key::BudgetDegradation, &[&level]),
        );
        if self.details.exhausted_partial {
            append_line(&mut output, &locale.text(Key::BudgetCancelled));
        }
        for label in self.action_labels(locale) {
            append_line(&mut output, &label);
        }
        append_line(
            &mut output,
            &locale.format(Key::BudgetRelease, &[&BUDGET_RELEASE.render(locale)]),
        );
        output
    }
}

fn amount(value: Option<u64>, unknown: &str) -> String {
    value.map_or_else(|| unknown.to_owned(), |value| value.to_string())
}

fn tightest<'a>(
    ancestor: Option<EffectiveRemaining<'a>>,
    own: Option<EffectiveRemaining<'a>>,
) -> Option<EffectiveRemaining<'a>> {
    match (ancestor, own) {
        (Some(parent), Some(child)) if child.micro_usd < parent.micro_usd => Some(child),
        (Some(parent), _) => Some(parent),
        (None, own) => own,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetAction {
    TemporaryTopUp,
    PermanentTopUp,
    AcceptPartial,
    Wait,
}

impl BudgetAction {
    pub const ALL: [Self; 4] = [
        Self::TemporaryTopUp,
        Self::PermanentTopUp,
        Self::AcceptPartial,
        Self::Wait,
    ];

    fn key(self) -> Key {
        match self {
            Self::TemporaryTopUp => Key::BudgetTemporary,
            Self::PermanentTopUp => Key::BudgetPermanent,
            Self::AcceptPartial => Key::BudgetPartial,
            Self::Wait => Key::BudgetWait,
        }
    }
}

#[must_use]
pub struct BudgetConfirmation<'a> {
    target: WriteTarget<'a>,
    action: BudgetAction,
}

impl BudgetConfirmation<'_> {
    pub fn target(&self) -> WriteTarget<'_> {
        self.target
    }

    pub fn label(&self, locale: Locale) -> String {
        locale.text(self.action.key())
    }

    pub fn cancel(self) {}

    pub fn confirm(
        self,
        id: &str,
        idempotency_key: &str,
        top_up_micro_usd: Option<u64>,
    ) -> Result<Request, ErrorCode> {
        let (command, payload) = match (self.action, top_up_micro_usd) {
            (BudgetAction::TemporaryTopUp, Some(amount)) if amount > 0 => (
                WorkCommand::BudgetTopupTemporary,
                json!({"amount_micro_usd": amount}),
            ),
            (BudgetAction::PermanentTopUp, Some(amount)) if amount > 0 => (
                WorkCommand::BudgetTopupPermanent,
                json!({"amount_micro_usd": amount}),
            ),
            (BudgetAction::AcceptPartial, None) => {
                (WorkCommand::BudgetAcceptPartial, json!({"confirm": true}))
            }
            (BudgetAction::Wait, None) => (WorkCommand::BudgetWait, json!({})),
            _ => return Err(ErrorCode::InvalidParams),
        };
        self.target.command(id, command, payload, idempotency_key)
    }
}
