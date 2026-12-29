//! Candidate diversity for explicit negative searches.

use super::tool::{Bm25Ranker, ToolRanker, ToolSearchDocument, ToolSearchMatch};
use kiana_ext_api::types::ToolInfo;
use std::collections::HashMap;

// Only diversify explicit negative queries. This does not interpret the tool's
// capabilities; it reserves space for distinct descriptions and contracts.
fn negative_query(query: &str) -> bool {
    let lower = query.to_lowercase();
    lower.contains(['不', '未', '没', '無', '无'])
        || lower
            .split(|ch: char| !ch.is_alphanumeric())
            .any(|word| matches!(word, "not" | "without" | "excluding" | "exclude"))
}

pub(super) fn diversify_negative_matches(
    query: &str,
    ranked: Vec<ToolSearchMatch>,
    documents: &[ToolSearchDocument],
    candidates: &[&ToolInfo],
    limit: usize,
) -> Vec<ToolSearchMatch> {
    if !negative_query(query) {
        return ranked.into_iter().take(limit).collect();
    }
    // create_tool_search_document starts with the original and spaced names.
    // The remaining text includes description, input schema and namespace. An
    // unrecognised prefix falls back to the entire document (no grouping).
    let keys: HashMap<&str, (&str, &ToolInfo)> = documents
        .iter()
        .zip(candidates)
        .map(|(document, candidate)| {
            let prefix = format!("{} {} ", document.name, document.name.replace('_', " "));
            (
                document.name.as_str(),
                (
                    document
                        .text
                        .strip_prefix(&prefix)
                        .unwrap_or(&document.text),
                    *candidate,
                ),
            )
        })
        .collect();
    let mut seen: HashMap<(&str, &str), Vec<&serde_json::Value>> = HashMap::new();
    let mut unique = Vec::new();
    let mut duplicates = Vec::new();
    for matched in ranked {
        if let Some((key, tool)) = keys.get(matched.name.as_str()) {
            let contracts = seen.entry((key, &tool.description)).or_default();
            if contracts.contains(&&tool.parameters) {
                duplicates.push(matched);
                continue;
            }
            contracts.push(&tool.parameters);
        }
        unique.push(matched);
    }
    unique.extend(duplicates);
    unique.truncate(limit);
    unique
}

pub(super) fn rank(
    query: &str,
    documents: &[ToolSearchDocument],
    candidates: &[&ToolInfo],
    limit: f64,
) -> (Vec<ToolSearchMatch>, Vec<ToolSearchMatch>) {
    let ranked = Bm25Ranker::new().rank(query, documents, documents.len() as f64);
    let matches =
        diversify_negative_matches(query, ranked.clone(), documents, candidates, limit as usize);
    (ranked, matches)
}
