//! Bounded source excerpts that preserve declarations and match complete AST blocks.

use std::ops::Range;
use std::path::Path;
use std::time::Duration;

use tree_sitter::Node;

mod selection;
mod syntax;

use syntax::{Syntax, body_of};

pub(crate) const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;
const MAX_BLOCK_DEPTH: usize = 12;
// In unoptimized MSVC builds, parsing a 350 KiB Rust file can take more
// than 500 ms. Keep production latency bounded and leave enough time for
// debug builds to exercise the same AST and read-authorization path.
const PARSE_TIME_LIMIT: Duration = if cfg!(debug_assertions) {
    Duration::from_secs(3)
} else {
    Duration::from_millis(500)
};

#[derive(Debug)]
pub(crate) struct AstTruncation {
    pub(crate) content: String,
    /// Original, zero-based, half-open line ranges copied in full.
    pub(crate) complete_lines: Vec<Range<usize>>,
    pub(crate) folded: Vec<FoldedRange>,
}

#[derive(Debug)]
pub(crate) struct FoldedRange {
    pub(crate) context: String,
    pub(crate) lines: Range<usize>,
}

pub(crate) fn supports_path(path: &Path) -> bool {
    Syntax::for_path(path).is_some()
}

/// Returns `None` for sources whose structure cannot provide a bounded preview.
///
/// `target_lines` is zero-based and half-open. An empty range requests an outline.
pub(crate) fn truncate_source(
    path: &Path,
    source: &str,
    target_lines: Range<usize>,
    max_lines: usize,
    max_bytes: usize,
    line_numbers: bool,
) -> Option<AstTruncation> {
    truncate_source_with_time_limit(
        path,
        source,
        target_lines,
        max_lines,
        max_bytes,
        line_numbers,
        Some(PARSE_TIME_LIMIT),
    )
}

fn truncate_source_with_time_limit(
    path: &Path,
    source: &str,
    target_lines: Range<usize>,
    max_lines: usize,
    max_bytes: usize,
    line_numbers: bool,
    parse_time_limit: Option<Duration>,
) -> Option<AstTruncation> {
    if source.len() > MAX_SOURCE_BYTES || max_lines == 0 || max_bytes == 0 {
        return None;
    }
    let syntax = Syntax::for_path(path)?;
    let tree = syntax.parse(source, parse_time_limit)?;
    let source = Source {
        text: source,
        row_starts: std::iter::once(0)
            .chain(source.match_indices('\n').map(|(index, _)| index + 1))
            .collect(),
        syntax,
        target: target_lines,
        line_numbers,
    };
    let budget = Budget {
        lines: max_lines,
        // Excerpts charge one newline per line, including the final line.
        bytes: max_bytes.saturating_add(1),
    };
    let (excerpt, _) = source.select_outline(tree.root_node(), budget);
    (excerpt.lines > 0).then_some(AstTruncation {
        content: excerpt.text,
        complete_lines: excerpt.complete_lines,
        folded: excerpt.folded,
    })
}

#[derive(Clone, Copy)]
struct Budget {
    lines: usize,
    bytes: usize,
}

impl Budget {
    fn consume(&mut self, lines: usize, bytes: usize) -> Option<()> {
        *self = Self {
            lines: self.lines.checked_sub(lines)?,
            bytes: self.bytes.checked_sub(bytes)?,
        };
        Some(())
    }

    fn consume_excerpt(&mut self, excerpt: &Excerpt) -> Option<()> {
        self.consume(
            excerpt.lines,
            excerpt.text.len() + usize::from(excerpt.lines != 0),
        )
    }
}

#[derive(Default)]
struct Excerpt {
    text: String,
    lines: usize,
    complete: bool,
    complete_lines: Vec<Range<usize>>,
    folded: Vec<FoldedRange>,
}

impl Excerpt {
    fn start_line(&mut self) {
        if self.lines > 0 {
            self.text.push('\n');
        }
        self.lines += 1;
    }

    fn add_complete(&mut self, range: Range<usize>) {
        if let Some(last) = self.complete_lines.last_mut()
            && last.end >= range.start
        {
            last.end = last.end.max(range.end);
        } else {
            self.complete_lines.push(range);
        }
    }

