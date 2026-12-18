//! Diff hunk parsing and structured tool target extraction for file provenance.
//!
//! Security boundary: extraction functions ONLY read file paths, patch headers, and
//! line ranges. They NEVER trust model tool arguments for `agent_id`, `worker`,
//! `decision_id`, `work_uid`, or `run_id`.

use serde_json::Value as JsonValue;

use super::model::{FileChangeKind, ProvenanceHunk};

/// Parsed file diff entry from a Git unified patch or isolated worktree delta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFileHunks {
    pub path: String,
    pub old_path: Option<String>,
    pub kind: FileChangeKind,
    pub hunks: Vec<ProvenanceHunk>,
}

/// Target file and optional hunks extracted from a structured file tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredToolTarget {
    pub path: String,
    pub old_path: Option<String>,
    pub kind: FileChangeKind,
    pub hunks: Vec<ProvenanceHunk>,
}

/// Returns `true` for structured file tools whose target paths are explicit in arguments.
pub fn is_structured_file_tool(tool_name: &str) -> bool {
    matches!(
        tool_name.to_ascii_lowercase().as_str(),
        "read"
            | "write"
            | "write_file"
            | "create_file"
            | "edit"
            | "multi_edit"
            | "multiedit"
            | "str_replace"
            | "delete_file"
            | "notebook_edit"
            | "apply_patch"
    )
}

/// Returns `true` for black-box tools capable of mutating arbitrary workspace files.
pub fn is_black_box_mutating_tool(tool_name: &str) -> bool {
    let lower = tool_name.to_ascii_lowercase();
    matches!(lower.as_str(), "bash" | "powershell" | "codemode")
        || lower.starts_with("mcp__")
        || kiana_core::mcp_servers::is_mcp_tool_name(tool_name)
}

/// Extracts all mutated target paths from structured file tool arguments (deduplicated, stable order).
///
/// Covers `write`, `write_file`, `create_file`, `edit`, `multi_edit`, `multiedit`,
/// `str_replace`, `delete_file`, `notebook_edit` (`notebook_path`), and `apply_patch`.
pub fn extract_mutated_paths_from_args(tool_name: &str, args: &JsonValue) -> Vec<String> {
    let mut paths = Vec::new();
    for target in extract_structured_tool_targets(tool_name, args, None) {
        if !target.kind.is_mutation() {
            continue;
        }
        if let Some(old) = &target.old_path
            && !old.is_empty()
            && !paths.iter().any(|existing| existing == old)
        {
            paths.push(old.clone());
        }
        if !target.path.is_empty() && !paths.iter().any(|existing| existing == &target.path) {
            paths.push(target.path);
        }
    }
    paths
}

/// Extracts structured tool file targets and available line-level hunks.
pub fn extract_structured_tool_targets(
    tool_name: &str,
    args: &JsonValue,
    result_details: Option<&JsonValue>,
) -> Vec<StructuredToolTarget> {
    let lower = tool_name.to_ascii_lowercase();
    match lower.as_str() {
        "apply_patch" => extract_apply_patch_targets(args, result_details),
        "notebook_edit" => {
            let Some(path) = args
                .get("notebook_path")
                .or_else(|| args.get("path"))
                .or_else(|| args.get("file_path"))
                .or_else(|| args.get("filePath"))
                .and_then(JsonValue::as_str)
                .map(str::trim)
                .filter(|path| !path.is_empty())
            else {
                return Vec::new();
            };
            vec![StructuredToolTarget {
                path: path.to_owned(),
                old_path: None,
                kind: FileChangeKind::Modify,
                hunks: Vec::new(),
            }]
        }
        "read" => {
            let Some(path) = extract_single_path(args) else {
                return Vec::new();
            };
            let hunks = extract_read_range_hunk(args).into_iter().collect();
            vec![StructuredToolTarget {
                path,
                old_path: None,
                kind: FileChangeKind::Read,
                hunks,
            }]
        }
        "write" | "write_file" | "create_file" => {
            let Some(path) = extract_single_path(args) else {
                return Vec::new();
            };
            vec![StructuredToolTarget {
                path,
                old_path: None,
                kind: FileChangeKind::Modify,
                hunks: Vec::new(),
            }]
        }
        "edit" | "multi_edit" | "multiedit" | "str_replace" => {
            let Some(path) = extract_single_path(args) else {
                return Vec::new();
            };
            let hunks = result_details
                .map(extract_edit_result_hunks)
                .unwrap_or_default();
            vec![StructuredToolTarget {
                path,
                old_path: None,
                kind: FileChangeKind::Modify,
                hunks,
            }]
        }
        "delete_file" => {
            let Some(path) = extract_single_path(args) else {
                return Vec::new();
            };
            vec![StructuredToolTarget {
                path,
                old_path: None,
                kind: FileChangeKind::Delete,
                hunks: Vec::new(),
            }]
        }
        _ => Vec::new(),
    }
}

