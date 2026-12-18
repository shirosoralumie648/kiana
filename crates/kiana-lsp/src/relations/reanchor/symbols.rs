//! Rank ambiguous symbol names and possible renames using bodies and surrounding context.

use super::*;

pub(super) fn best_named_candidates<'a>(
    name_matches: Vec<&'a FileSymbol>,
    old_sym: &FileSymbol,
    old_lines: &[String],
    new_lines: &[String],
    ctx_before: &[String],
    ctx_after: &[String],
) -> Vec<&'a FileSymbol> {
    let old_body = symbol_body_lines(old_lines, &old_sym.range);
    let scored: Vec<(&FileSymbol, u32)> = name_matches
        .into_iter()
        .map(|cand| {
            let cand_body = symbol_body_lines(new_lines, &cand.range);
            let body_sim = lcs_similarity_bps(&old_body, &cand_body);
            let start_idx = cand.range.start_line.saturating_sub(1) as usize;
            let end_idx = (cand.range.end_line as usize).min(new_lines.len());
            let ctx_sim =
                context_similarity_bps(ctx_before, ctx_after, new_lines, start_idx, end_idx);
            (cand, body_sim * 2 + ctx_sim)
        })
        .collect();
    let best_score = scored.iter().map(|(_, s)| *s).max().unwrap_or(0);
    let winners: Vec<&FileSymbol> = scored
        .into_iter()
        .filter(|(_, s)| *s == best_score)
        .map(|(sym, _)| sym)
        .collect();
    winners
}

pub(super) fn renamed_candidates<'a>(
    old_entry: &FileIndexEntry,
    new_entry: &'a FileIndexEntry,
    old_sym: &FileSymbol,
    old_lines: &[String],
    new_lines: &[String],
) -> Vec<&'a FileSymbol> {
    // 2. Symbol name disappeared — check whether it was renamed (same kind, unique high-similarity body)
    //    or truly deleted.
    let old_names: HashSet<&str> = old_entry
        .symbols
        .iter()
        .map(|s| s.qualified_name.as_str())
        .collect();
    let old_body = symbol_body_lines(old_lines, &old_sym.range);
    let old_has_substantive_body = old_body.iter().any(|line| !line.is_empty() && line != "}");

    if old_has_substantive_body {
        let mut rename_candidates: Vec<(&FileSymbol, u32)> = Vec::new();
        for cand in &new_entry.symbols {
            if cand.kind != old_sym.kind || old_names.contains(cand.qualified_name.as_str()) {
                continue;
            }
            let cand_body = symbol_body_lines(new_lines, &cand.range);
            let sim = lcs_similarity_bps(&old_body, &cand_body);
            if sim >= RENAMED_BODY_THRESHOLD_BPS {
                rename_candidates.push((cand, sim));
            }
        }
        if !rename_candidates.is_empty() {
            let best_sim = rename_candidates.iter().map(|(_, s)| *s).max().unwrap_or(0);
            let winners: Vec<&FileSymbol> = rename_candidates
                .into_iter()
                .filter(|(_, s)| *s == best_sim)
                .map(|(sym, _)| sym)
                .collect();
            return winners;
        }
    }
    Vec::new()
}
