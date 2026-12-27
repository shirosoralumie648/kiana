//! Resilient line-drift re-anchoring using AST symbol identity and surrounding-context LCS.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use super::ast::extract_file_index;
use super::model::{
    AnalysisLevel, FileIndexEntry, FileRevision, FileSymbol, RelationSource, SymbolId, SymbolRange,
    normalize_rel_path,
};

const CONTEXT_WINDOW: usize = 3;
const RENAMED_BODY_THRESHOLD_BPS: u32 = 700;
const MULTILINE_LCS_THRESHOLD_BPS: u32 = 650;

/// Explicit re-anchoring outcome; never fabricates a match when deleted or ambiguous.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReanchorStatus {
    /// Target matched at the exact previous line span.
    Exact,
    /// Target shifted due to insertions or deletions while preserving its relative position.
    Shifted,
    /// Enclosing symbol was moved across siblings, reparented, or renamed with matching body.
    SymbolMoved,
    /// Anchored symbol or lines no longer exist in the updated file.
    Deleted,
    /// Multiple equally strong candidate locations exist; refusing to guess.
    Ambiguous,
}

/// Input describing a previously anchored range and its surrounding context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AnchorRequest {
    /// Workspace-relative file path (selects AST parser when supported).
    pub path: String,
    /// Original file content at the time the anchor was recorded.
    pub old_content: String,
    /// Previously anchored range within `old_content`.
    pub old_range: SymbolRange,
    /// Optional symbol name or qualified name bound to the anchor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol_name: Option<String>,
    /// Optional explicit context lines preceding `old_range` (extracted from `old_content` if empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_before: Vec<String>,
    /// Optional explicit context lines following `old_range` (extracted from `old_content` if empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_after: Vec<String>,
}

/// Result of attempting to re-anchor a [`SymbolRange`] against updated file content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ReanchorResult {
    /// 这次重新锚定的结果分类。
    pub status: ReanchorStatus,
    /// Re-anchored range when status is `Exact`, `Shifted`, or `SymbolMoved`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_range: Option<SymbolRange>,
    /// Tied candidate ranges when `status == ReanchorStatus::Ambiguous`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<SymbolRange>,
    /// Matched symbol identity when re-anchored via AST symbol identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_symbol: Option<SymbolId>,
    /// 锚点记录时旧文件的内容修订。
    pub old_file_revision: FileRevision,
    /// 重锚时新文件的内容修订。
    pub new_file_revision: FileRevision,
    /// 这条重锚结果的来源分类。
    pub source: RelationSource,
    /// 可选的补充说明；没有时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Re-anchors a previously captured [`SymbolRange`] onto updated file content.
///
/// Uses AST symbol identity (including rename/move detection) when available, falling back
/// to exact-match + surrounding-context LCS scoring, and explicitly reporting `Deleted` or
/// `Ambiguous` rather than fabricating a match.
pub fn reanchor_range(request: &AnchorRequest, new_content: &str) -> ReanchorResult {
    let path = normalize_rel_path(&request.path);
    let old_file_revision = FileRevision::from_content(&request.old_content, None, None);
    let new_file_revision = FileRevision::from_content(new_content, None, None);

    let old_lines = split_lines(&request.old_content);
    let new_lines = split_lines(new_content);

    // Fast path: unchanged file content.
    if old_file_revision.content_sha256 == new_file_revision.content_sha256 {
        let verified_range = SymbolRange::from_lines(
            new_content,
            request.old_range.start_line,
            request.old_range.end_line,
        );
        return ReanchorResult {
            status: ReanchorStatus::Exact,
            new_range: Some(verified_range),
            candidates: Vec::new(),
            matched_symbol: None,
            old_file_revision,
            new_file_revision,
            source: RelationSource::StaticAnalysis,
            note: Some("file content unchanged".to_owned()),
        };
    }

    let (old_slice, ctx_before, ctx_after) = extract_anchor_slices(
        &old_lines,
        &request.old_range,
        &request.context_before,
        &request.context_after,
    );

    // Stage A: AST symbol-identity matching for supported languages.
    let old_entry = extract_file_index(&path, &request.old_content, None, None);
    let new_entry = extract_file_index(&path, new_content, None, None);
    if old_entry.analysis_level == AnalysisLevel::Ast
        && new_entry.analysis_level == AnalysisLevel::Ast
        && let Some(ast_result) = try_reanchor_via_ast(
            request,
            &old_entry,
            &new_entry,
            &old_lines,
            &new_lines,
            new_content,
            &old_slice,
            &ctx_before,
            &ctx_after,
            &old_file_revision,
            &new_file_revision,
        )
    {
        return ast_result;
    }

    // Stage B: Surrounding-context + line-LCS fallback.
    reanchor_by_lines(
        &request.old_range,
        &old_slice,
        &ctx_before,
        &ctx_after,
        &new_lines,
        new_content,
        0,
        new_lines.len(),
        None,
        &old_file_revision,
        &new_file_revision,
    )
}

