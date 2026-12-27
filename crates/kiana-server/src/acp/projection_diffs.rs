//! ACP 工具调用的文件差异与位置计算：快照、预览 diff 与 v1/v2 内容转换。

use std::path::PathBuf;

use agent_client_protocol_schema::v1::{Diff, PlanEntryStatus, ToolCallContent, ToolCallLocation};
use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub(super) struct FileSnapshot {
    pub(super) path: PathBuf,
    pub(super) old_text: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct ToolFileDiff {
    pub(super) path: PathBuf,
    pub(super) old_text: Option<String>,
    pub(super) new_text: String,
}

pub(super) fn write_preview(snapshot: &FileSnapshot, args: &Value) -> Option<ToolFileDiff> {
    let new_text = args.get("content")?.as_str()?.to_owned();
    if snapshot.old_text.as_deref() == Some(new_text.as_str()) {
        return None;
    }
    Some(ToolFileDiff {
        path: snapshot.path.clone(),
        old_text: snapshot.old_text.clone(),
        new_text,
    })
}

pub(super) fn edit_preview(snapshot: &FileSnapshot, args: &Value) -> Option<ToolFileDiff> {
    let original = snapshot.old_text.as_deref()?;
    let edits = args.get("edits")?.as_array()?;
    if edits.is_empty() {
        return None;
    }
    let mut text = original.to_owned();
    for edit in edits {
        let old = edit.get("oldText")?.as_str()?;
        let new = edit.get("newText")?.as_str()?;
        if old.is_empty() || text.matches(old).count() != 1 {
            return None;
        }
        text = text.replacen(old, new, 1);
    }
    if text == original {
        return None;
    }
    Some(ToolFileDiff {
        path: snapshot.path.clone(),
        old_text: Some(original.to_owned()),
        new_text: text,
    })
}

pub(super) fn snapshot_for_path(path: PathBuf) -> Option<FileSnapshot> {
    match std::fs::read_to_string(&path) {
        Ok(text) => Some(FileSnapshot {
            path,
            old_text: Some(text),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(FileSnapshot {
            path,
            old_text: None,
        }),
        Err(_) => None,
    }
}

pub(super) fn actual_diffs(snapshots: &[FileSnapshot]) -> Vec<ToolFileDiff> {
    snapshots
        .iter()
        .filter_map(|snapshot| {
            let new_text = match std::fs::read_to_string(&snapshot.path) {
                Ok(text) => text,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(_) => return None,
            };
            if snapshot.old_text.as_deref() == Some(new_text.as_str()) {
                return None;
            }
            Some(ToolFileDiff {
                path: snapshot.path.clone(),
                old_text: snapshot.old_text.clone(),
                new_text,
            })
        })
        .collect()
}

pub(super) fn v1_content(diffs: &[ToolFileDiff]) -> Vec<ToolCallContent> {
    diffs
        .iter()
        .map(|diff| {
            ToolCallContent::Diff(
                Diff::new(diff.path.clone(), diff.new_text.clone()).old_text(diff.old_text.clone()),
            )
        })
        .collect()
}

pub(super) fn v1_locations(locations: &[PathBuf]) -> Vec<ToolCallLocation> {
    locations
        .iter()
        .map(|path| ToolCallLocation::new(path.clone()).line(1u32))
        .collect()
}

pub(super) fn v2_content(diffs: &[ToolFileDiff]) -> Value {
    Value::Array(
        diffs
            .iter()
            .map(|diff| {
                let operation = if diff.old_text.is_none() {
                    "add"
                } else if diff.new_text.is_empty() {
                    "delete"
                } else {
                    "modify"
                };
                json!({
                    "type": "diff",
                    "changes": [{"operation": operation, "path": diff.path.display().to_string()}],
                })
            })
            .collect(),
    )
}

pub(super) fn v2_locations(locations: &[PathBuf]) -> Value {
    Value::Array(
        locations
            .iter()
            .map(|path| json!({"path": path.display().to_string(), "line": 1}))
            .collect(),
    )
}

pub(super) fn plan_entries(
    tool_name: &str,
    args: &Value,
) -> Option<Vec<(String, PlanEntryStatus)>> {
    let items = match tool_name {
        "update_plan" => args.get("plan")?.as_array()?,
        "TodoWrite" => args.get("todos")?.as_array()?,
        _ => return None,
    };
    let mut entries = Vec::new();
    for item in items {
        let content = item
            .get("step")
            .or_else(|| item.get("content"))
            .and_then(Value::as_str)?;
        if content.is_empty() {
            return None;
        }
        let status = match item
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("pending")
        {
            "in_progress" => PlanEntryStatus::InProgress,
            "completed" => PlanEntryStatus::Completed,
            _ => PlanEntryStatus::Pending,
        };
        entries.push((content.to_owned(), status));
    }
    if entries.is_empty() {
        return None;
    }
    Some(entries)
}

pub(super) fn plan_status_str(status: &PlanEntryStatus) -> &'static str {
    match status {
        PlanEntryStatus::InProgress => "in_progress",
        PlanEntryStatus::Completed => "completed",
        _ => "pending",
    }
}

#[cfg(test)]
mod tests;
