use super::super::*;

pub(super) async fn finish_collected(
    execute: &FindExecute,
    program: &str,
    collected: super::Collected,
    signal: Option<&CancellationToken>,
    effective_limit: f64,
) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
    if collected.aborted || signal.is_some_and(CancellationToken::is_cancelled) {
        return Err(tool_error("Operation aborted"));
    }
    if collected.failed && collected.matched == 0 {
        let filtered = execute.options.path_filter.is_some();
        let stderr = kiana_json::js_string::js_trim(&collected.stderr);
        let error_message = if !filtered && !stderr.is_empty() {
            stderr.to_string()
        } else {
            format!(
                "{program} exited with code {}",
                js_exit_code(collected.exit_code)
            )
        };
        return Err(tool_error(error_message));
    }
    let mut result = execute
        .ordered_result(
            &collected.search_path,
            collected.candidates,
            collected.matched,
            signal,
            effective_limit,
        )
        .await?;
    if collected.failed {
        if let Some(UserContentBlock::Text(text)) = result.content.first_mut() {
            text.text
                .push_str("\n\n[Search failed after finding results; results may be incomplete]");
        }
        // build_result 的 details 是对象或 null，保留已有的限制和截断信息。
        result.details["isPartial"] = JsonValue::Bool(true);
        // 扩展事件的 FindToolDetails 只保留已知字段。
        result.structured_content = Some(result.details.clone());
    }
    Ok(result)
}
