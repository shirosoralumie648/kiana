//! Fits fallback summary excerpts and activity lines to their display budgets.

use crate::compaction::structured_summary::StructuredSummary;
use crate::compaction::structured_summary::evidence::message_anchor;
use crate::compaction::utils::escape_boundary_tags;

use super::estimate_text_tokens;

fn truncate_line(text: &str, max_chars: usize) -> String {
    let mut chars = text.trim().chars();
    let mut out: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && out.pop().is_some() {
        out.push('…');
    }
    out
}

pub(super) fn fallback_line(text: &str, max_chars: usize) -> String {
    let line = truncate_line(&text.replace(['\n', '\r'], " "), max_chars);
    escape_boundary_tags(&line).into_owned()
}

pub(super) fn user_excerpt(
    text: &str,
    index: usize,
    timestamp: i64,
    limit: usize,
) -> Option<String> {
    let line = fallback_line(text, limit);
    (!line.is_empty()).then(|| format!("[{}] “{line}”", message_anchor(index, timestamp)))
}

/// Keep a complete template at tight budgets, prioritizing the first item per section.
pub(super) fn fit_summary(
    mut summary: StructuredSummary,
    carried: usize,
    max_tokens: u64,
) -> Option<String> {
    let full = summary.render();
    if estimate_text_tokens(&full) <= max_tokens {
        return Some(full);
    }
    summary.files.clear();
    let without_files = summary.render();
    if estimate_text_tokens(&without_files) <= max_tokens {
        return Some(without_files);
    }
    summary.completed.clear();
    summary.details = summary.details.into_iter().rev().skip(1).take(1).collect();
    for list in [&mut summary.active, &mut summary.blocked, &mut summary.next] {
        list.truncate(1);
    }
    let latest_objective = summary.open_objectives.get(carried..)?.last().cloned();
    summary.open_objectives.truncate(carried);
    let max_chars = usize::try_from(max_tokens.saturating_mul(4)).unwrap_or(usize::MAX);
    let essential = StructuredSummary {
        open_objectives: summary.open_objectives.clone(),
        media_handles: summary.media_handles.clone(),
        ..StructuredSummary::default()
    };
    let mut body_chars = max_chars.checked_sub(essential.render().chars().count())?;
    if let Some(item) = latest_objective {
        let empty_list_heading =
            usize::from(summary.open_objectives.is_empty()) * "## Open objectives\n".len();
        let open_overhead = empty_list_heading + "- \n".len();
        let (label, _) = item.split_once('“')?;
        let minimum_quote = label.chars().count() + 8;
        let item_budget = (body_chars / 3)
            .max(minimum_quote)
            .min(item.chars().count());
        body_chars = body_chars.checked_sub(open_overhead + item_budget)?;
        let item = if item_budget < item.chars().count() {
            format!("{}”", truncate_line(&item, item_budget - 1))
        } else {
            item
        };
        summary.open_objectives.push(item);
    }
    let fields = [&mut summary.objective]
        .into_iter()
        .chain(&mut summary.details)
        .chain(&mut summary.active)
        .chain(&mut summary.blocked)
        .chain(&mut summary.next);
    let max_line_chars = body_chars / 5;
    for field in fields {
        *field = truncate_line(field, max_line_chars);
    }
    let text = summary.render();
    (estimate_text_tokens(&text) <= max_tokens).then_some(text)
}