fn extract_single_path(args: &JsonValue) -> Option<String> {
    args.get("path")
        .or_else(|| args.get("file_path"))
        .or_else(|| args.get("filePath"))
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
}

fn extract_read_range_hunk(args: &JsonValue) -> Option<ProvenanceHunk> {
    let start = args
        .get("start_line")
        .or_else(|| args.get("offset"))
        .and_then(JsonValue::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .map(|value| value.max(1));
    let limit = args
        .get("limit")
        .and_then(JsonValue::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0);
    let end = args
        .get("end_line")
        .and_then(JsonValue::as_u64)
        .and_then(|value| u32::try_from(value).ok());
    let start = start.or_else(|| end.map(|_| 1))?;
    let lines = if let Some(end) = end {
        if end < start {
            return None;
        }
        end.saturating_sub(start).saturating_add(1)
    } else {
        limit.unwrap_or(1)
    };
    Some(ProvenanceHunk {
        old_start: start,
        old_lines: lines,
        new_start: start,
        new_lines: lines,
        summary: Some("read range".to_owned()),
    })
}

fn extract_edit_result_hunks(details: &JsonValue) -> Vec<ProvenanceHunk> {
    if let Some(patch) = details.get("patch").and_then(JsonValue::as_str) {
        let parsed = parse_unified_hunks(patch);
        if !parsed.is_empty() {
            return parsed;
        }
    }
    if let Some(diff) = details.get("diff").and_then(JsonValue::as_str) {
        let parsed = parse_unified_hunks(diff);
        if !parsed.is_empty() {
            return parsed;
        }
    }
    let mut hunks = Vec::new();
    if let Some(entries) = details.get("hunks").and_then(JsonValue::as_array) {
        for entry in entries {
            if let Some(raw_hunk) = entry.get("hunk").and_then(JsonValue::as_str) {
                let parsed = parse_unified_hunks(raw_hunk);
                if !parsed.is_empty() {
                    hunks.extend(parsed);
                    continue;
                }
            }
            let Some(range) = entry.get("lineRange") else {
                continue;
            };
            let Some(start) = range
                .get("startLine")
                .or_else(|| range.get("start"))
                .and_then(JsonValue::as_u64)
                .and_then(|value| u32::try_from(value).ok())
            else {
                continue;
            };
            let end = range
                .get("endLine")
                .or_else(|| range.get("end"))
                .and_then(JsonValue::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .unwrap_or(start)
                .max(start);
            let lines = end.saturating_sub(start).saturating_add(1);
            hunks.push(ProvenanceHunk {
                old_start: start.max(1),
                old_lines: lines,
                new_start: start.max(1),
                new_lines: lines,
                summary: None,
            });
        }
    }
    if hunks.is_empty()
        && let Some(first_line) = details
            .get("firstChangedLine")
            .and_then(JsonValue::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0)
    {
        hunks.push(ProvenanceHunk {
            old_start: first_line,
            old_lines: 1,
            new_start: first_line,
            new_lines: 1,
            summary: None,
        });
    }
    hunks
}

fn extract_apply_patch_targets(
    args: &JsonValue,
    result_details: Option<&JsonValue>,
) -> Vec<StructuredToolTarget> {
    if let Some(files) = result_details
        .and_then(|details| details.get("files"))
        .and_then(JsonValue::as_array)
        && !files.is_empty()
    {
        let mut targets = Vec::new();
        let mut pending_move_from: Option<String> = None;
        for file in files {
            let Some(path) = file
                .get("path")
                .and_then(JsonValue::as_str)
                .map(str::trim)
                .filter(|path| !path.is_empty())
            else {
                continue;
            };
            let change = file
                .get("change")
                .and_then(JsonValue::as_str)
                .unwrap_or("update");
            if matches!(change, "moveFrom" | "move_from") {
                pending_move_from = Some(path.to_owned());
                continue;
            }
            let (kind, old_path) = match change {
                "add" => (FileChangeKind::Create, None),
                "delete" => (FileChangeKind::Delete, None),
                "moveTo" | "move_to" | "rename" => {
                    let from = file
                        .get("fromPath")
                        .or_else(|| file.get("oldPath"))
                        .and_then(JsonValue::as_str)
                        .map(str::to_owned)
                        .or_else(|| pending_move_from.take());
                    (FileChangeKind::Rename, from)
                }
                _ => {
                    if let Some(from) = pending_move_from.take() {
                        (FileChangeKind::Rename, Some(from))
                    } else {
                        (FileChangeKind::Modify, None)
                    }
                }
            };
            let hunks = file
                .get("diff")
                .and_then(JsonValue::as_str)
                .map(parse_unified_hunks)
                .unwrap_or_default();
            targets.push(StructuredToolTarget {
                path: path.to_owned(),
                old_path,
                kind,
                hunks,
            });
        }
        if let Some(leftover) = pending_move_from {
            targets.push(StructuredToolTarget {
                path: leftover,
                old_path: None,
                kind: FileChangeKind::Delete,
                hunks: Vec::new(),
            });
        }
        if !targets.is_empty() {
            return targets;
        }
    }

    let Some(patch) = args.get("patch").and_then(JsonValue::as_str) else {
        return Vec::new();
    };
    parse_apply_patch_hunks(patch)
}

/// Parses an `apply_patch` body into per-file change targets and unified hunks.
pub fn parse_apply_patch_hunks(patch: &str) -> Vec<StructuredToolTarget> {
    let mut targets: Vec<StructuredToolTarget> = Vec::new();
    let mut current: Option<StructuredToolTarget> = None;
    let mut added_lines: u32 = 0;

    let flush_current = |current: &mut Option<StructuredToolTarget>,
                         added_lines: &mut u32,
                         targets: &mut Vec<StructuredToolTarget>| {
        if let Some(mut target) = current.take() {
            if target.kind == FileChangeKind::Create && target.hunks.is_empty() && *added_lines > 0
            {
                target.hunks.push(ProvenanceHunk {
                    old_start: 0,
                    old_lines: 0,
                    new_start: 1,
                    new_lines: *added_lines,
                    summary: Some("created file".to_owned()),
                });
            }
            targets.push(target);
        }
        *added_lines = 0;
    };

    for line in patch.lines() {
        let trimmed = line.trim_start();
        if let Some(path) = trimmed.strip_prefix("*** Add File:") {
            flush_current(&mut current, &mut added_lines, &mut targets);
            let path = path.trim();
            if !path.is_empty() {
                current = Some(StructuredToolTarget {
                    path: path.to_owned(),
                    old_path: None,
                    kind: FileChangeKind::Create,
                    hunks: Vec::new(),
                });
            }
            continue;
        }
        if let Some(path) = trimmed.strip_prefix("*** Update File:") {
            flush_current(&mut current, &mut added_lines, &mut targets);
            let path = path.trim();
            if !path.is_empty() {
                current = Some(StructuredToolTarget {
                    path: path.to_owned(),
                    old_path: None,
                    kind: FileChangeKind::Modify,
                    hunks: Vec::new(),
                });
            }
            continue;
        }
        if let Some(path) = trimmed.strip_prefix("*** Delete File:") {
            flush_current(&mut current, &mut added_lines, &mut targets);
            let path = path.trim();
            if !path.is_empty() {
                current = Some(StructuredToolTarget {
                    path: path.to_owned(),
                    old_path: None,
                    kind: FileChangeKind::Delete,
                    hunks: Vec::new(),
                });
            }
            continue;
        }
        if let Some(dest) = trimmed.strip_prefix("*** Move to:") {
            let dest = dest.trim();
            if !dest.is_empty()
                && let Some(target) = current.as_mut()
            {
                let original = std::mem::replace(&mut target.path, dest.to_owned());
                target.old_path = Some(original);
                target.kind = FileChangeKind::Rename;
            }
            continue;
        }
        if trimmed.starts_with("*** End Patch") {
            flush_current(&mut current, &mut added_lines, &mut targets);
            continue;
        }
        if let Some(target) = current.as_mut() {
            if let Some(hunk) = parse_hunk_header(line) {
                target.hunks.push(hunk);
            } else if target.kind == FileChangeKind::Create && line.starts_with('+') {
                added_lines = added_lines.saturating_add(1);
            }
        }
    }
    flush_current(&mut current, &mut added_lines, &mut targets);
    targets
}

/// Parses all standard unified diff `@@ -a,b +c,d @@` hunk headers in `diff_text`.
pub fn parse_unified_hunks(diff_text: &str) -> Vec<ProvenanceHunk> {
    diff_text.lines().filter_map(parse_hunk_header).collect()
}

/// Parses a single unified diff header line (`@@ -old_start[,old_lines] +new_start[,new_lines] @@[ ctx]`).
pub fn parse_hunk_header(line: &str) -> Option<ProvenanceHunk> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, trailing) = rest.split_once(" @@")?;
    let (old_part, new_part) = ranges.split_once(" +")?;
    let (old_start, old_lines) = parse_range_pair(old_part)?;
    let (new_start, new_lines) = parse_range_pair(new_part)?;
    let summary = trailing.trim();
    Some(ProvenanceHunk {
        old_start,
        old_lines,
        new_start,
        new_lines,
        summary: (!summary.is_empty()).then(|| summary.to_owned()),
    })
}

