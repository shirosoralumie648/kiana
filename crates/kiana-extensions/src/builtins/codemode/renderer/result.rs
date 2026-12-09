use kiana_agent_core::AgentToolResult;
use kiana_ai::types::{JsonValue, UserContentBlock};
use kiana_ext_api::tool_types::{ToolRenderContext, ToolRenderResultOptions};
use kiana_tui::components::spacer::Spacer;
use kiana_tui::components::text_component::Text;
use kiana_tui::components::truncated_text::TruncatedText;
use kiana_tui::theme::theme::Theme;
use kiana_tui::theme::theme_tokens::ThemeColor;
use kiana_tui::tui::{Component, Container};
use kiana_tui::ui_kit::keybinding_hints::key_hint;
use kiana_tui::ui_kit::visual_truncate::{Keep, VisualLinePreview, VisualLinePreviewOptions};

use super::{
    CALL_PREVIEW_COUNT, OUTPUT_PREVIEW_LINES, SCRIPT_HEADER, ansi_parts, format_call, format_cost,
};
use crate::builtins::codemode::execute::TOOL_CALL_WARNING;
use crate::builtins::codemode::tool::{CodemodeNestedCall, CodemodeRenderDetails};

pub(super) fn render_result(
    result: &AgentToolResult<JsonValue>,
    options: &ToolRenderResultOptions,
    theme: &Theme,
    context: &ToolRenderContext,
) -> Box<dyn Component> {
    let timer_text = kiana_tools::render_utils::tool_timer_text(context, options.is_partial);
    let mut component = Container::new();
    let details: CodemodeRenderDetails =
        serde_json::from_value(result.details.clone()).unwrap_or_default();
    let calls = details.tool.calls;
    let mut output = result_text(result, context.show_images);
    let mut preview_lines = OUTPUT_PREVIEW_LINES;
    if !options.expanded && !options.is_partial && context.is_error {
        let (before_error, legacy_error) = split_script_error(&output);
        let error = details
            .script_error
            .as_deref()
            .or_else(|| legacy_error.and_then(|error| error.lines().next()));
        if let Some(error) = error {
            component.add_child(Box::new(Spacer::new()));
            component.add_child(Box::new(TruncatedText::new(theme.fg(
                ThemeColor::Error,
                &format!("Script error: {}", clean_error_line(error)),
            ))));
            if !calls.is_empty()
                || legacy_error.is_some_and(|error| error.contains(TOOL_CALL_WARNING))
            {
                component.add_child(Box::new(Text::with_padding(
                    theme.fg(
                        ThemeColor::Warning,
                        "Tool call side effects were not rolled back.",
                    ),
                    0,
                    0,
                )));
            }
            if let Some(legacy_error) = legacy_error {
                let preview = before_error
                    .lines()
                    .chain(legacy_error.lines().skip(1))
                    .filter(|line| !line.starts_with(TOOL_CALL_WARNING))
                    .collect::<Vec<_>>()
                    .join("\n");
                output = kiana_json::js_string::js_trim(&preview).to_string();
            }
            preview_lines -= 2;
        }
    }
    render_calls(&mut component, &calls, theme, options.expanded);

    if !output.is_empty() {
        let color = if options.is_partial {
            ThemeColor::Warning
        } else if context.is_error {
            ThemeColor::Error
        } else {
            ThemeColor::ToolOutput
        };
        let styled = kiana_tools::render_utils::replace_tabs(&output)
            .split('\n')
            .map(|line| theme.fg(color, line))
            .collect::<Vec<_>>()
            .join("\n");
        component.add_child(Box::new(Spacer::new()));
        if options.expanded || options.is_partial {
            component.add_child(Box::new(Text::with_padding(styled, 0, 0)));
        } else {
            // 限制换行后的可视行，而不是逻辑行：脚本输出常常是一整行 JSON。
            let (muted_open, muted_close) = ansi_parts(theme, ThemeColor::Muted);
            let hint = key_hint("app.tools.expand", "to expand");
            component.add_child(Box::new(VisualLinePreview::new(
                VisualLinePreviewOptions {
                    text: styled,
                    max_visual_lines: preview_lines,
                    keep: if context.is_error { Keep::End } else { Keep::Start },
                    format_hint: Box::new(move |hidden| {
                        format!(
                            "{muted_open}... ({hidden} more lines,{muted_close} {hint}{muted_open}){muted_close}"
                        )
                    }),
                },
            )));
        }
    }
    if !options.expanded
        && let Some(full_output_path) = &details.tool.full_output_path
    {
        component.add_child(Box::new(Text::with_padding(
            theme.fg(
                ThemeColor::Muted,
                &format!("Full output: {full_output_path}"),
            ),
            0,
            0,
        )));
    }
    // 计时行独立于正文：没有输出也会显示 `Elapsed`（运行中）或 `Took`（已结束）。
    if let Some(timer_text) = timer_text {
        component.add_child(Box::new(Spacer::new()));
        component.add_child(Box::new(Text::with_padding(
            theme.fg(ThemeColor::Muted, &timer_text),
            0,
            0,
        )));
    }
    Box::new(component)
}

