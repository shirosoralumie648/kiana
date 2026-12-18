//! Match exact lines first, then rank edited regions by context and LCS similarity.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn reanchor_by_lines(
    old_range: &SymbolRange,
    old_slice: &[String],
    ctx_before: &[String],
    ctx_after: &[String],
    new_lines: &[String],
    new_content: &str,
    search_start: usize,
    search_end: usize,
    matched_symbol: Option<SymbolId>,
    old_rev: &FileRevision,
    new_rev: &FileRevision,
) -> ReanchorResult {
    let search_end = search_end.min(new_lines.len());
    if old_slice.is_empty() || search_start >= search_end {
        return ReanchorResult {
            status: ReanchorStatus::Deleted,
            new_range: None,
            candidates: Vec::new(),
            matched_symbol: None,
            old_file_revision: old_rev.clone(),
            new_file_revision: new_rev.clone(),
            source: RelationSource::StaticAnalysis,
            note: Some("target lines not found in updated content".to_owned()),
        };
    }

    let search = LineSearch {
        old_slice,
        ctx_before,
        ctx_after,
        new_lines,
        search_start,
        search_end,
    };
    let exact = search.exact_matches();
    let (winners, note) = if exact.is_empty() {
        if old_slice.len() < 2 {
            return ReanchorResult {
                status: ReanchorStatus::Deleted,
                new_range: None,
                candidates: Vec::new(),
                matched_symbol: None,
                old_file_revision: old_rev.clone(),
                new_file_revision: new_rev.clone(),
                source: RelationSource::StaticAnalysis,
                note: Some(
                    "anchored line was removed or rewritten beyond match threshold".to_owned(),
                ),
            };
        }

        let winners = search.fuzzy_matches();
        if winners.is_empty() {
            return ReanchorResult {
                status: ReanchorStatus::Deleted,
                new_range: None,
                candidates: Vec::new(),
                matched_symbol: None,
                old_file_revision: old_rev.clone(),
                new_file_revision: new_rev.clone(),
                source: RelationSource::StaticAnalysis,
                note: Some("no matching lines found above LCS similarity threshold".to_owned()),
            };
        }

        let note = if winners.len() == 1 {
            "matched via surrounding-context LCS fallback"
        } else {
            "ambiguous LCS candidates with equal similarity and context scores"
        };
        (winners, Some(note.to_owned()))
    } else {
        best_exact(exact, old_slice.len())
    };
    if winners.len() == 1 {
        let (start, len) = winners[0];
        let new_start = start as u32 + 1;
        let new_end = (start + len) as u32;
        let status = if new_start == old_range.start_line && new_end == old_range.end_line {
            ReanchorStatus::Exact
        } else {
            ReanchorStatus::Shifted
        };
        return ReanchorResult {
            status,
            new_range: Some(SymbolRange::from_lines(new_content, new_start, new_end)),
            candidates: Vec::new(),
            matched_symbol,
            old_file_revision: old_rev.clone(),
            new_file_revision: new_rev.clone(),
            source: RelationSource::StaticAnalysis,
            note,
        };
    }

    ReanchorResult {
        status: ReanchorStatus::Ambiguous,
        new_range: None,
        candidates: winners
            .into_iter()
            .map(|(start, len)| {
                SymbolRange::from_lines(new_content, start as u32 + 1, (start + len) as u32)
            })
            .collect(),
        matched_symbol: None,
        old_file_revision: old_rev.clone(),
        new_file_revision: new_rev.clone(),
        source: RelationSource::StaticAnalysis,
        note,
    }
}

#[derive(Clone, Copy)]
struct LineSearch<'a> {
    old_slice: &'a [String],
    ctx_before: &'a [String],
    ctx_after: &'a [String],
    new_lines: &'a [String],
    search_start: usize,
    search_end: usize,
}

