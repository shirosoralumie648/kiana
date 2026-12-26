use std::path::{Path, PathBuf};

use kiana_agent_core::AgentToolResult;
use kiana_ai::types::{JsonValue, TextContent, TextKind, UserContentBlock};
use kiana_core::artifact_store::ArtifactStore;
use kiana_core::output_budget::{BudgetedOutput, ToolOutputPolicy};

use crate::ast_truncate::{MAX_SOURCE_BYTES, supports_path, truncate_source};
use crate::truncate::DEFAULT_MAX_LINES;

pub(super) fn path_from_params(params: &JsonValue) -> Option<PathBuf> {
    ["path", "file_path", "filePath"]
        .into_iter()
        .filter_map(|key| params.get(key).and_then(JsonValue::as_str))
        .map(Path::new)
        .find(|path| supports_path(path))
        .map(Path::to_owned)
}

fn preview(
    path: Option<&Path>,
    source: &str,
    budgeted: &BudgetedOutput,
    policy: ToolOutputPolicy,
) -> Option<String> {
    let path = path?;
    if source.len() > MAX_SOURCE_BYTES {
        return None;
    }
    let (safe, _) = kiana_core::artifact_store::redact_secrets(source);
    let outline = truncate_source(
        path,
        &safe,
        0..0,
        DEFAULT_MAX_LINES,
        policy.max_chars.min(policy.preview_chars),
        false,
    )?;
    match &budgeted.artifact {
        Some(handle) => Some(format!(
            "<persisted-output>\nOutput too large ({} chars). Full output saved to: {} ({})\nStructured source preview:\n{}\n</persisted-output>",
            budgeted.original_chars,
            handle.uri(),
            handle.path.display(),
            outline.content,
        )),
        None => Some(format!(
            "{}\n[output truncated: original {} chars]",
            outline.content, budgeted.original_chars,
        )),
    }
}

pub(super) fn apply_budget(
    result: &mut AgentToolResult<JsonValue>,
    tool_name: &str,
    store: &ArtifactStore,
    max_chars: Option<usize>,
    source_path: Option<&Path>,
) {
    if tool_name == "web_fetch" {
        return;
    }
    if result.content.is_empty()
        || result
            .content
            .iter()
            .any(|block| matches!(block, UserContentBlock::Image(_)))
    {
        return;
    }
    let joined: String = result
        .content
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(text) => Some(text.text.as_str()),
            UserContentBlock::Image(_) => None,
        })
        .collect();
    let mut policy = kiana_core::output_budget::ToolOutputPolicy::for_tool(tool_name);
    if let Some(max_chars) = max_chars {
        policy = policy.with_max_chars(max_chars);
    }
    let budgeted = kiana_core::output_budget::apply_output_budget_with_policy(
        tool_name,
        &joined,
        Some(store),
        policy,
    );
    if !budgeted.truncated {
        return;
    }
    result.content = vec![UserContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text: preview(source_path, &joined, &budgeted, policy).unwrap_or(budgeted.content),
        text_signature: None,
    })];
    if budgeted.spilled && result.details.is_null() {
        result.details = serde_json::json!({});
    }
    if let Some(handle) = &budgeted.artifact
        && let JsonValue::Object(details) = &mut result.details
    {
        details.insert(
            "artifact".to_string(),
            serde_json::json!({
                "id": handle.id,
                "uri": handle.uri(),
                "path": handle.path.to_string_lossy(),
                "bytes": handle.bytes,
                "redacted": handle.redacted,
            }),
        );
    }
}