    fn append(&mut self, next: Self) {
        if next.lines == 0 {
            return;
        }
        if self.lines > 0 {
            self.text.push('\n');
        }
        self.lines += next.lines;
        self.text.push_str(&next.text);
        self.folded.extend(next.folded);
        for range in next.complete_lines {
            self.add_complete(range);
        }
    }
}

struct Source<'a> {
    text: &'a str,
    row_starts: Vec<usize>,
    syntax: Syntax,
    target: Range<usize>,
    line_numbers: bool,
}

impl Source<'_> {
    fn row(&self, byte: usize) -> usize {
        self.row_starts.partition_point(|&start| start <= byte) - 1
    }

    fn row_end(&self, row: usize) -> usize {
        self.row_starts
            .get(row + 1)
            .map_or(self.text.len(), |next| next - 1)
    }

    fn span(&self, node: Node<'_>) -> Range<usize> {
        let range = node.byte_range();
        let line_start = self.row_starts[self.row(range.start)];
        let line_end = self.row_end(self.row(range.end));
        let start = if self.text[line_start..range.start].trim_start().is_empty() {
            line_start
        } else {
            range.start
        };
        let end = if self.text[range.end..line_end].trim_start().is_empty() {
            line_end
        } else {
            range.end
        };
        start..end
    }

    fn intersects_target(&self, span: &Range<usize>) -> bool {
        !self.target.is_empty()
            && self.row(span.start) < self.target.end
            && self.row(span.end.saturating_sub(1)) >= self.target.start
    }

    fn select(&self, parent: Node<'_>, mut remaining: Budget, depth: usize) -> (Excerpt, usize) {
        let mut cursor = parent.walk();
        let mut candidates: Vec<_> = parent
            .named_children(&mut cursor)
            .filter_map(|node| {
                let span = self.span(node);
                let targeted = self.intersects_target(&span);
                (targeted || self.syntax.declaration(node)).then_some((node, span, targeted))
            })
            .collect();
        candidates.sort_by_key(|(_, span, targeted)| {
            (
                !targeted,
                if *targeted {
                    self.row(span.start).saturating_sub(self.target.start)
                } else {
                    span.start
                },
            )
        });
        let mut selected = Vec::new();
        let mut omitted_rows = 0usize;
        let mut omitted_indent = None;
        for (node, span, targeted) in candidates {
            if let Some(excerpt) = self.render_node(node, &span, targeted, remaining, depth) {
                remaining
                    .consume_excerpt(&excerpt)
                    .expect("excerpt fits its rendering budget");
                selected.push((span, excerpt, targeted));
            } else {
                let rows = self.touched_rows(span);
                if !rows.is_empty() {
                    omitted_rows += rows.len();
                    omitted_indent.get_or_insert(self.line_indent_at(node.start_byte()));
                }
            }
        }

        let marker = if omitted_rows > 0 {
            let (rows, marker) = self.omission_marker(
                &mut selected,
                omitted_rows,
                &mut remaining,
                omitted_indent.unwrap_or(""),
            );
            omitted_rows = rows;
            marker
        } else {
            None
        };

        selected.sort_by_key(|(span, _, _)| span.start);
        let mut result = Excerpt::default();
        let mut covered_rows = 0;
        let mut end = 0;
        for (span, excerpt, _) in selected {
            let rows = self.touched_rows(span);
            covered_rows += rows.end.saturating_sub(end.max(rows.start));
            end = end.max(rows.end);
            result.append(excerpt);
        }
        if let Some(marker) = marker {
            result.append(marker);
            covered_rows += omitted_rows;
        }
        result.complete = omitted_rows == 0;
        (result, covered_rows)
    }

    fn render_node(
        &self,
        node: Node<'_>,
        span: &Range<usize>,
        targeted: bool,
        budget: Budget,
        depth: usize,
    ) -> Option<Excerpt> {
        let original = || {
            let mut available = budget;
            self.original(span.clone(), &mut available)
        };
        if targeted && let Some(excerpt) = original() {
            return Some(excerpt);
        }
        if let Some(body) = body_of(node)
            && let Some(parts) = self.body_parts(body, span)
        {
            if targeted
                && depth < MAX_BLOCK_DEPTH
                && let Some(mut excerpt) = self.focused_body(body, &parts, budget, depth)
            {
                self.record_fold(node, span, &mut excerpt);
                self.record_nested_folds(node, &mut excerpt);
                return Some(excerpt);
            }
            if let Some(mut excerpt) = self.fold_body(parts, budget) {
                self.record_fold(node, span, &mut excerpt);
                self.record_nested_folds(node, &mut excerpt);
                return Some(excerpt);
            }
        }
        original()
    }

    fn record_fold(&self, node: Node<'_>, span: &Range<usize>, excerpt: &mut Excerpt) {
        if self.syntax != Syntax::Rust
            || !matches!(node.kind(), "function_item")
            || node.has_error()
        {
            return;
        }
        let lines = self.touched_rows(span.clone());
        if lines.is_empty()
            || excerpt
                .complete_lines
                .iter()
                .any(|visible| visible.start <= lines.start && visible.end >= lines.end)
        {
            return;
        }
        let mut current = Some(node);
        let mut items = Vec::new();
        while let Some(part) = current {
            if items.len() == 6 {
                break;
            }
            let field = match part.kind() {
                "function_item" | "mod_item" | "trait_item" => "name",
                "impl_item" => "type",
                _ => {
                    current = part.parent();
                    continue;
                }
            };
            if let Some(value) = part
                .child_by_field_name(field)
                .and_then(|name| self.text.get(name.byte_range()))
                .filter(|name| name.len() <= 48 && !name.chars().any(char::is_control))
            {
                items.push(value);
            }
            current = part.parent();
        }
        if !items.is_empty() && node.kind() == "function_item" {
            items.reverse();
            excerpt.folded.push(FoldedRange {
                context: items.join("::"),
                lines,
            });
        }
    }

    fn record_nested_folds(&self, node: Node<'_>, excerpt: &mut Excerpt) {
        if self.syntax != Syntax::Rust
            || !matches!(node.kind(), "mod_item" | "impl_item" | "trait_item")
        {
            return;
        }
        if let Some(body) = body_of(node) {
            let mut cursor = body.walk();
            for method in body
                .named_children(&mut cursor)
                .filter(|child| child.kind() == "function_item")
                .take(8)
            {
                self.record_fold(method, &self.span(method), excerpt);
            }
        }
    }

    fn body_parts(&self, body: Node<'_>, outer: &Range<usize>) -> Option<BodyParts> {
        let span = body.byte_range();
        let delimiters = self.text.as_bytes().get(span.start..span.end)?;
        let braced = matches!(
            (delimiters.first(), delimiters.last()),
            (Some(b'{'), Some(b'}')) | (Some(b'('), Some(b')'))
        ) && self.syntax != Syntax::Python;
        let start = span.start + usize::from(braced);
        let end = span.end - usize::from(braced);
        if self.text.get(start..end)?.trim().is_empty() {
            return None;
        }
        let first = self.row(start);
        let last = self.row(end);
        let header_end =
            if braced || self.syntax != Syntax::Python || first == self.row(outer.start) {
                start
            } else {
                self.row_starts[first]
            };
        let footer_start = self.row_starts[last];
        let footer_start = if self.text[footer_start..end].trim_start().is_empty() {
            footer_start
        } else {
            end
        };
        let footer = if self.text[end..outer.end].trim_start().is_empty() {
            outer.end..outer.end
        } else if first == last {
            end..outer.end
        } else {
            footer_start..outer.end
        };
        let indentation = self.row_starts[first]..span.start;
        let indent = if self.syntax == Syntax::Python
            && first != self.row(outer.start)
            && self.text[indentation.clone()].trim_start().is_empty()
        {
            indentation
        } else {
            0..0
        };
        Some(BodyParts {
            header: outer.start..header_end,
            inner: start..end,
            footer,
            indent,
            inline: self.row(header_end.saturating_sub(1)) == first && first == last,
        })
    }

    fn focused_body(
        &self,
        body: Node<'_>,
        parts: &BodyParts,
        mut budget: Budget,
        depth: usize,
    ) -> Option<Excerpt> {
        if parts.inline {
            return None;
        }
        let mut excerpt = self.original(parts.header.clone(), &mut budget)?;
        let footer = self.original(parts.footer.clone(), &mut budget)?;
        let mut marker_budget = budget;
        let hidden_rows = self.touched_rows(parts.inner.clone()).len();
        let mut marker = Excerpt::default();
        self.push_line(
            &mut marker,
            None,
            &[
                &self.text[parts.indent.clone()],
                &self.syntax.omission(hidden_rows),
            ],
            &mut marker_budget,
        )?;
        let (selected, covered_rows) = self.select(body, marker_budget, depth + 1);
        if selected.lines == 0 {
            return None;
        }
        budget.consume_excerpt(&selected)?;
        excerpt.append(selected);
        if hidden_rows > covered_rows {
            let mut marker = Excerpt::default();
            self.push_line(
                &mut marker,
                None,
                &[
                    &self.text[parts.indent.clone()],
                    &self.syntax.omission(hidden_rows - covered_rows),
                ],
                &mut budget,
            )?;
            excerpt.append(marker);
        }
        excerpt.append(footer);
        Some(excerpt)
    }

    fn fold_body(&self, parts: BodyParts, mut budget: Budget) -> Option<Excerpt> {
        let omitted = self.touched_rows(parts.inner).len();
        let comment = self.syntax.omission(omitted);
        if !parts.inline {
            let mut excerpt = self.original(parts.header, &mut budget)?;
            self.push_line(
                &mut excerpt,
                None,
                &[&self.text[parts.indent], &comment],
                &mut budget,
            )?;
            excerpt.append(self.original(parts.footer, &mut budget)?);
            return Some(excerpt);
        }
        let row = self.row(parts.header.end.saturating_sub(1));
        let line_start = self.row_starts[row].max(parts.header.start);
        let mut excerpt = self.original(parts.header.start..line_start, &mut budget)?;
        let line_end = self.row_end(row).min(parts.footer.end);
        let footer = parts.footer.start..line_end.max(parts.footer.start);
        self.push_line(
            &mut excerpt,
            Some(row),
            &[
                &self.text[line_start..parts.header.end],
                " ",
                &comment,
                " ",
                &self.text[footer],
            ],
            &mut budget,
        )?;
        if line_end < parts.footer.end {
            excerpt.append(self.original(line_end + 1..parts.footer.end, &mut budget)?);
        }
        Some(excerpt)
    }

    fn touched_rows(&self, span: Range<usize>) -> Range<usize> {
        let text = &self.text[span.clone()];
        let leading_trimmed = text.trim_start();
        let inside = leading_trimmed.trim_end();
        if inside.is_empty() {
            return 0..0;
        }
        let start = span.start + text.len() - leading_trimmed.len();
        self.row(start)..self.row(start + inside.len() - 1) + 1
    }

    fn original(&self, span: Range<usize>, budget: &mut Budget) -> Option<Excerpt> {
        let mut excerpt = Excerpt::default();
        if span.is_empty() {
            return Some(excerpt);
        }
        let bytes = self.text.get(span.clone())?;
        if bytes.len() > budget.bytes {
            return None;
        }
        let first_row = self.row(span.start);
        let mut start = span.start;
        for (offset, line) in bytes.split_terminator('\n').enumerate() {
            let row = first_row + offset;
            let end = start + line.len();
            if start == self.row_starts[row] && end == self.row_end(row) {
                excerpt.add_complete(row..row + 1);
            }
            let line = if self.line_numbers {
                line.strip_suffix('\r').unwrap_or(line)
            } else {
                line
            };
            self.push_line(&mut excerpt, Some(row), &[line], budget)?;
            start = end + 1;
        }
        Some(excerpt)
    }

    fn push_line(
        &self,
        excerpt: &mut Excerpt,
        row: Option<usize>,
        parts: &[&str],
        budget: &mut Budget,
    ) -> Option<()> {
        let number = row
            .filter(|_| self.line_numbers)
            .map(|row| format!("{}\t", row + 1));
        let prefix = number.as_deref().unwrap_or_default();
        budget.consume(
            1,
            prefix.len() + parts.iter().map(|part| part.len()).sum::<usize>() + 1,
        )?;
        excerpt.start_line();
        excerpt.text.push_str(prefix);
        for part in parts {
            excerpt.text.push_str(part);
        }
        Some(())
    }
}

#[derive(Clone)]
struct BodyParts {
    header: Range<usize>,
    inner: Range<usize>,
    footer: Range<usize>,
    indent: Range<usize>,
    inline: bool,
}

#[cfg(test)]
mod tests;
