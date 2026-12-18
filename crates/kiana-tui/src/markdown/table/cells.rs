//! Table cell padding, separators and border glyphs.

use super::*;

pub(super) struct TableGlyphs {
    pub(super) vertical: &'static str,
    pub(super) horizontal: &'static str,
    pub(super) top_left: &'static str,
    pub(super) top_mid: &'static str,
    pub(super) top_right: &'static str,
    pub(super) mid_left: &'static str,
    pub(super) mid_cross: &'static str,
    pub(super) mid_right: &'static str,
    pub(super) bottom_left: &'static str,
    pub(super) bottom_mid: &'static str,
    pub(super) bottom_right: &'static str,
}

const UNICODE_TABLE_GLYPHS: TableGlyphs = TableGlyphs {
    vertical: "│",
    horizontal: "─",
    top_left: "┌",
    top_mid: "┬",
    top_right: "┐",
    mid_left: "├",
    mid_cross: "┼",
    mid_right: "┤",
    bottom_left: "└",
    bottom_mid: "┴",
    bottom_right: "┘",
};

const ASCII_TABLE_GLYPHS: TableGlyphs = TableGlyphs {
    vertical: "|",
    horizontal: "-",
    top_left: "+",
    top_mid: "+",
    top_right: "+",
    mid_left: "+",
    mid_cross: "+",
    mid_right: "+",
    bottom_left: "+",
    bottom_mid: "+",
    bottom_right: "+",
};

pub(super) fn table_glyphs() -> &'static TableGlyphs {
    if is_ascii_only() {
        &ASCII_TABLE_GLYPHS
    } else {
        &UNICODE_TABLE_GLYPHS
    }
}

pub(super) fn has_wide_grapheme(text: &str) -> bool {
    get_grapheme_segmenter()
        .segment(text)
        .any(|segment| segment.segment != "\t" && grapheme_width(segment.segment) >= 2)
}

pub(super) fn table_row(cells: &[String], glyphs: &TableGlyphs) -> String {
    let start = mark_no_select(format!("{} ", glyphs.vertical));
    let separator = mark_no_select(format!(" {} ", glyphs.vertical));
    let end = mark_no_select(format!(" {}", glyphs.vertical));
    format!("{start}{}{end}", cells.join(&separator))
}

pub(super) fn border_line(
    column_widths: &[usize],
    left: &str,
    mid: &str,
    right: &str,
    horizontal: &str,
) -> String {
    let cells: Vec<String> = column_widths
        .iter()
        .map(|width| horizontal.repeat(*width))
        .collect();
    let joiner = format!("{horizontal}{mid}{horizontal}");
    mark_decoration_line(format!(
        "{left}{horizontal}{}{horizontal}{right}",
        cells.join(&joiner)
    ))
}

