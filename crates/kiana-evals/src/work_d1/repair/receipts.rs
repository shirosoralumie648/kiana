//! Tracks current attempts and reconciles late receipts and already-applied effects.

use std::collections::{BTreeMap, BTreeSet};

use crate::work_d1::types::{AttemptKey, StepId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptReceipt {
    pub attempt_key: AttemptKey,
    pub terminal_seq: u64,
    pub effect_key: String,
    pub outcome: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LateReceiptReason {
    InactiveAttempt,
    NonMonotonicSequence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LateReceiptAudit {
    pub receipt: AttemptReceipt,
    pub reason: LateReceiptReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptDisposition {
    Advanced,
    Audited(LateReceiptReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectStatus {
    Applied,
    NotApplied,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectReconciliation {
    Confirmed { already_applied: bool },
    EscalateUnknown,
}

/// 每个 Work 独立维护当前尝试、终态序号、仅追加审计和已确认的效果键。
#[derive(Debug, Default)]
pub struct ReceiptLedger {
    active: BTreeMap<StepId, AttemptKey>,
    retired: BTreeSet<AttemptKey>,
    latest: BTreeMap<StepId, AttemptReceipt>,
    late_receipts_audit: Vec<LateReceiptAudit>,
    applied_effects: BTreeSet<String>,
}

impl ReceiptLedger {
    /// 宿主登记当前尝试，已经隔离的尝试不能重新激活。
    pub fn activate(&mut self, key: AttemptKey) -> bool {
        if self.retired.contains(&key) {
            return false;
        }
        if self.active.get(&key.step) != Some(&key) {
            self.retire_step(&key.step);
            self.active.insert(key.step.clone(), key);
        }
        true
    }

    /// 宿主可在启动暂存执行前隔离已失败的尝试。
    pub fn isolate_attempt(&mut self, key: &AttemptKey) {
        self.retired.insert(key.clone());
        if self.active.get(&key.step) == Some(key) {
            self.active.remove(&key.step);
        }
    }

    pub(super) fn retire_step(&mut self, step: &StepId) {
        if let Some(key) = self.active.remove(step) {
            self.retired.insert(key);
        }
    }

    pub fn active_attempt(&self, step: &StepId) -> Option<&AttemptKey> {
        self.active.get(step)
    }

    pub fn latest_receipt(&self, step: &StepId) -> Option<&AttemptReceipt> {
        self.latest.get(step)
    }

    pub fn late_receipts_audit(&self) -> &[LateReceiptAudit] {
        &self.late_receipts_audit
    }

    pub fn record_receipt(&mut self, receipt: AttemptReceipt) -> ReceiptDisposition {
        let key = &receipt.attempt_key;
        let reason = if self.active.get(&key.step) != Some(key) {
            LateReceiptReason::InactiveAttempt
        } else if self.latest.get(&key.step).is_some_and(|previous| {
            previous.attempt_key == *key && previous.terminal_seq >= receipt.terminal_seq
        }) {
            LateReceiptReason::NonMonotonicSequence
        } else {
            self.latest.insert(key.step.clone(), receipt);
            return ReceiptDisposition::Advanced;
        };
        self.late_receipts_audit
            .push(LateReceiptAudit { receipt, reason });
        ReceiptDisposition::Audited(reason)
    }

    /// 只有权威查询明确未应用时才执行。查询不明确或执行失败时由宿主升级对账。
    pub fn reconcile_effect<E>(
        &mut self,
        key: &str,
        observe: impl FnOnce() -> EffectStatus,
        apply: impl FnOnce() -> Result<(), E>,
    ) -> EffectReconciliation {
        use EffectReconciliation::{Confirmed, EscalateUnknown};

        if key.trim().is_empty() {
            return EscalateUnknown;
        }
        if self.applied_effects.contains(key) {
            return Confirmed {
                already_applied: true,
            };
        }
        let already_applied = match observe() {
            EffectStatus::Applied => true,
            EffectStatus::NotApplied if apply().is_ok() => false,
            EffectStatus::NotApplied | EffectStatus::Unknown => return EscalateUnknown,
        };
        self.applied_effects.insert(key.to_owned());
        Confirmed { already_applied }
    }
}