fn render_calls(
    component: &mut Container,
    calls: &[CodemodeNestedCall],
    theme: &Theme,
    expanded: bool,
) {
    if calls.is_empty() {
        return;
    }
    // 折叠时只显示最后 CALL_PREVIEW_COUNT 个；saturating_sub 处理调用数不足的
    // 情况（此时 shown 就是全部 calls）。
    let shown: &[CodemodeNestedCall] = if expanded {
        calls
    } else {
        &calls[calls.len().saturating_sub(CALL_PREVIEW_COUNT)..]
    };
    component.add_child(Box::new(Spacer::new()));
    if shown.len() < calls.len() {
        component.add_child(Box::new(Text::with_padding(
            format!(
                "{} {}{}",
                theme.fg(
                    ThemeColor::Muted,
                    &format!("... ({} earlier calls,", calls.len() - shown.len())
                ),
                key_hint("app.tools.expand", "to expand"),
                theme.fg(ThemeColor::Muted, ")")
            ),
            0,
            0,
        )));
    }
    for call in shown {
        component.add_child(Box::new(Text::with_padding(
            format_call(call, theme, expanded),
            0,
            0,
        )));
        if !expanded && let Some(error) = &call.error {
            component.add_child(Box::new(TruncatedText::new(theme.fg(
                ThemeColor::Error,
                &format!("    {}", clean_error_line(error)),
            ))));
        }
    }
    // 合计按全部 calls（含折叠隐藏的调用）计算，而不是只算 shown；与逐行显示的
    // 判断一致，只统计非 0、非 NaN 的成本。
    let priced: Vec<&CodemodeNestedCall> = calls
        .iter()
        .filter(|call| call.cost.is_some_and(|cost| cost != 0.0 && !cost.is_nan()))
        .collect();
    if priced.len() > 1 {
        let total: f64 = priced.iter().map(|call| call.cost.unwrap_or(0.0)).sum();
        component.add_child(Box::new(Text::with_padding(
            theme.fg(
                ThemeColor::Muted,
                &format!("Model calls: {}", format_cost(total)),
            ),
            0,
            0,
        )));
    }
}

fn result_text(result: &AgentToolResult<JsonValue>, show_images: bool) -> String {
    let output = if matches!(result.content.first(), Some(UserContentBlock::Text(text)) if SCRIPT_HEADER.is_match(&text.text))
    {
        let mut without_header = result.clone();
        without_header.content.remove(0);
        kiana_tools::render_utils::get_text_output(Some(&without_header), show_images)
    } else {
        kiana_tools::render_utils::get_text_output(Some(result), show_images)
    };
    kiana_json::js_string::js_trim(&output).to_string()
}

// Older session records only carry the script error in their display text.
fn split_script_error(output: &str) -> (&str, Option<&str>) {
    match output.rsplit_once("\nScript error:\n") {
        Some((output, error)) => (output, Some(error)),
        None => match output.strip_prefix("Script error:\n") {
            Some(error) => ("", Some(error)),
            None => (output, None),
        },
    }
}

fn clean_error_line(error: &str) -> String {
    let line = error.lines().next().unwrap_or_default();
    kiana_core::shell::sanitize_binary_output(&kiana_core::ansi::strip_ansi(line))
}
