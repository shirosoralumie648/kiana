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
    let (diff, patch, first_changed_line) = if diff_presented {
        let final_text = normalize_to_lf(&split_bom(final_content).text);
        if final_text == plan.new_content {
            (plan.diff, plan.patch, plan.first_changed_line)
        } else {
            let diff = crate::edit_diff::generate_diff_string(normalized_content, &final_text);
            let patch =
                crate::edit_diff::generate_unified_patch(path, normalized_content, &final_text);
            (diff.diff, patch, diff.first_changed_line)
        }
    } else {
        (plan.diff, plan.patch, plan.first_changed_line)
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

    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            // 计数用 edit_count；1 也写作 "block(s)"（当前稳定文案，改动需同步测试）。
            text: format!("Successfully replaced {} block(s) in {path}.", edit_count),
            text_signature: None,
        })],
        details: JsonValue::Object(details),
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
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