#[allow(clippy::too_many_arguments)]
fn try_reanchor_via_ast(
    request: &AnchorRequest,
    old_entry: &FileIndexEntry,
    new_entry: &FileIndexEntry,
    old_lines: &[String],
    new_lines: &[String],
    new_content: &str,
    old_slice: &[String],
    ctx_before: &[String],
    ctx_after: &[String],
    old_rev: &FileRevision,
    new_rev: &FileRevision,
) -> Option<ReanchorResult> {
    let old_sym = find_old_symbol(
        old_entry,
        &request.old_range,
        request.symbol_name.as_deref(),
    )?;
    let anchoring_whole_symbol = request.old_range.start_line == old_sym.range.start_line
        && request.old_range.end_line == old_sym.range.end_line;
    // 1. Look up symbol by qualified name (or requested name) in `new_entry`.
    let mut name_matches: Vec<&FileSymbol> = new_entry
        .symbols
        .iter()
        .filter(|sym| sym.qualified_name == old_sym.qualified_name && sym.kind == old_sym.kind)
        .collect();
    if name_matches.is_empty()
        && let Some(requested_name) = request.symbol_name.as_deref()
    {
        name_matches = new_entry
            .symbols
            .iter()
            .filter(|sym| sym.qualified_name == requested_name || sym.name == requested_name)
            .collect();
    }

    let renamed = name_matches.is_empty();
    let mut winners = if renamed {
        renamed_candidates(old_entry, new_entry, old_sym, old_lines, new_lines)
    } else if name_matches.len() > 1 {
        best_named_candidates(
            name_matches,
            old_sym,
            old_lines,
            new_lines,
            ctx_before,
            ctx_after,
        )
    } else {
        name_matches
    };
    if winners.len() == 1 {
        let new_sym = winners.remove(0);
        return Some(finalize_symbol_match(
            old_entry,
            new_entry,
            old_sym,
            new_sym,
            anchoring_whole_symbol,
            &request.old_range,
            old_slice,
            ctx_before,
            ctx_after,
            new_lines,
            new_content,
            old_rev,
            new_rev,
            renamed,
        ));
    }
    if !winners.is_empty() {
        let issue = if renamed {
            "multiple renamed symbol candidates match"
        } else {
            "ambiguous symbol match for"
        };
        return Some(ReanchorResult {
            status: ReanchorStatus::Ambiguous,
            new_range: None,
            candidates: winners.into_iter().map(|s| s.range.clone()).collect(),
            matched_symbol: None,
            old_file_revision: old_rev.clone(),
            new_file_revision: new_rev.clone(),
            source: RelationSource::StaticAnalysis,
            note: Some(format!("{issue} '{}'", old_sym.qualified_name)),
        });
    }
    // If the anchor explicitly named this symbol or spanned the entire symbol, and neither its
    // name nor its body exists in the updated file, report Deleted honestly.
    if request.symbol_name.is_some() || anchoring_whole_symbol {
        return Some(ReanchorResult {
            status: ReanchorStatus::Deleted,
            new_range: None,
            candidates: Vec::new(),
            matched_symbol: None,
            old_file_revision: old_rev.clone(),
            new_file_revision: new_rev.clone(),
            source: RelationSource::StaticAnalysis,
            note: Some(format!(
                "symbol '{}' no longer exists in updated file",
                old_sym.qualified_name
            )),
        });
    }

    None
}

mod symbols;
use symbols::{best_named_candidates, renamed_candidates};