pub(super) fn pad_cell(text: &str, width: usize, align: TableAlign) -> String {
    let padding = width.saturating_sub(visible_width(text));
    let left = match align {
        TableAlign::None | TableAlign::Left => 0,
        TableAlign::Center => padding / 2,
        TableAlign::Right => padding,
    };
    format!("{}{text}{}", " ".repeat(left), " ".repeat(padding - left))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::accessibility::set_ascii_only_override;
    use crate::components::markdown::{Markdown, MarkdownTheme};
    use crate::text::strip_terminal_sequences;
    use crate::tui::Component;

    fn plain_theme() -> MarkdownTheme {
        let id: crate::components::markdown::StyleFn = Arc::new(|text: &str| text.to_string());
        MarkdownTheme {
            heading: Arc::clone(&id),
            link: Arc::clone(&id),
            link_url: Arc::clone(&id),
            code: Arc::clone(&id),
            code_block: Arc::clone(&id),
            code_block_border: Arc::clone(&id),
            quote: Arc::clone(&id),
            quote_border: Arc::clone(&id),
            hr: Arc::clone(&id),
            list_bullet: Arc::clone(&id),
            bold: Arc::clone(&id),
            italic: Arc::clone(&id),
            strikethrough: Arc::clone(&id),
            underline: id,
            highlight_code: None,
            code_block_indent: None,
        }
    }

    #[test]
    fn wide_grapheme_detection_matches_visible_width_for_cjk_emoji_vs16_and_regional_indicators() {
        assert!(!has_wide_grapheme("plain ASCII 123"));
        assert!(!has_wide_grapheme("a\tb"));
        assert!(has_wide_grapheme("中文"));
        assert!(has_wide_grapheme("🚀"));
        // VS16 emoji sequence: unicode_width::UnicodeWidthChar sees 1 + 0, grapheme_width sees 2.
        assert_eq!(visible_width("❤️"), 2);
        assert!(has_wide_grapheme("❤️"));
        assert_eq!(visible_width("⚠️"), 2);
        assert!(has_wide_grapheme("⚠️"));
        // Regional indicators (flag pair and lone indicator) have grapheme_width == 2.
        assert_eq!(visible_width("🇺🇸"), 2);
        assert!(has_wide_grapheme("🇺🇸"));
        assert_eq!(visible_width("🇺"), 2);
        assert!(has_wide_grapheme("🇺"));
    }

    #[test]
    fn table_column_widths_align_cjk_emoji_vs16_and_regional_indicators_with_visible_width() {
        set_ascii_only_override(Some(false));
        let source = "| Kind | Glyph |\n| --- | --- |\n| CJK | 中文 |\n| Emoji | 🚀 |\n| VS16 | ❤️ |\n| Flag | 🇺🇸 |";
        let mut markdown = Markdown::new(source, 0, 0, plain_theme());
        let lines = markdown.render(40);
        let plain: Vec<String> = lines
            .iter()
            .map(|line| strip_terminal_sequences(line).trim_end().to_string())
            .collect();
        let expected_width = visible_width(&plain[0]);
        assert!(expected_width > 0);
        for line in &plain {
            assert_eq!(
                visible_width(line),
                expected_width,
                "misaligned row: {line:?}"
            );
        }

        // Narrow boundary check: 2 columns have border_overhead = 7.
        // At width 10, available_for_cells = 3 < 2 * cell_floor (4), so VS16 and regional
        // indicators must fall back to stacked layout instead of squeezing to width 1.
        for wide_table in [
            "| A | B |\n| --- | --- |\n| ❤️ | x |",
            "| A | B |\n| --- | --- |\n| 🇺🇸 | x |",
        ] {
            let mut narrow = Markdown::new(wide_table, 0, 0, plain_theme());
            let narrow_lines = narrow.render(10);
            assert!(
                narrow_lines
                    .iter()
                    .all(|line| !strip_terminal_sequences(line).contains('┌')),
                "expected stacked fallback for wide glyph at width 10: {narrow_lines:?}"
            );
            for line in &narrow_lines {
                assert!(visible_width(line) <= 10, "overflowed width 10: {line:?}");
            }
        }
        set_ascii_only_override(None);
    }

    #[test]
    fn ascii_only_mode_emits_pure_ascii_borders_for_normal_and_narrow_tables() {
        set_ascii_only_override(Some(true));
        let source = "| Name | Role |\n| --- | --- |\n| Ada | Eng |\n| Lin | Ops |";

        let mut wide = Markdown::new(source, 0, 0, plain_theme());
        let wide_lines = wide.render(30);
        let wide_plain: Vec<String> = wide_lines
            .iter()
            .map(|line| strip_terminal_sequences(line).trim_end().to_string())
            .collect();
        assert_eq!(
            wide_plain,
            vec![
                "+------+------+",
                "| Name | Role |",
                "+------+------+",
                "| Ada  | Eng  |",
                "+------+------+",
                "| Lin  | Ops  |",
                "+------+------+",
            ]
        );
        assert!(wide_plain.iter().all(|line| line.is_ascii()));

        // Narrow stacked table uses ASCII `-` separator instead of `─`.
        let mut narrow = Markdown::new(source, 0, 0, plain_theme());
        let narrow_lines = narrow.render(8);
        let narrow_plain: Vec<String> = narrow_lines
            .iter()
            .map(|line| strip_terminal_sequences(line).trim_end().to_string())
            .collect();
        assert!(narrow_plain.iter().any(|line| line == "--------"));
        assert!(narrow_plain.iter().all(|line| line.is_ascii()));

        set_ascii_only_override(None);
    }
}
