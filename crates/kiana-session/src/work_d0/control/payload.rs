//! 统一解析控制命令的文本、引用、截止时间和确认字段。缺省值和格式错误分别处理。

use serde_json::Value;

use super::{CommitError, WorkLifecycleV3, invalid};
use crate::work_d0::ledger::MAX_SAFE_JSON_INTEGER;

pub(super) fn refs(payload: &Value, key: &str) -> Result<Vec<String>, CommitError> {
    if payload[key].is_null() {
        return Ok(Vec::new());
    }
    payload[key]
        .as_array()
        .ok_or_else(|| invalid(format!("{key} must be an array")))?
        .iter()
        .map(|reference| {
            reference
                .as_str()
                .filter(|text| !text.trim().is_empty() && text.len() <= 512)
                .map(str::to_owned)
                .ok_or_else(|| invalid(format!("invalid reference in {key}")))
        })
        .collect()
}

pub(super) fn text(payload: &Value, key: &str) -> Result<String, CommitError> {
    payload[key]
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty() && text.len() <= 16 * 1024)
        .map(str::to_owned)
        .ok_or_else(|| invalid(format!("invalid {key}")))
}

pub(super) fn optional_text(payload: &Value, key: &str) -> Result<Option<String>, CommitError> {
    if payload[key].is_null() {
        Ok(None)
    } else {
        text(payload, key).map(Some)
    }
}

pub(super) fn confirm(payload: &Value) -> Result<(), CommitError> {
    if payload["confirm"] == true {
        Ok(())
    } else {
        Err(invalid("explicit confirmation required"))
    }
}

pub(super) fn deadline(payload: &Value) -> Result<Option<u64>, CommitError> {
    match payload.get("deadline_at_ms") {
        Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .filter(|deadline| *deadline <= MAX_SAFE_JSON_INTEGER)
            .map(Some)
            .ok_or_else(|| invalid("invalid deadline_at_ms")),
        None => Err(invalid("missing deadline_at_ms")),
    }
}

pub(super) fn reconcile(payload: &Value) -> Result<WorkLifecycleV3, CommitError> {
    let detail = &payload["detail"];
    match payload["outcome"].as_str() {
        Some("mark_executed")
            if detail["evidence"]
                .as_array()
                .is_some_and(|refs| !refs.is_empty()) =>
        {
            Ok(WorkLifecycleV3::Submitted)
        }
        Some("mark_not_executed_and_retry") => {
            text(detail, "reason")?;
            Ok(WorkLifecycleV3::Open)
        }
        Some("abandon") => {
            text(detail, "reason")?;
            Ok(WorkLifecycleV3::Closed)
        }
        _ => Err(invalid("invalid reconciliation outcome")),
    }
}
