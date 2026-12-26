use super::*;

pub(super) fn format_edit_result(
    path: &str,
    edit_count: usize,
    plan: crate::index::multi_edit::FileEditPlan,
    normalized_content: &str,
    final_content: &str,
    diff_presented: bool,
    fallback: Option<&'static str>,
) -> AgentToolResult<JsonValue> {
    // diff/patch 使用 LF 归一化、去 BOM 的文本，不是写盘的最终字节。
    // `details` 在旧的 diff/patch/firstChangedLine 之后追加策略与逐 edit
    // 产物；额外字段对旧渲染器是前向兼容的（它只按名读取已知字段）。
    let mut details = serde_json::Map::new();
    let plan_patch = if plan.path == path {
        plan.patch.clone()
    } else {
        crate::edit_diff::generate_unified_patch(path, &plan.base_content, &plan.new_content)
    };
    let (diff, patch, first_changed_line) = if diff_presented {
        let final_text = normalize_to_lf(&split_bom(final_content).text);
        if final_text == plan.new_content {
            (plan.diff, plan_patch, plan.first_changed_line)
        } else {
            let diff = crate::edit_diff::generate_diff_string(normalized_content, &final_text);
            let patch =
                crate::edit_diff::generate_unified_patch(path, normalized_content, &final_text);
            (diff.diff, patch, diff.first_changed_line)
        }
    } else {
        (plan.diff, plan_patch, plan.first_changed_line)
    };
    details.insert("diff".to_string(), JsonValue::String(diff));
    details.insert("patch".to_string(), JsonValue::String(patch));
    if let Some(first_changed_line) = first_changed_line {
        details.insert(
            "firstChangedLine".to_string(),
            JsonValue::Number(serde_json::Number::from(first_changed_line)),
        );
    }
    details.insert(
        "strategy".to_string(),
        JsonValue::String(plan.strategy.as_str().to_string()),
    );
    details.insert(
        "strategyVariant".to_string(),
        JsonValue::String(plan.strategy.variant_name().to_string()),
    );
    add_edit_details(&mut details, &plan.edits);
    if let Some(reason) = fallback {
        details.insert(
            "diffFallback".to_string(),
            JsonValue::String(reason.to_string()),
        );
    }

    let mut message = format!("Successfully replaced {} block(s) in {path}.", edit_count);
    let loose_edits: Vec<_> = plan
        .edits
        .iter()
        .filter(|edit| edit.strategy != crate::index::multi_edit::EditStrategy::Exact)
        .collect();
    if !loose_edits.is_empty() {
        message
            .push_str("\nNote: matched loosely, not an exact match (不是精确匹配). Changed lines:");
        for edit in loose_edits {
            message.push_str(&format!(
                "\nedits[{}] (strategy={}, {}):\n{}",
                edit.edit_index,
                edit.strategy.as_str(),
                edit.line_range,
                edit.snippet
            ));
        }
        details.insert("exactMatch".to_string(), JsonValue::Bool(false));
    }

    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            // 计数用 edit_count；1 也写作 "block(s)"（当前稳定文案，改动需同步测试）。
            text: message,
            text_signature: None,
        })],
        details: JsonValue::Object(details),
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

/// 路径是符号链接时，说明实际修改的是哪个目标文件。
pub(super) fn mark_symlink_target(
    result: &mut AgentToolResult<JsonValue>,
    path: &str,
    target: &Path,
) {
    if let Some(UserContentBlock::Text(text)) = result.content.first_mut() {
        text.text.push_str(&format!(
            "\nNote: {path} is a symbolic link; the target file {} was modified and the link was left in place.",
            target.display()
        ));
    }
}

/// 文件在读取后于目标段之外被外部改动、这次编辑保留了那些改动时，补充说明并打标记。
pub(super) fn mark_external_change(result: &mut AgentToolResult<JsonValue>) {
    if let Some(UserContentBlock::Text(text)) = result.content.first_mut() {
        text.text.push_str(
            "\nNote: the file changed on disk outside the edited region since it was read \
             (文件在外面变过); those external changes were preserved.",
        );
    }
    if let JsonValue::Object(details) = &mut result.details {
        details.insert("externalChange".to_string(), JsonValue::Bool(true));
    }
}

fn add_edit_details(
    details: &mut serde_json::Map<String, JsonValue>,
    edits: &[crate::index::multi_edit::AppliedEdit],
) {
    details.insert(
        "editStrategies".to_string(),
        JsonValue::Array(
            edits
                .iter()
                .map(|edit| {
                    serde_json::json!({
                        "editIndex": edit.edit_index,
                        "strategy": edit.strategy,
                        "lineRange": edit.line_range,
                    })
                })
                .collect(),
        ),
    );
    details.insert(
        "strategyEvents".to_string(),
        serde_json::to_value(
            edits
                .iter()
                .map(|edit| EditStrategyEvent::new(edit.edit_index, edit.strategy, edit.line_range))
                .collect::<Vec<_>>(),
        )
        .unwrap_or_else(|_| JsonValue::Array(Vec::new())),
    );
    details.insert(
        "hunks".to_string(),
        JsonValue::Array(
            edits
                .iter()
                .map(|edit| {
                    serde_json::json!({
                        "editIndex": edit.edit_index,
                        "lineRange": edit.line_range,
                        "hunk": edit.hunk,
                    })
                })
                .collect(),
        ),
    );
    details.insert(
        "edits".to_string(),
        JsonValue::Array(
            edits
                .iter()
                .map(|edit| {
                    serde_json::json!({
                        "editIndex": edit.edit_index,
                        "status": "applied",
                        "strategy": edit.strategy,
                        "lineRange": edit.line_range,
                        "hunk": edit.hunk,
                        "snippet": edit.snippet,
                    })
                })
                .collect(),
        ),
    );
    details.insert(
        "changedLineCount".to_string(),
        JsonValue::Number(serde_json::Number::from(edits.len() as u64)),
    );
}