impl LineSearch<'_> {
    fn exact_matches(self) -> Vec<(usize, u32)> {
        let Self {
            old_slice,
            ctx_before,
            ctx_after,
            new_lines,
            search_start,
            search_end,
        } = self;
        // 1. Exact slice matches (comparing trimmed lines to survive indentation-only reformatting,
        //    preferring exact untrimmed matches if both exist).
        let win_len = old_slice.len();
        let mut exact_matches: Vec<(usize, u32)> = Vec::new();
        if search_start + win_len <= search_end {
            for start in search_start..=(search_end - win_len) {
                let slice = &new_lines[start..start + win_len];
                let exact_raw = slice == old_slice;
                let exact_trimmed = exact_raw
                    || slice
                        .iter()
                        .zip(old_slice.iter())
                        .all(|(a, b)| a.trim() == b.trim());
                if exact_trimmed {
                    let ctx_score = context_similarity_bps(
                        ctx_before,
                        ctx_after,
                        new_lines,
                        start,
                        start + win_len,
                    );
                    let bonus = if exact_raw { 10 } else { 0 };
                    exact_matches.push((start, ctx_score + bonus));
                }
            }
        }

        exact_matches
    }
    fn fuzzy_matches(self) -> Vec<(usize, usize)> {
        let Self {
            old_slice,
            ctx_before,
            ctx_after,
            new_lines,
            search_start,
            search_end,
        } = self;
        let min_len = old_slice.len().saturating_sub(1).max(1);
        let max_len = (old_slice.len() + 1).min(search_end - search_start);
        let old_trimmed: Vec<String> = old_slice.iter().map(|s| s.trim().to_owned()).collect();

        let mut raw_candidates: Vec<(usize, usize, u32)> = Vec::new();
        for start in search_start..search_end {
            let mut best_for_start: Option<(usize, u32)> = None;
            for len in min_len..=max_len {
                if start + len > search_end {
                    break;
                }
                let cand_trimmed: Vec<String> = new_lines[start..start + len]
                    .iter()
                    .map(|s| s.trim().to_owned())
                    .collect();
                let sim = lcs_similarity_bps(&old_trimmed, &cand_trimmed);
                if sim < MULTILINE_LCS_THRESHOLD_BPS {
                    continue;
                }
                let has_substantive_overlap = old_trimmed
                    .iter()
                    .any(|line| !line.is_empty() && cand_trimmed.contains(line));
                if !has_substantive_overlap {
                    continue;
                }
                let ctx =
                    context_similarity_bps(ctx_before, ctx_after, new_lines, start, start + len);
                let total = sim * 2 + ctx;
                if best_for_start.is_none_or(|(_, prev)| total > prev) {
                    best_for_start = Some((len, total));
                }
            }
            if let Some((len, score)) = best_for_start {
                raw_candidates.push((start, len, score));
            }
        }
        // Suppress overlapping windows around the same region, keeping the peak score per region.
        raw_candidates.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        let mut distinct: Vec<(usize, usize, u32)> = Vec::new();
        for (start, len, score) in raw_candidates {
            let overlaps_selected = distinct.iter().any(|&(s, l, _)| {
                let lo = start.max(s);
                let hi = (start + len).min(s + l);
                hi > lo
            });
            if !overlaps_selected {
                distinct.push((start, len, score));
            }
        }

        let best_score = distinct.iter().map(|(_, _, s)| *s).max().unwrap_or(0);
        let winners: Vec<(usize, usize)> = distinct
            .into_iter()
            .filter(|(_, _, s)| *s == best_score)
            .map(|(start, len, _)| (start, len))
            .collect();

        winners
    }
}

fn best_exact(exact: Vec<(usize, u32)>, win_len: usize) -> (Vec<(usize, usize)>, Option<String>) {
    let best = exact.iter().map(|(_, score)| *score).max().unwrap_or(0);
    let winners: Vec<_> = exact
        .iter()
        .filter(|(_, score)| *score == best)
        .map(|(start, _)| (*start, win_len))
        .collect();
    let note = if exact.len() == 1 {
        None
    } else if winners.len() == 1 {
        Some("disambiguated duplicate match via surrounding context".to_owned())
    } else {
        Some("multiple identical line matches with indistinguishable context".to_owned())
    };
    (winners, note)
}
