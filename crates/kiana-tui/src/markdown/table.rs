//! 表格渲染：`Markdown#renderTable`、`getLongestWordWidth`、`wrapCellText`。
//!
//! 列宽算法逐行对照 TS：自然宽度 / 最小词宽（上限 30）/ 权重分配 / 轮转补齐；
//! 太窄时改为逐条记录的键值布局。
//!
//! 列数取自表头，单元格按自然宽度、最小词宽和可用空间分配。
use unicode_width::UnicodeWidthChar;

use crate::components::markdown::{InlineStyleContext, Markdown};
use crate::markdown::{TableAlign, TableToken};
use crate::selection_metadata::{mark_decoration_line, mark_no_select};
use crate::text::{is_js_whitespace, visible_width, wrap_text_with_ansi};

fn table_row(cells: &[String]) -> String {
    let start = mark_no_select("│ ".into());
    let separator = mark_no_select(" │ ".into());
    let end = mark_no_select(" │".into());
    format!("{start}{}{end}", cells.join(&separator))
}

fn pad_cell(text: &str, width: usize, align: TableAlign) -> String {
    let padding = width.saturating_sub(visible_width(text));
    let left = match align {
        TableAlign::None | TableAlign::Left => 0,
        TableAlign::Center => padding / 2,
        TableAlign::Right => padding,
    };
    format!("{}{text}{}", " ".repeat(left), " ".repeat(padding - left))
}

impl Markdown {
    /// `getLongestWordWidth(text, maxWidth?)`：按 JS 空白切词，取可见宽度最大值。
    ///
    /// 只把 JS 空白当分隔符，标点不算词边界；宽度用 [`visible_width`] 计算，因此 ANSI
    /// 样式不计入。`max_width` 在取到最大值**之后**截断（`render_table` 传 `Some(30)`，
    /// 防止一个超长单词把整列撑开）。空串或全空白返回 0。
    pub(crate) fn get_longest_word_width(&self, text: &str, max_width: Option<usize>) -> usize {
        let mut longest = 0usize;
        let mut current = String::new();
        for ch in text.chars() {
            if is_js_whitespace(ch) {
                if !current.is_empty() {
                    longest = longest.max(visible_width(&current));
                    current.clear();
                }
            } else {
                current.push(ch);
            }
        }
        if !current.is_empty() {
            longest = longest.max(visible_width(&current));
        }
        match max_width {
            Some(max_width) => longest.min(max_width),
            None => longest,
        }
    }

    /// `wrapCellText(text, maxWidth, stylePrefix = "")`。
    ///
    /// 先按 `max_width.max(1)` 做 ANSI 感知换行（零宽换行没有意义，统一抬到 1）。
    /// 每行末尾都追加 `style_prefix` 恢复外层样式；除最后一行外还会先追加一个 SGR reset
    /// （关闭粗体/斜体/下划线/删除线等），防止单元格内部的样式泄漏到补白和下一列。输入为
    /// 空时返回一个空行（`wrap_text_with_ansi` 的行为）。
    pub(crate) fn wrap_cell_text(
        &self,
        text: &str,
        max_width: usize,
        style_prefix: &str,
    ) -> Vec<String> {
        let lines = wrap_text_with_ansi(text, max_width.max(1));
        let line_count = lines.len();
        lines
            .into_iter()
            .enumerate()
            .map(|(index, line)| {
                // 非最后一行在行尾重置文本样式，再恢复外层样式
                let style_reset = if index + 1 < line_count {
                    "\x1b[22;23;24;25;27;28;29;39m"
                } else {
                    ""
                };
                format!("{line}{style_reset}{style_prefix}")
            })
            .collect()
    }

    /// `renderTable(token, availableWidth, nextTokenType?, styleContext?)`。
    ///
    /// - `available_width`：内容区总列数（已扣 padding），**包含**表格边框。
    /// - `next_token_type`：下一个兄弟 token 的类型；存在且不是 `"space"` 时在表格后补一个
    ///   空行（space token 自己会产生空行，避免重复）。
    /// - `style_context`：行内样式上下文；其 `style_prefix` 会追加到每个换行后的单元格行尾。
    ///
    /// 返回渲染后的行（含边框与补白），不含背景/左右 padding。表头为空时返回空 `Vec`。
    ///
    /// 列宽是“先测量后分配”：自然宽度按整格渲染结果算，最小宽度按最长不可断词（上限 30）
    /// 算；两者都可能超过可用宽度，因此先压缩最小宽度，再按权重分配剩余空间，最后处理
    /// 整数除法的舍入误差（逐列 +1）。
    pub(crate) fn render_table(
        &self,
        token: &TableToken,
        available_width: usize,
        next_token_type: Option<&str>,
        style_context: Option<&InlineStyleContext>,
    ) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let num_cols = token.header.len();
        // 表头决定列数；没有表头就没有可渲染的列（数据行的单元格也无从定位）。
        if num_cols == 0 {
            return lines;
        }