fn parse_range_pair(spec: &str) -> Option<(u32, u32)> {
    match spec.split_once(',') {
        Some((start, count)) => Some((start.trim().parse().ok()?, count.trim().parse().ok()?)),
        None => Some((spec.trim().parse().ok()?, 1)),
    }
}

mod git;
pub use git::parse_git_diff_hunks;

/// Computes a deterministic line-range [`ProvenanceHunk`] by trimming identical prefix
/// and suffix lines between `before` and `after`.
pub fn compute_line_diff_hunks(
    before: Option<&str>,
    after: Option<&str>,
    summary: Option<String>,
) -> Vec<ProvenanceHunk> {
    let old_lines: Vec<&str> = before
        .map(|text| text.lines().collect())
        .unwrap_or_default();
    let new_lines: Vec<&str> = after.map(|text| text.lines().collect()).unwrap_or_default();

    if before.is_none() {
        if new_lines.is_empty() {
            return Vec::new();
        }
        return vec![ProvenanceHunk {
            old_start: 0,
            old_lines: 0,
            new_start: 1,
            new_lines: u32::try_from(new_lines.len()).unwrap_or(u32::MAX),
            summary,
        }];
    }
    if after.is_none() {
        if old_lines.is_empty() {
            return Vec::new();
        }
        return vec![ProvenanceHunk {
            old_start: 1,
            old_lines: u32::try_from(old_lines.len()).unwrap_or(u32::MAX),
            new_start: 0,
            new_lines: 0,
            summary,
        }];
    }

    let min_len = old_lines.len().min(new_lines.len());
    let mut prefix = 0usize;
    while prefix < min_len && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while prefix + suffix < old_lines.len()
        && prefix + suffix < new_lines.len()
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_changed = old_lines.len().saturating_sub(prefix + suffix);
    let new_changed = new_lines.len().saturating_sub(prefix + suffix);
    if old_changed == 0 && new_changed == 0 {
        return Vec::new();
    }

    let prefix_u32 = u32::try_from(prefix).unwrap_or(u32::MAX);
    let old_start = if old_changed == 0 {
        prefix_u32
    } else {
        prefix_u32.saturating_add(1)
    };
    let new_start = if new_changed == 0 {
        prefix_u32
    } else {
        prefix_u32.saturating_add(1)
    };
    vec![ProvenanceHunk {
        old_start,
        old_lines: u32::try_from(old_changed).unwrap_or(u32::MAX),
        new_start,
        new_lines: u32::try_from(new_changed).unwrap_or(u32::MAX),
        summary,
    }]
}
