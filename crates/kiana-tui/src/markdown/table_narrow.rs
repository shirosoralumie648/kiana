use crate::accessibility::is_ascii_only;
use crate::components::markdown::{InlineStyleContext, Markdown};
use crate::markdown::TableToken;
use crate::selection_metadata::mark_decoration_line;
use crate::text::{truncate_to_width, wrap_text_with_ansi};

impl Markdown {
    pub(super) fn render_stacked_table(
        &self,
        token: &TableToken,
        width: usize,
        style: Option<&InlineStyleContext>,
    ) -> Vec<String> {
        let headers: Vec<_> = token
            .header
            .iter()
            .map(|cell| self.render_inline_tokens(&cell.tokens, style))
            .collect();
        let mut lines = Vec::new();
        if token.rows.is_empty() {
            for header in &headers {
                lines.extend(wrap_record(header, width));
            }
            return lines;
        }

        let rule_char = if is_ascii_only() { "-" } else { "─" };
        for (index, row) in token.rows.iter().enumerate() {
            if index > 0 {
                lines.push(mark_decoration_line(rule_char.repeat(width)));
            }
            for (header, cell) in headers.iter().zip(row) {
                let text = self.render_inline_tokens(&cell.tokens, style);
                let label = (self.theme.bold)(header);
                lines.extend(wrap_record(&format!("{label}: {text}"), width));
            }
        }
        lines
    }
}

fn wrap_record(record: &str, width: usize) -> impl Iterator<Item = String> {
    wrap_text_with_ansi(record, width)
        .into_iter()
        .map(move |line| truncate_to_width(&line, width, "", false))
}