        // 边框占用："│ " + (n-1) * " │ " + " │" = 3n + 1
        let border_overhead = 3 * num_cols + 1;
        let available_for_cells = available_width.saturating_sub(border_overhead);
        let cell_floor = if token.raw.chars().any(|ch| ch.width() == Some(2)) {
            2usize
        } else {
            1
        };
        let minimum = num_cols * cell_floor;
        if available_for_cells < minimum {
            let mut fallback = self.render_stacked_table(token, available_width, style_context);
            if next_token_type.is_some_and(|kind| kind != "space") {
                fallback.push(String::new());
            }
            return fallback;
        }
        let max_unbroken_word_width = 30usize;

        // 自然列宽（无约束时每列需要多宽）与最小词宽
        // Reserve room for wide glyphs before column compression.
        let mut natural_widths = vec![0usize; num_cols];
        let mut min_word_widths = vec![0usize; num_cols];
        for (index, cell) in token.header.iter().enumerate() {
            let header_text = self.render_inline_tokens(&cell.tokens, style_context);
            natural_widths[index] = visible_width(&header_text);
            min_word_widths[index] = self
                .get_longest_word_width(&header_text, Some(max_unbroken_word_width))
                .max(1);
        }
        for row in &token.rows {
            for (index, cell) in row.iter().enumerate() {
                let cell_text = self.render_inline_tokens(&cell.tokens, style_context);
                natural_widths[index] = natural_widths[index].max(visible_width(&cell_text));
                min_word_widths[index] = min_word_widths[index].max(
                    self.get_longest_word_width(&cell_text, Some(max_unbroken_word_width))
                        .max(1),
                );
            }
        }

        let mut min_column_widths = min_word_widths.clone();
        let mut min_cells_width: usize = min_column_widths.iter().sum();

        // Give every column space for a glyph before distributing width by word length.
        if min_cells_width > available_for_cells {
            min_column_widths = vec![cell_floor; num_cols];
            let remaining = available_for_cells - minimum;

            if remaining > 0 {
                let total_weight: usize = min_word_widths
                    .iter()
                    .map(|width| width.saturating_sub(cell_floor))
                    .sum();
                let growth: Vec<usize> = min_word_widths
                    .iter()
                    .map(|width| {
                        let weight = width.saturating_sub(cell_floor);
                        if total_weight > 0 {
                            ((weight as u128 * remaining as u128) / total_weight as u128) as usize
                        } else {
                            0
                        }
                    })
                    .collect();

                for index in 0..num_cols {
                    min_column_widths[index] += growth[index];
                }

                let allocated: usize = growth.iter().sum();
                let mut leftover = remaining - allocated;
                // 整数除法剩下的零头按列顺序逐列 +1（一轮最多 num_cols 列）。
                let mut index = 0usize;
                while leftover > 0 && index < num_cols {
                    min_column_widths[index] += 1;
                    leftover -= 1;
                    index += 1;
                }
            }

            min_cells_width = min_column_widths.iter().sum();
        }

        // 适配可用宽度的列宽
        let total_natural_width: usize = natural_widths.iter().sum::<usize>() + border_overhead;
        let mut column_widths: Vec<usize>;

