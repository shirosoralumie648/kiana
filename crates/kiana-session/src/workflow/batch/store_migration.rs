//! Preserve older records before updating the item format.

use std::path::Path;

use super::BatchError;
use super::store::{BatchItemRecord, BatchItemStatus};
use serde_json::Value;

pub(super) fn backup_legacy(path: &Path) -> Result<(), BatchError> {
    if !path.exists() {
        return Ok(());
    }
    let text = std::fs::read_to_string(path)?;
    let value =
        kiana_json::parse_native(&text).map_err(|error| BatchError::State(error.to_string()))?;
    let version = value.get("format_version").and_then(|v| v.as_u64());
    let Some(version @ (1 | 2)) = version else {
        return Ok(());
    };
    let backup = path.with_extension(format!("v{version}.json"));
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
    if value
        .get("format_version")
        .and_then(Value::as_u64)
        .is_some_and(|version| version == 2 || version == 3)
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
        record.claimed_result_input_version = record.result_input_version.take();
        record.prior_needs_review = record.needs_review;
        record.needs_review = true;
        record.prior_review_reason = record.review_reason.take();
        record.review_reason = Some("旧格式无法区分 null 和缺失结果，请人工核对".into());
        record.status = BatchItemStatus::NeedsReconciliation;
    } else if (record.format_version == 2 || record.format_version == 3) && record.result_is_null {
        if record.result.is_some() {
            return Err(BatchError::State(
                "null result marker conflicts with result".into(),
            ));
        }
        record.result = Some(Value::Null);
    }
    if (record.format_version == 2 || record.format_version == 3)
        && record.result.is_none()
        && matches!(
            record.status,
            BatchItemStatus::Saved | BatchItemStatus::Received
        )
    {
        return Err(BatchError::State("saved item has no result".into()));
    }
    if record.format_version < 3 && record.result.is_some() {
        record.source_review_pending = true;
        record.claimed_result_input_version = record.result_input_version.take();
        record.source_prior_needs_review = record.needs_review;
        record.source_prior_review_reason = record.review_reason.take();
        record.needs_review = true;
        record.review_reason = Some("历史结果的实际读取版本未验证".into());
    }
    if record.format_version != 1 && record.format_version != 2 && record.format_version != 3 {
        return Err(BatchError::State(format!(
            "unsupported item format version {}",
            record.format_version
        )));
    }
    Ok(())
}
