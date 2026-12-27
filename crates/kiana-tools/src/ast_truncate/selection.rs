//! Reserve a bounded remainder marker and fold overflowing outlines by nesting level.

use std::ops::Range;

use tree_sitter::Node;

use super::*;

impl Source<'_> {
    pub(super) fn line_indent_at(&self, byte: usize) -> &str {
        let byte = byte.min(self.text.len());
        let start = self.row_starts[self.row(byte)];
        let prefix = &self.text[start..byte];
        let indent = prefix
            .bytes()
            .take_while(|byte| matches!(byte, b' ' | b'\t'))
            .count();
        &prefix[..indent]
    }

    pub(super) fn omission_marker(
        &self,
        selected: &mut Vec<(Range<usize>, Excerpt, bool)>,
        mut omitted_rows: usize,
        remaining: &mut Budget,
        indent: &str,
    ) -> (usize, Option<Excerpt>) {
        loop {
            let omission = self.syntax.omission(omitted_rows);
            let mut marker = Excerpt::default();
            if self
                .push_line(&mut marker, None, &[indent, omission.as_str()], remaining)
                .is_some()
            {
                return (omitted_rows, Some(marker));
            }
            let Some((span, excerpt, _)) = selected.pop() else {
                return (omitted_rows, None);
            };
            remaining.lines = remaining.lines.saturating_add(excerpt.lines);
            remaining.bytes = remaining
                .bytes
                .saturating_add(excerpt.text.len() + usize::from(excerpt.lines != 0));
            omitted_rows += self.touched_rows(span).len();
        }
    }

    pub(super) fn select_outline(&self, root: Node<'_>, budget: Budget) -> (Excerpt, usize) {
        let (normal, covered) = self.select(root, budget, 0);
        if normal.complete {
            return (normal, covered);
        }
        for expand in [true, false] {
            if let Some(complete) = self.compact_select(root, budget, expand, false) {
                return complete;
            }
        }
        self.compact_select(root, budget, false, true)
            .unwrap_or((normal, covered))
    }

    fn candidates<'t>(&self, parent: Node<'t>) -> Vec<(Node<'t>, Range<usize>, bool)> {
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
        candidates
    }

    fn compact_select(
        &self,
        root: Node<'_>,
        mut remaining: Budget,
        expand: bool,
        allow_omitted: bool,
    ) -> Option<(Excerpt, usize)> {
        let mut selected = Vec::new();
        let mut omitted_rows = 0usize;
        let mut omitted_indent = None;
        for (node, span, targeted) in self.candidates(root) {
            let excerpt = if targeted {
                self.render_node(node, &span, true, remaining, 0)
            } else {
                self.compact_node(node, &span, remaining, 0, expand)
            };
            if let Some(excerpt) = excerpt {
                remaining.consume_excerpt(&excerpt)?;
                selected.push((span, excerpt, targeted));
            } else if allow_omitted {
                let rows = self.touched_rows(span);
                if !rows.is_empty() {
                    omitted_rows += rows.len();
                    omitted_indent.get_or_insert(self.line_indent_at(node.start_byte()));
                }
            } else {
                return None;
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
        (result.lines > 0).then_some((result, covered_rows))
    }

    fn compact_node(
        &self,
        node: Node<'_>,
        span: &Range<usize>,
        budget: Budget,
        depth: usize,
        expand: bool,
    ) -> Option<Excerpt> {
        if expand
            && depth < MAX_BLOCK_DEPTH
            && self.container_target(node).is_some()
            && let Some(excerpt) = self.compact_container(node, span, budget, depth)
        {
            return Some(excerpt);
        }
        if let Some(body) = body_of(node)
            && let Some(parts) = self.body_parts(body, span)
        {
            let compact = self.compact_fold(&parts, budget);
            let rendered = compact.or_else(|| self.fold_body(parts, budget));
            if let Some(mut excerpt) = rendered {
                self.record_fold(node, span, &mut excerpt);
                self.record_nested_folds(node, &mut excerpt);
                return Some(excerpt);
            }
        }
        let mut available = budget;
        self.original(span.clone(), &mut available)
    }

    fn compact_container(
        &self,
        node: Node<'_>,
        span: &Range<usize>,
        budget: Budget,
        depth: usize,
    ) -> Option<Excerpt> {
        let body = body_of(node)?;
        let parts = self.body_parts(body, span)?;
        if parts.inline {
            return None;
        }
        let mut remaining = budget;
        let mut excerpt = self.original(parts.header.clone(), &mut remaining)?;
        let mut footer_budget = remaining;
        let footer = self.original(parts.footer.clone(), &mut footer_budget)?;
        remaining = footer_budget;
        let mut cursor = body.walk();
        let children: Vec<_> = body.named_children(&mut cursor).collect();
        let mut selected = Vec::new();
        for child in children {
            let child_span = self.span(child);
            let targeted = self.intersects_target(&child_span);
            if !targeted && !self.syntax.declaration(child) {
                continue;
            }
            let rendered = if targeted {
                self.render_node(child, &child_span, true, remaining, depth + 1)
            } else {
                self.compact_node(child, &child_span, remaining, depth + 1, true)
            };
            let child_excerpt = rendered?;
            remaining.consume_excerpt(&child_excerpt)?;
            selected.push((child_span, child_excerpt, targeted));
        }
        if selected.is_empty() {
            return None;
        }
        selected.sort_by_key(|(span, _, _)| span.start);
        for (_, child_excerpt, _) in selected {
            excerpt.append(child_excerpt);
        }
        excerpt.append(footer);
        Some(excerpt)
    }

    fn compact_fold(&self, parts: &BodyParts, mut budget: Budget) -> Option<Excerpt> {
        if parts.inline {
            return self.fold_body((*parts).clone(), budget);
        }
        let header = self.single_line(parts.header.clone())?;
        let footer = self.single_line(parts.footer.clone())?;
        let omitted = self.touched_rows(parts.inner.clone()).len();
        let comment = self.syntax.omission(omitted);
        let row = self.row(parts.header.start);
        let mut excerpt = Excerpt::default();
        if footer.is_empty() {
            self.push_line(
                &mut excerpt,
                Some(row),
                &[header, " ", comment.as_str()],
                &mut budget,
            )?;
        } else {
            self.push_line(
                &mut excerpt,
                Some(row),
                &[header, " ", comment.as_str(), " ", footer],
                &mut budget,
            )?;
        }
        Some(excerpt)
    }

    fn single_line(&self, span: Range<usize>) -> Option<&str> {
        let text = self.text.get(span)?;
        let text = text.strip_suffix('\n').unwrap_or(text);
        let text = text.strip_suffix('\r').unwrap_or(text);
        (!text.contains('\n') && !text.contains('\r')).then_some(text)
    }

    fn container_target<'t>(&self, node: Node<'t>) -> Option<Node<'t>> {
        let mut declaration = node;
        for _ in 0..MAX_BLOCK_DEPTH {
            if self.is_container(declaration.kind()) {
                return Some(declaration);
            }
            declaration = match declaration.kind() {
                "export_statement" => declaration
                    .child_by_field_name("declaration")
                    .or_else(|| declaration.child_by_field_name("value"))?,
                "decorated_definition" => declaration.child_by_field_name("definition")?,
                "ambient_declaration" => declaration.named_child(0)?,
                _ => return None,
            };
        }
        None
    }

    fn is_container(&self, kind: &str) -> bool {
        match self.syntax {
            Syntax::Rust => matches!(
                kind,
                "mod_item" | "impl_item" | "trait_item" | "foreign_mod_item"
            ),
            Syntax::Python => kind == "class_definition",
            Syntax::TypeScript | Syntax::Tsx | Syntax::JavaScript => matches!(
                kind,
                "class_declaration"
                    | "abstract_class_declaration"
                    | "interface_declaration"
                    | "internal_module"
            ),
        }
    }
}