        if total_natural_width <= available_width {
            // 自然放下
            // 每列取自然宽度与最小宽度的较大者。
            column_widths = (0..num_cols)
                .map(|index| natural_widths[index].max(min_column_widths[index]))
                .collect();
        } else {
            // 需要压缩列宽
            // 以最小宽度为底，按“自然宽度 - 最小宽度”的比例分配可用宽度。
            let total_grow_potential: usize = (0..num_cols)
                .map(|index| natural_widths[index].saturating_sub(min_column_widths[index]))
                .sum();
            let extra_width = available_for_cells.saturating_sub(min_cells_width);
            column_widths = (0..num_cols)
                .map(|index| {
                    let natural_width = natural_widths[index];
                    let min_width = min_column_widths[index];
                    let min_width_delta = natural_width.saturating_sub(min_width);
                    let grow = if total_grow_potential > 0 {
                        ((min_width_delta as u128 * extra_width as u128)
                            / total_grow_potential as u128) as usize
                    } else {
                        0
                    };
                    min_width + grow
                })
                .collect();

            // 分配舍入误差
            // 只加给还没到自然宽度的列；一轮下来一列都加不了就退出，避免死循环。
            let allocated: usize = column_widths.iter().sum();
            let mut remaining = available_for_cells.saturating_sub(allocated);
            while remaining > 0 {
                let mut grew = false;
                for index in 0..num_cols {
                    if remaining == 0 {
                        break;
                    }
                    if column_widths[index] < natural_widths[index] {
                        column_widths[index] += 1;
                        remaining -= 1;
                        grew = true;
                    }
                }
                if !grew {
                    break;
                }
            }
        }

        // 顶边框
        let top_border_cells: Vec<String> = column_widths
            .iter()
            .map(|width| "─".repeat(*width))
            .collect();
        lines.push(mark_decoration_line(format!(
            "┌─{}─┐",
            top_border_cells.join("─┬─")
        )));

        let style_prefix = style_context
            .map(|context| context.style_prefix.as_str())
            .unwrap_or("");

        // 表头（带换行）
        let mut header_cell_lines: Vec<Vec<String>> = Vec::new();
        for (index, cell) in token.header.iter().enumerate() {
            let text = self.render_inline_tokens(&cell.tokens, style_context);
            header_cell_lines.push(self.wrap_cell_text(&text, column_widths[index], style_prefix));
        }
        // 表头行高 = 该行所有单元格换行后的最大行数，短单元格在下方补空串。
        let header_line_count = header_cell_lines
            .iter()
            .map(|cell_lines| cell_lines.len())
            .max()
            .unwrap_or(0);

        for line_index in 0..header_line_count {
            let mut row_parts: Vec<String> = Vec::new();
            for (column_index, cell_lines) in header_cell_lines.iter().enumerate() {
                let text = cell_lines.get(line_index).map(String::as_str).unwrap_or("");
                // 按可见宽度补空格到列宽，然后整体加粗；加粗在补白之后，不影响宽度计算。
                let padded = pad_cell(
                    text,
                    column_widths[column_index],
                    token.header[column_index].align,
                );
                row_parts.push((self.theme.bold)(&padded));
            }
            lines.push(table_row(&row_parts));
        }

        // 分隔线
        let separator_cells: Vec<String> = column_widths
            .iter()
            .map(|width| "─".repeat(*width))
            .collect();
        let separator_line = mark_decoration_line(format!("├─{}─┤", separator_cells.join("─┼─")));
        lines.push(separator_line.clone());

        // 数据行（带换行）
        // 与表头相同的换行/补白流程，但不套 theme.bold。
        for (row_index, row) in token.rows.iter().enumerate() {
            let mut row_cell_lines: Vec<Vec<String>> = Vec::new();
            for (index, cell) in row.iter().enumerate() {
                let text = self.render_inline_tokens(&cell.tokens, style_context);
                row_cell_lines.push(self.wrap_cell_text(&text, column_widths[index], style_prefix));
            }
            let row_line_count = row_cell_lines
                .iter()
                .map(|cell_lines| cell_lines.len())
                .max()
                .unwrap_or(0);

            for line_index in 0..row_line_count {
                let mut row_parts: Vec<String> = Vec::new();
                for (column_index, cell_lines) in row_cell_lines.iter().enumerate() {
                    let text = cell_lines.get(line_index).map(String::as_str).unwrap_or("");
                    row_parts.push(pad_cell(
                        text,
                        column_widths[column_index],
                        row[column_index].align,
                    ));
                }
                lines.push(table_row(&row_parts));
            }

            if row_index + 1 < token.rows.len() {
                // 行之间复用同一条分隔线；最后一行之后不再补。
                lines.push(separator_line.clone());
            }
        }

        // 底边框
        let bottom_border_cells: Vec<String> = column_widths
            .iter()
            .map(|width| "─".repeat(*width))
            .collect();
        lines.push(mark_decoration_line(format!(
            "└─{}─┘",
            bottom_border_cells.join("─┴─")
        )));

        if next_token_type.is_some_and(|kind| kind != "space") {
            // 表格后补空行
            // next token 是 space 时由 space token 自己产生空行，避免重复。
            lines.push(String::new());
        }
        lines
    }
}
