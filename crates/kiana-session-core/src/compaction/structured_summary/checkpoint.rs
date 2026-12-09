//! Carries prior summary state and unresolved objectives into a structured checkpoint.

use std::collections::HashSet;

use crate::compaction::utils::escape_boundary_tags;

use super::{SNAPSHOT_LABEL, StructuredSummary, evidence, split_summary};

/// 将结构化更新作为完整状态；新摘要未提供目标时沿用旧目标。
/// 非结构化输出保留一段有界的历史，避免逐轮累积。
pub fn merge_prior_summaries(previous: &str, new: &str) -> String {
    let parsed_previous = parse_checkpoint(previous);
    let parsed_new = StructuredSummary::parse(new);
    let merged = if let Some(new) = parsed_new {
        merge_structured(parsed_previous.as_ref(), new).render()
    } else if let Some(mut previous) = parsed_previous {
        // Keep the parsed carry data authoritative even when the provider ignores the format.
        if !new.trim().is_empty() {
            previous.details.push(new.trim().replace(['\r', '\n'], " "));
        }
        previous.render()
    } else {
        let prior: String = split_summary(previous)
            .0
            .trim()
            .chars()
            .take(2_000)
            .collect();
        let text = [prior.as_str(), new.trim()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n---\n\n");
        annotate_snapshot(text)
    };
    escape_boundary_tags(&merged).into_owned()
}

fn merge_structured(
    previous: Option<&StructuredSummary>,
    mut new: StructuredSummary,
) -> StructuredSummary {
    if let Some(previous) = previous {
        if new.objective.is_empty() {
            new.objective.clone_from(&previous.objective);
        }
        new.media_handles
            .extend(previous.media_handles.iter().cloned());
    }
    carry_open_objectives(
        &mut new,
        previous.map_or(&[], |summary| &summary.open_objectives),
    );
    let mut seen = HashSet::new();
    for list in [&mut new.completed, &mut new.active, &mut new.blocked] {
        list.retain(|item| seen.insert(item.to_ascii_lowercase()));
    }
    for list in [
        &mut new.details,
        &mut new.open_objectives,
        &mut new.media_handles,
        &mut new.next,
        &mut new.files,
    ] {
        let mut seen = HashSet::new();
        list.retain(|item| seen.insert(item.clone()));
    }
    new
}

fn carry_open_objectives(summary: &mut StructuredSummary, previous: &[String]) {
    let resolved: HashSet<_> = summary
        .completed
        .iter()
        .map(|item| {
            let item = item
                .strip_prefix("Cancelled: ")
                .or_else(|| item.strip_prefix("Superseded: "))
                .unwrap_or(item);
            item.to_ascii_lowercase()
        })
        .collect();
    summary.open_objectives.extend_from_slice(previous);
    summary
        .open_objectives
        .retain(|item| !resolved.contains(&item.to_ascii_lowercase()));
}

/// Keep the historical state separate from split-turn context while retaining its newer carry data.
pub(crate) fn parse_checkpoint(text: &str) -> Option<StructuredSummary> {
    let (history, prefix) = split_summary(text);
    let mut checkpoint = StructuredSummary::parse(history);
    if let Some(prefix) = prefix.and_then(StructuredSummary::parse) {
        let checkpoint = checkpoint.get_or_insert_with(|| prose_checkpoint(history));
        let mut latest = merge_structured(Some(checkpoint), prefix);
        std::mem::swap(&mut checkpoint.open_objectives, &mut latest.open_objectives);
        std::mem::swap(&mut checkpoint.media_handles, &mut latest.media_handles);
    }
    let references = evidence::handles(text);
    if !references.is_empty() {
        let checkpoint = checkpoint.get_or_insert_with(|| prose_checkpoint(history));
        let mut known: HashSet<_> = checkpoint.media_handles.iter().cloned().collect();
        checkpoint.media_handles.extend(
            references
                .into_iter()
                .filter(|item| known.insert(item.clone())),
        );
    }
    checkpoint
}

fn prose_checkpoint(text: &str) -> StructuredSummary {
    let prose = text.strip_prefix(SNAPSHOT_LABEL).unwrap_or(text).trim();
    let details = if prose.is_empty() {
        Vec::new()
    } else {
        vec![prose.replace(['\r', '\n'], " ")]
    };
    StructuredSummary {
        details,
        ..StructuredSummary::default()
    }
}

fn annotate_snapshot(text: String) -> String {
    if text
        .lines()
        .next()
        .is_some_and(|line| line == SNAPSHOT_LABEL)
    {
        text
    } else {
        format!("{SNAPSHOT_LABEL}\n\n{text}")
    }
}

pub(crate) fn finalize_summary(
    previous: Option<&str>,
    text: &str,
    handles: impl IntoIterator<Item = String>,
) -> String {
    let merged = merge_prior_summaries(previous.unwrap_or_default(), text);
    let parsed = parse_checkpoint(&merged);
    let mut known: HashSet<_> = parsed
        .iter()
        .flat_map(|parsed| parsed.media_handles.iter().cloned())
        .collect();
    let missing: Vec<_> = handles
        .into_iter()
        .filter(|item| known.insert(item.clone()))
        .collect();
    if missing.is_empty()
        && parsed
            .as_ref()
            .is_none_or(|parsed| parsed.media_handles.is_empty())
    {
        return merged;
    }
    let mut parsed = parsed.unwrap_or_else(|| prose_checkpoint(&merged));
    parsed.media_handles.extend(missing);
    parsed.render()
}
