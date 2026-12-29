//! Normalize and validate local sample drafts and their source Run.

use std::collections::BTreeSet;
use std::io;

use super::{
    CheckSampleDraft, CheckSamplePreview, MAX_CELL_CHARS, MAX_COLUMN_CHARS, MAX_COLUMNS,
    MAX_NAME_CHARS, MAX_ROWS, WorkEngineError,
};

fn has_control(value: &str) -> bool {
    value.chars().any(char::is_control)
}

pub(super) fn normalize_draft(draft: CheckSampleDraft) -> CheckSampleDraft {
    CheckSampleDraft {
        name: draft.name.trim().to_owned(),
        columns: draft
            .columns
            .into_iter()
            .map(|column| column.trim().to_owned())
            .collect(),
        expected_order: draft
            .expected_order
            .into_iter()
            .map(|column| column.trim().to_owned())
            .collect(),
        fictional_data: draft.fictional_data,
        source_run_id: draft
            .source_run_id
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
        source_delivery_version: draft
            .source_delivery_version
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
    }
}

pub(super) fn validate_draft(draft: &CheckSampleDraft) -> Result<(), WorkEngineError> {
    if draft.name.is_empty()
        || draft.name.chars().count() > MAX_NAME_CHARS
        || has_control(&draft.name)
    {
        return Err(WorkEngineError::Invalid(format!(
            "Sample name must be 1..{MAX_NAME_CHARS} visible characters."
        )));
    }
    if draft.columns.is_empty() || draft.columns.len() > MAX_COLUMNS {
        return Err(WorkEngineError::Invalid(format!(
            "Sample columns must contain 1..{MAX_COLUMNS} names."
        )));
    }
    let mut columns = BTreeSet::new();
    for column in &draft.columns {
        if column.is_empty() || column.chars().count() > MAX_COLUMN_CHARS || has_control(column) {
            return Err(WorkEngineError::Invalid(format!(
                "Sample column names must be 1..{MAX_COLUMN_CHARS} visible characters."
            )));
        }
        if !columns.insert(column.as_str()) {
            return Err(WorkEngineError::Invalid(format!(
                "Duplicate sample column '{column}'."
            )));
        }
    }
    if draft.expected_order.len() != draft.columns.len() {
        return Err(WorkEngineError::Invalid(
            "expectedOrder must list every column exactly once.".into(),
        ));
    }
    let mut expected = BTreeSet::new();
    for column in &draft.expected_order {
        if !columns.contains(column.as_str()) {
            return Err(WorkEngineError::Invalid(format!(
                "expectedOrder contains unknown column '{column}'."
            )));
        }
        if !expected.insert(column.as_str()) {
            return Err(WorkEngineError::Invalid(format!(
                "Duplicate expectedOrder column '{column}'."
            )));
        }
    }
    if draft.fictional_data.len() > MAX_ROWS {
        return Err(WorkEngineError::Invalid(format!(
            "Sample fictional data must have at most {MAX_ROWS} rows."
        )));
    }
    for row in &draft.fictional_data {
        if row.is_empty() {
            return Err(WorkEngineError::Invalid(
                "Sample fictional data row must not be empty.".into(),
            ));
        }
        for (key, value) in row {
            if key.is_empty() || key.chars().count() > MAX_COLUMN_CHARS || has_control(key) {
                return Err(WorkEngineError::Invalid(format!(
                    "Fictional data column names must be 1..{MAX_COLUMN_CHARS} visible characters."
                )));
            }
            if !columns.contains(key.as_str()) {
                return Err(WorkEngineError::Invalid(format!(
                    "Fictional data column '{key}' is not in columns."
                )));
            }
            let encoded = kiana_json::stringify_native(value);
            if encoded.chars().count() > MAX_CELL_CHARS {
                return Err(WorkEngineError::Invalid(format!(
                    "Fictional data value for '{key}' exceeds {MAX_CELL_CHARS} characters."
                )));
            }
        }
    }
    for (label, value) in [
        ("sourceRunId", &draft.source_run_id),
        ("sourceDeliveryVersion", &draft.source_delivery_version),
    ] {
        if let Some(value) = value
            && (value.is_empty() || value.chars().count() > MAX_COLUMN_CHARS || has_control(value))
        {
            return Err(WorkEngineError::Invalid(format!(
                "{label} must be 1..{MAX_COLUMN_CHARS} visible characters when present."
            )));
        }
    }
    Ok(())
}

pub(super) fn source_run_digest(
    header: &crate::subagent::work_store::WorkHeader,
    draft: &CheckSampleDraft,
) -> Result<Option<String>, WorkEngineError> {
    let Some(run) = draft.source_run_id.as_deref() else {
        return Ok(None);
    };
    let target = super::super::usage_feedback::find_target_run(header, run)?;
    let result = target
        .terminal_result()
        .filter(|result| {
            result.work_id == header.work_id && result.run_id.as_ref() == Some(&target.run_id)
        })
        .ok_or_else(|| {
            WorkEngineError::Refused("The source Run has no matching terminal result.".into())
        })?;
    let value = serde_json::to_value(result).map_err(io::Error::other)?;
    let bound = serde_json::json!([header.work_uid.as_str(), target.run_id.0.as_str(), value]);
    Ok(Some(crate::subagent::result::sha256_hex(
        kiana_json::stringify_native(&bound).as_bytes(),
    )))
}

pub(in crate::work_engine::rework_handoff) fn preview_check_sample_draft(
    draft: CheckSampleDraft,
) -> Result<CheckSamplePreview, WorkEngineError> {
    let draft = normalize_draft(draft);
    validate_draft(&draft)?;
    let text = format!(
        "本地检查样例预览：名称“{}”，列 {} 个，预期顺序：{}，虚构数据 {} 行。保存前需要你明确同意。样例在当前会话内共享；来源运行仅核对归属，交付版本标签未经认证。只保存在本地，不上传原表，不自动修改长期规则。",
        draft.name,
        draft.columns.len(),
        draft.expected_order.join(" → "),
        draft.fictional_data.len(),
    );
    Ok(CheckSamplePreview {
        draft,
        preview_id: None,
        work_revision_at_preview: None,
        source_run_known_at_preview: false,
        source_run_result_digest: None,
        source_version_verified: false,
        shared_within_session: true,
        requires_consent: true,
        saved: false,
        local_only: true,
        uploads_original_table: false,
        changes_long_term_rules: false,
        text,
    })
}
