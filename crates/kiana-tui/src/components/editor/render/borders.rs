//! Render the editor scroll indicators and test narrow layouts.

use super::*;

/// `createScrollBorder(direction, hiddenLineCount, width)`。
///
/// 按可用宽度依次尝试三种形态：
/// 1. 标签（` ↑ N more `，前后各一空格）外还能余出 2 列：标签居中，两侧用 `─` 填满；
/// 2. 放得下左对齐的 `indicator`（`─── ↑ N more `）：右侧补 `─`；
/// 3. 都放不下：把 `indicator` 按列宽截到 `width - visible_width(ellipsis)` 后拼 `...`，
///    保证不切坏宽字符。
///
/// `width == 0` 时返回空串。返回的是未着色文本；调用方
/// [`Editor::base_top_border`]/[`Editor::base_bottom_border`] 再统一着色。
pub(super) fn create_scroll_border(
    direction: &str,
    hidden_line_count: usize,
    width: usize,
) -> String {
    let rule = if is_ascii_only() { "-" } else { "─" };
    let available_width = width;
    let label = format!(" {direction} {hidden_line_count} more ");
    let label_width = visible_width(&label);
    if label_width + 2 <= available_width {
        let left_width = (available_width - label_width) / 2;
        return format!(
            "{}{}{}",
            rule.repeat(left_width),
            label,
            rule.repeat(available_width - left_width - label_width)
        );
    }

    let indicator = format!("{} {direction} {hidden_line_count} more ", rule.repeat(3));
    let remaining = available_width.saturating_sub(visible_width(&indicator));
    // `remaining >= 0` 在 usize 上恒真（JS 的 `availableWidth - visibleWidth(indicator)` 可能为负，
    // 此时 `remaining >= 0` 为 false，落到省略号分支）。
    if visible_width(&indicator) <= available_width {
        return format!("{indicator}{}", rule.repeat(remaining));
    }

    let ellipsis: String = "...".chars().take(available_width).collect();
    let indicator_width = available_width.saturating_sub(visible_width(&ellipsis));
    format!(
        "{}{}",
        slice_by_column(&indicator, 0, indicator_width, true),
        ellipsis
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io;
    use std::rc::Rc;

    use crate::accessibility::set_ascii_only_override;
    use crate::components::editor::{Editor, EditorOptions, EditorTheme, EditorTui};
    use crate::terminal::ProcessTerminal;
    use crate::text::strip_terminal_sequences;

    use super::*;

    fn test_editor() -> Editor {
        let terminal = Rc::new(RefCell::new(
            Box::new(ProcessTerminal::with_output(Box::new(io::sink())))
                as Box<dyn crate::terminal_colors::Terminal>,
        ));
        Editor::new(
            EditorTui::new(terminal, Rc::new(|| {})),
            EditorTheme::plain(),
            EditorOptions::default(),
        )
    }

    #[test]
    fn ascii_only_mode_renders_editor_borders_and_scroll_indicators_in_pure_ascii() {
        set_ascii_only_override(Some(true));
        let editor = test_editor();

        let plain_top = editor.base_top_border(12, 0);
        let plain_bottom = editor.base_bottom_border(12, 0);
        assert_eq!(plain_top, "------------");
        assert_eq!(plain_bottom, "------------");

        for width in [30usize, 18, 10, 4] {
            let top = strip_terminal_sequences(&editor.base_top_border(width, 7));
            let bottom = strip_terminal_sequences(&editor.base_bottom_border(width, 3));
            assert!(top.is_ascii(), "non-ASCII top border at {width}: {top:?}");
            assert!(
                bottom.is_ascii(),
                "non-ASCII bottom border at {width}: {bottom:?}"
            );
            assert_eq!(visible_width(&top), width);
            assert_eq!(visible_width(&bottom), width);
        }

        let centered_top = editor.base_top_border(24, 5);
        assert!(centered_top.contains(" ^ 5 more "));
        assert!(centered_top.starts_with('-') && centered_top.ends_with('-'));

        let centered_bottom = editor.base_bottom_border(24, 2);
        assert!(centered_bottom.contains(" v 2 more "));
        assert!(centered_bottom.starts_with('-') && centered_bottom.ends_with('-'));

        set_ascii_only_override(None);
    }
}