#[allow(clippy::too_many_arguments)]
fn finalize_symbol_match(
    old_entry: &FileIndexEntry,
    new_entry: &FileIndexEntry,
    old_sym: &FileSymbol,
    new_sym: &FileSymbol,
    anchoring_whole_symbol: bool,
    old_range: &SymbolRange,
    old_slice: &[String],
    ctx_before: &[String],
    ctx_after: &[String],
    new_lines: &[String],
    new_content: &str,
    old_rev: &FileRevision,
    new_rev: &FileRevision,
    renamed: bool,
) -> ReanchorResult {
    let moved_relative =
        renamed || symbol_moved_relative_to_siblings(old_entry, old_sym, new_entry, new_sym);

    if anchoring_whole_symbol {
        let status = if moved_relative {
            ReanchorStatus::SymbolMoved
        } else if new_sym.range.start_line == old_range.start_line
            && new_sym.range.end_line == old_range.end_line
        {
            ReanchorStatus::Exact
        } else {
            ReanchorStatus::Shifted
        };
        let note = if renamed {
            Some(format!(
                "symbol renamed '{}' -> '{}'",
                old_sym.qualified_name, new_sym.qualified_name
            ))
        } else if moved_relative {
            Some(format!(
                "symbol '{}' moved across surrounding declarations",
                new_sym.qualified_name
            ))
        } else {
            None
        };
        return ReanchorResult {
            status,
            new_range: Some(new_sym.range.clone()),
            candidates: Vec::new(),
            matched_symbol: Some(new_sym.id.clone()),
            old_file_revision: old_rev.clone(),
            new_file_revision: new_rev.clone(),
            source: RelationSource::StaticAnalysis,
            note,
        };
    }

    // Anchor was a sub-range inside `old_sym`: re-anchor inside `new_sym`'s line window.
    let win_start = new_sym.range.start_line.saturating_sub(1) as usize;
    let win_end = (new_sym.range.end_line as usize).min(new_lines.len());
    let mut inner = reanchor_by_lines(
        old_range,
        old_slice,
        ctx_before,
        ctx_after,
        new_lines,
        new_content,
        win_start,
        win_end,
        Some(new_sym.id.clone()),
        old_rev,
        new_rev,
    );
    if moved_relative
        && matches!(
            inner.status,
            ReanchorStatus::Exact | ReanchorStatus::Shifted
        )
    {
        inner.status = ReanchorStatus::SymbolMoved;
        inner.note = Some(format!(
            "enclosing symbol moved/renamed to '{}'",
            new_sym.qualified_name
        ));
    }
    inner
}

fn find_old_symbol<'a>(
    entry: &'a FileIndexEntry,
    old_range: &SymbolRange,
    symbol_name: Option<&str>,
) -> Option<&'a FileSymbol> {
    if let Some(name) = symbol_name {
        if let Some(sym) = entry.symbols.iter().find(|s| {
            s.qualified_name == name
                && s.range
                    .overlaps_lines(old_range.start_line, old_range.end_line)
        }) {
            return Some(sym);
        }
        if let Some(sym) = entry.symbols.iter().find(|s| {
            s.name == name
                && s.range
                    .overlaps_lines(old_range.start_line, old_range.end_line)
        }) {
            return Some(sym);
        }
        let by_qname: Vec<&FileSymbol> = entry
            .symbols
            .iter()
            .filter(|s| s.qualified_name == name || s.name == name)
            .collect();
        if by_qname.len() == 1 {
            return Some(by_qname[0]);
        }
        return None;
    }

    // Without an explicit symbol name, pick the tightest enclosing AST symbol covering `old_range`.
    entry
        .symbols
        .iter()
        .filter(|s| {
            s.range.start_line <= old_range.start_line && s.range.end_line >= old_range.end_line
        })
        .min_by_key(|s| (s.range.line_span(), s.range.start_byte))
}

fn symbol_moved_relative_to_siblings(
    old_entry: &FileIndexEntry,
    old_sym: &FileSymbol,
    new_entry: &FileIndexEntry,
    new_sym: &FileSymbol,
) -> bool {
    let old_parent = old_sym.parent.as_ref().map(|p| p.qualified_name.as_str());
    let new_parent = new_sym.parent.as_ref().map(|p| p.qualified_name.as_str());
    if old_parent != new_parent {
        return true;
    }

    let new_positions: BTreeMap<&str, u32> = new_entry
        .symbols
        .iter()
        .filter(|s| {
            s.parent.as_ref().map(|p| p.qualified_name.as_str()) == new_parent
                && s.qualified_name != new_sym.qualified_name
        })
        .map(|s| (s.qualified_name.as_str(), s.range.start_line))
        .collect();

    for sibling in old_entry.symbols.iter().filter(|s| {
        s.parent.as_ref().map(|p| p.qualified_name.as_str()) == old_parent
            && s.qualified_name != old_sym.qualified_name
    }) {
        let Some(&new_sib_line) = new_positions.get(sibling.qualified_name.as_str()) else {
            continue;
        };
        let was_before = sibling.range.start_line < old_sym.range.start_line;
        let is_before = new_sib_line < new_sym.range.start_line;
        if was_before != is_before {
            return true;
        }
    }
    false
}

