//! Classify durable background events locally before notifying the PM or owner.

use std::collections::BTreeMap;

use super::decision_gate::RoutingOutcome;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum QuietTier {
    L0SilentLedger,
    L1MicroEcho,
    L2InterruptOwner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BackgroundEventKind {
    SubagentProgress,
    RecoverableError,
    MilestoneCompleted,
    JevAutoSwitch,
    IrreversibleSideEffect,
    SpecificationConflict,
    BudgetWarning,
    ConformalWriteAbstention,
}

/// Emitters supply stable identifiers. For L2 candidates the key identifies the
/// blocker across warning kinds and batches. Both scores use the same scale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundEvent {
    pub kind: BackgroundEventKind,
    pub key: String,
    pub expected_benefit: u32,
    pub interruption_cost: u32,
}

impl BackgroundEvent {
    /// Project a PM decision to an event. Write context is supplied only when
    /// the requested action would write and needs the owner's decision.
    pub fn from_routing_outcome(
        outcome: &RoutingOutcome,
        write_context: Option<(&str, u32, u32)>,
    ) -> Option<Self> {
        match outcome {
            RoutingOutcome::AutoSwitch { work_id, .. } => Some(Self {
                kind: BackgroundEventKind::JevAutoSwitch,
                key: work_id.clone(),
                expected_benefit: 0,
                interruption_cost: 0,
            }),
            RoutingOutcome::AbstainWithHints { .. } => {
                let (blocker_key, expected_benefit, interruption_cost) = write_context?;
                Some(Self {
                    kind: BackgroundEventKind::ConformalWriteAbstention,
                    key: blocker_key.to_owned(),
                    expected_benefit,
                    interruption_cost,
                })
            }
            _ => None,
        }
    }
}

/// One aggregated ledger row. The tier also determines if the host emits an
/// echo or interruption for this row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchedEvent {
    pub kind: BackgroundEventKind,
    pub key: String,
    pub occurrences: usize,
    pub tier: QuietTier,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BackgroundEventBatch {
    pub events: Vec<BatchedEvent>,
}

/// Keep one filter for successive batches from the same owner context.
pub struct BackgroundEventFilter {
    cooldown_ms: u64,
    last_now_ms: u64,
    last_interruption: BTreeMap<String, u64>,
}

impl BackgroundEventFilter {
    pub fn new(cooldown_ms: u64) -> Self {
        Self {
            cooldown_ms,
            last_now_ms: 0,
            last_interruption: BTreeMap::new(),
        }
    }

    /// Collapse progress and duplicate warnings by kind and key, in order of
    /// first occurrence. The first eligible event for a blocker reserves its
    /// interruption. A regressing clock suppresses L2 until it catches up.
    pub fn filter_batch(
        &mut self,
        now_ms: u64,
        events: impl IntoIterator<Item = BackgroundEvent>,
    ) -> BackgroundEventBatch {
        let clock_is_current = now_ms >= self.last_now_ms;
        if clock_is_current {
            self.last_now_ms = now_ms;
            self.last_interruption
                .retain(|_, last_ms| now_ms - *last_ms < self.cooldown_ms);
        }

        let mut batch = BackgroundEventBatch::default();
        let mut rows = BTreeMap::new();
        for event in events {
            let tier = self.classify(&event, clock_is_current, now_ms);
            let index = *rows
                .entry((event.kind, event.key.clone()))
                .or_insert(batch.events.len());
            if let Some(existing) = batch.events.get_mut(index) {
                existing.occurrences += 1;
                existing.tier = existing.tier.max(tier);
            } else {
                batch.events.push(BatchedEvent {
                    kind: event.kind,
                    key: event.key,
                    occurrences: 1,
                    tier,
                });
            }
        }
        batch
    }

    fn classify(
        &mut self,
        event: &BackgroundEvent,
        clock_is_current: bool,
        now_ms: u64,
    ) -> QuietTier {
        use BackgroundEventKind::{
            BudgetWarning, ConformalWriteAbstention, IrreversibleSideEffect, JevAutoSwitch,
            MilestoneCompleted, RecoverableError, SpecificationConflict, SubagentProgress,
        };
        match event.kind {
            SubagentProgress | RecoverableError => QuietTier::L0SilentLedger,
            MilestoneCompleted | JevAutoSwitch => QuietTier::L1MicroEcho,
            IrreversibleSideEffect
            | SpecificationConflict
            | BudgetWarning
            | ConformalWriteAbstention => {
                if clock_is_current
                    && event.expected_benefit > event.interruption_cost
                    && !event.key.trim().is_empty()
                    && !self.last_interruption.contains_key(&event.key)
                {
                    self.last_interruption.insert(event.key.clone(), now_ms);
                    QuietTier::L2InterruptOwner
                } else {
                    QuietTier::L0SilentLedger
                }
            }
        }
    }
}
