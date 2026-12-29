//! Validate settled and explicitly undispatched attempts before further work.

use super::store::{BatchItemRecord, BatchItemStatus};

pub(super) fn accounting_unsettled(record: &BatchItemRecord) -> bool {
    record.attempts > 0
        && (matches!(
            record.status,
            BatchItemStatus::NeedsReconciliation | BatchItemStatus::Failed
        ) || record.partial_accounting.is_some()
            || record.manual_settlement.is_some()
            || record.no_dispatch.is_some())
        && !no_dispatch_valid(record)
        && !record.receipt.as_ref().is_some_and(|receipt| {
            receipt.validate().is_ok()
                && record.attempt_cost_usd.is_finite()
                && (record.attempt_cost_usd - receipt.cost_usd).abs() <= 1e-9
                && record.attempt_tokens == receipt.tokens
                && record.cost_usd.is_finite()
                && record.cost_usd >= record.attempt_cost_usd
                && record.tokens >= record.attempt_tokens
        })
        && !manual_accounting_valid(record)
}

fn no_dispatch_valid(record: &BatchItemRecord) -> bool {
    record.no_dispatch.as_ref().is_some_and(|proof| {
        record.status == BatchItemStatus::Failed
            && proof.attempt > 0
            && proof.attempt == record.attempts
            && !proof.reason.trim().is_empty()
            && proof.cost_usd == 0.0
            && proof.tokens == 0
            && record.attempt_cost_usd == 0.0
            && record.attempt_tokens == 0
            && record.cost_usd.is_finite()
            && record.cost_usd >= 0.0
            && record.receipt.is_none()
            && record.partial_accounting.is_none()
            && record.manual_settlement.is_none()
    })
}

pub(super) fn manual_accounting_valid(record: &BatchItemRecord) -> bool {
    let (Some(settlement), Some(partial)) = (&record.manual_settlement, &record.partial_accounting)
    else {
        return false;
    };
    record
        .receipt
        .as_ref()
        .is_none_or(|receipt| !receipt.external_write)
        && settlement.attempt > 0
        && settlement.attempt == record.attempts
        && partial.attempt == record.attempts
        && settlement.observed == *partial
        && settlement.agent_id == partial.agent_id
        && !partial.agent_id.trim().is_empty()
        && !settlement.source.trim().is_empty()
        && !partial.observation.trim().is_empty()
        && settlement.stopped_confirmed
        && settlement.settled_at_ms > 0
        && partial.cost_usd.is_finite()
        && partial.cost_usd >= 0.0
        && settlement.cost_usd.is_finite()
        && settlement.cost_usd >= partial.cost_usd
        && settlement.tokens >= partial.tokens
        && settlement.cost_usd == record.attempt_cost_usd
        && settlement.tokens == record.attempt_tokens
        && record.cost_usd.is_finite()
        && record.cost_usd >= settlement.cost_usd
        && record.tokens >= settlement.tokens
}
