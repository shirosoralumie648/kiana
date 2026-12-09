//! Render fenced code and annotate its display-only fences and gutter.

use crate::components::markdown::Markdown;
use crate::selection_metadata::{mark_decoration_line, mark_no_select};

impl Markdown {
    pub(crate) fn render_code_block(&self, text: &str, lang: Option<&str>) -> Vec<String> {
        let theme = &self.theme;
        let fence = |label: &str| mark_decoration_line((theme.code_block_border)(label));
        let indent = mark_no_select(
            theme
                .code_block_indent
                .as_deref()
                .unwrap_or("  ")
                .to_owned(),
        );
        let mut lines = vec![fence(&format!("```{}", lang.unwrap_or("")))];
        if let Some(highlight) = &theme.highlight_code {
            lines.extend(
                highlight(text, lang)
                    .into_iter()
                    .map(|line| format!("{indent}{line}")),
            );
        } else {
            lines.extend(
                text.split('\n')
                    .map(|line| format!("{indent}{}", (theme.code_block)(line))),
            );
        }
        lines.push(fence("```"));
        lines
    }
}
