//! Preserve the original record before the version 1 to version 2 transition.

use std::path::Path;

use super::BatchError;
use super::store::{BatchItemRecord, BatchItemStatus};
use serde_json::Value;

pub(super) fn backup_v1(path: &Path) -> Result<(), BatchError> {
    if !path.exists() {
        return Ok(());
    }
    let text = std::fs::read_to_string(path)?;
    let value =
        kiana_json::parse_native(&text).map_err(|error| BatchError::State(error.to_string()))?;
    if value.get("format_version").and_then(|v| v.as_u64()) != Some(1) {
        return Ok(());
    }
    let backup = path.with_extension("v1.json");
    if backup.exists() {
        if std::fs::read_to_string(&backup)? != text {
            return Err(BatchError::State(format!(
                "legacy backup differs: {}",
                backup.display()
            )));
        }
        return Ok(());
    }
    kiana_core::atomic_file::write_atomic(
        &backup,
        text.as_bytes(),
        kiana_core::atomic_file::AtomicWriteMode::ProjectShared,
    )?;
    Ok(())
}

pub(super) fn validate_wire(value: &Value) -> Result<(), BatchError> {
    if value.get("format_version").and_then(Value::as_u64) == Some(2)
        && value.get("result_is_null").and_then(Value::as_bool) == Some(true)
        && value.get("result") != Some(&Value::Null)
    {
        return Err(BatchError::State(
            "null result marker requires an explicit null value".into(),
        ));
    }
    Ok(())
}

pub(super) fn normalize(record: &mut BatchItemRecord) -> Result<(), BatchError> {
    if record.format_version == 1
        && record.result.is_none()
        && matches!(
            record.status,
            BatchItemStatus::Saved | BatchItemStatus::Received
        )
    {
        record.prior_needs_review = record.needs_review;
        record.needs_review = true;
        record.prior_review_reason = record.review_reason.take();
        record.review_reason = Some("旧格式无法区分 null 和缺失结果，请人工核对".into());
        record.status = BatchItemStatus::NeedsReconciliation;
    } else if record.format_version == 2 && record.result_is_null {
        if record.result.is_some() {
            return Err(BatchError::State(
                "null result marker conflicts with result".into(),
            ));
        }
        record.result = Some(Value::Null);
    }
    if record.format_version == 2
        && record.result.is_none()
        && matches!(
            record.status,
            BatchItemStatus::Saved | BatchItemStatus::Received
        )
    {
        return Err(BatchError::State("saved item has no result".into()));
    }
    if record.format_version != 1 && record.format_version != 2 {
        return Err(BatchError::State(format!(
            "unsupported item format version {}",
            record.format_version
        )));
    }
    Ok(())
}
