//! Shell output formatting.
use super::*;

pub(super) fn format_output(
    snapshot: &OutputSnapshot,
    last_line_bytes: usize,
    empty_text: &str,
) -> (String, Option<BashToolDetails>) {
    let truncation = &snapshot.truncation;
    let mut text = if snapshot.content.is_empty() {
        empty_text.to_string()
    } else {
        let cleaned = clean_command_output(
            &snapshot.content,
            usize::try_from(truncation.total_bytes).unwrap_or(usize::MAX),
            snapshot.full_output_path.as_deref(),
        );
        if cleaned.is_empty() {
            empty_text.to_string()
        } else {
            cleaned
        }
    };
    let mut details: Option<BashToolDetails> = None;
    if truncation.truncated {
        details = Some(BashToolDetails {
            truncation: Some(truncation.clone()),
            full_output_path: snapshot.full_output_path.clone(),
            shell_diagnostics: Vec::new(),
        });
        let start_line = truncation.total_lines - truncation.output_lines + 1;
        let end_line = truncation.total_lines;
        let full_output_path = snapshot.full_output_path.as_deref().unwrap_or("undefined");
        if truncation.last_line_partial {
            let last_line_size = format_size(last_line_bytes as u64);
            text.push_str(&format!(
                "\n\n[Showing last {} of line {end_line} (line is {last_line_size}). Full output: {full_output_path}]",
                format_size(truncation.output_bytes)
            ));
        } else if truncation.truncated_by == Some(kiana_ext_api::tool_types::TruncatedBy::Lines) {
            text.push_str(&format!(
                "\n\n[Showing lines {start_line}-{end_line} of {}. Full output: {full_output_path}]",
                truncation.total_lines
            ));
        } else {
            text.push_str(&format!(
                "\n\n[Showing lines {start_line}-{end_line} of {} ({} limit). Full output: {full_output_path}]",
                truncation.total_lines,
                format_size(DEFAULT_MAX_BYTES as u64)
            ));
        }
    }
    (text, details)
}

pub(super) async fn structured(
    accumulator: &OutputAccumulator,
    snapshot: &OutputSnapshot,
    exit_code: i32,
    started_at: Instant,
) -> Result<JsonValue, AgentToolError> {
    let wall_time_seconds = (((started_at.elapsed().as_millis() as f64) / 100.0).round()) / 10.0;
    let full_output = accumulator
        .read_full_output(STRUCTURED_OUTPUT_MAX_BYTES)
        .await
        .map_err(|error| tool_error(error.to_string()))?;
    Ok(BashToolOutput {
        output: full_output.content,
        truncated: full_output.truncated,
        full_output_path: if full_output.truncated {
            snapshot.full_output_path.clone()
        } else {
            None
        },
        exit_code,
        wall_time_seconds,
    }
    .to_json_value())
}