mod lines;
use lines::reanchor_by_lines;

fn extract_anchor_slices(
    old_lines: &[String],
    old_range: &SymbolRange,
    explicit_before: &[String],
    explicit_after: &[String],
) -> (Vec<String>, Vec<String>, Vec<String>) {
    if old_lines.is_empty() {
        return (
            Vec::new(),
            explicit_before.to_vec(),
            explicit_after.to_vec(),
        );
    }
    let start_idx = old_range
        .start_line
        .saturating_sub(1)
        .min(old_lines.len() as u32) as usize;
    let end_idx = (old_range.end_line as usize)
        .max(start_idx)
        .min(old_lines.len());
    let target = old_lines[start_idx..end_idx].to_vec();

    let before = if !explicit_before.is_empty() {
        explicit_before.to_vec()
    } else {
        let ctx_start = start_idx.saturating_sub(CONTEXT_WINDOW);
        old_lines[ctx_start..start_idx].to_vec()
    };

    let after = if !explicit_after.is_empty() {
        explicit_after.to_vec()
    } else {
        let ctx_end = (end_idx + CONTEXT_WINDOW).min(old_lines.len());
        old_lines[end_idx..ctx_end].to_vec()
    };

    (target, before, after)
}

fn symbol_body_lines(lines: &[String], range: &SymbolRange) -> Vec<String> {
    if lines.is_empty() {
        return Vec::new();
    }
    let start_idx = range.start_line.saturating_sub(1) as usize;
    let end_idx = (range.end_line as usize).min(lines.len());
    if start_idx >= end_idx {
        return Vec::new();
    }
    let slice = &lines[start_idx..end_idx];
    if slice.len() > 1 {
        // Skip the declaration signature line so renames don't penalize body comparison.
        slice[1..]
            .iter()
            .map(|line| line.trim().to_owned())
            .filter(|line| !line.is_empty())
            .collect()
    } else {
        // Single-line symbol: take body portion after `{`, `:`, or `=>`.
        let first = slice[0].as_str();
        let body = first
            .split_once('{')
            .map(|(_, rest)| rest)
            .or_else(|| first.split_once("=>").map(|(_, rest)| rest))
            .or_else(|| first.split_once(':').map(|(_, rest)| rest))
            .unwrap_or("")
            .trim();
        if body.is_empty() {
            Vec::new()
        } else {
            vec![body.to_owned()]
        }
    }
}

fn context_similarity_bps(
    ctx_before: &[String],
    ctx_after: &[String],
    new_lines: &[String],
    cand_start: usize,
    cand_end: usize,
) -> u32 {
    let before_start = cand_start.saturating_sub(ctx_before.len());
    let actual_before: Vec<String> = new_lines[before_start..cand_start]
        .iter()
        .map(|s| s.trim().to_owned())
        .collect();
    let expected_before: Vec<String> = ctx_before.iter().map(|s| s.trim().to_owned()).collect();

    let after_end = (cand_end + ctx_after.len()).min(new_lines.len());
    let actual_after: Vec<String> = new_lines[cand_end..after_end]
        .iter()
        .map(|s| s.trim().to_owned())
        .collect();
    let expected_after: Vec<String> = ctx_after.iter().map(|s| s.trim().to_owned()).collect();

    let before_score = if expected_before.is_empty() {
        0
    } else {
        lcs_similarity_bps(&expected_before, &actual_before)
    };
    let after_score = if expected_after.is_empty() {
        0
    } else {
        lcs_similarity_bps(&expected_after, &actual_after)
    };
    before_score + after_score
}

/// Computes deterministic LCS line similarity in basis points (`0..=1000`).
pub(crate) fn lcs_similarity_bps(a: &[String], b: &[String]) -> u32 {
    if a.is_empty() && b.is_empty() {
        return 1000;
    }
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let lcs = lcs_len(a, b);
    let denom = a.len() + b.len();
    ((2 * lcs * 1000) / denom) as u32
}

fn lcs_len(a: &[String], b: &[String]) -> usize {
    let m = b.len();
    let mut prev = vec![0usize; m + 1];
    let mut curr = vec![0usize; m + 1];
    for x in a {
        for (j, y) in b.iter().enumerate() {
            curr[j + 1] = if x == y {
                prev[j] + 1
            } else {
                prev[j + 1].max(curr[j])
            };
        }
        std::mem::swap(&mut prev, &mut curr);
        curr.fill(0);
    }
    prev[m]
}

fn split_lines(content: &str) -> Vec<String> {
    content
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect()
}
