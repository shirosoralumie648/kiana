//! Receipt confirmation and timestamp helpers for batch records.

use super::store::{BatchItemRecord, BatchItemStatus};

/// Verifies a received result against its receipt and recorded attempt spend.
pub(super) fn confirm_received(record: &mut BatchItemRecord) -> Result<(), String> {
    if record.status != BatchItemStatus::Received {
        return Err("item is not awaiting confirmation".into());
    }
    if record.result.is_none() {
        return Err("received item has no result".into());
    }
    let receipt = record
        .receipt
        .as_ref()
        .ok_or_else(|| "received item has no receipt".to_string())?;
    receipt.validate()?;
    if (record.attempt_cost_usd - receipt.cost_usd).abs() > 1e-9 {
        return Err(format!(
            "receipt cost {} does not match recorded attempt cost {}",
            receipt.cost_usd, record.attempt_cost_usd
        ));
    }
    if record.attempt_tokens != receipt.tokens {
        return Err(format!(
            "receipt tokens {} does not match recorded attempt tokens {}",
            receipt.tokens, record.attempt_tokens
        ));
    }
    record.status = BatchItemStatus::Saved;
    record.updated_at_ms = now_ms();
    Ok(())
}

pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
