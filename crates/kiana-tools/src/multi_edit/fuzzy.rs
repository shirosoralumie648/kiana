//! Whole-line fuzzy matching and replacement indentation.

use super::{CandidateMatch, EditStrategy, LineRange, content_lines, levenshtein_chars};
use crate::edit_diff::{normalize_for_fuzzy_match, normalize_to_lf};
use kiana_ext_api::tool_types::ReplaceEdit;

/// 模糊匹配的阈值（gemini-cli 的 `FUZZY_MATCH_THRESHOLD`）。
const FUZZY_MATCH_THRESHOLD: f64 = 0.1;
/// 空白差异的惩罚系数（gemini-cli 的 `WHITESPACE_PENALTY_FACTOR`）。
const FUZZY_WHITESPACE_PENALTY: f64 = 0.1;
/// 太短的 oldText 不做模糊匹配，避免误命中。
const FUZZY_MIN_CHARS: usize = 10;
/// 模糊搜索的复杂度上限（行数 × 文本长度²）。
const FUZZY_WORK_LIMIT: usize = 400_000_000;

pub(super) fn matches(content: &str, old_text: &str) -> Vec<CandidateMatch> {
    if old_text.chars().count() < FUZZY_MIN_CHARS {
        return Vec::new();
    }
    let lines = content_lines(content);
    let normalized_search: Vec<String> = old_text.lines().map(normalize_for_fuzzy_match).collect();
    let window_size = normalized_search.len();
    if window_size == 0 || window_size > lines.len() {
        return Vec::new();
    }
    let search_block = normalized_search.join("\n");
    if search_block.is_empty() {
        return Vec::new();
    }
    let search_char_len = search_block.chars().count();
    if lines
        .len()
        .saturating_mul(search_char_len.saturating_mul(search_char_len))
        > FUZZY_WORK_LIMIT
    {
        return Vec::new();
    }
    let normalized_lines: Vec<String> = lines
        .iter()
        .map(|line| normalize_for_fuzzy_match(&line.text))
        .collect();

    let mut candidates: Vec<(usize, f64)> = Vec::new();
    let stripped_search = non_whitespace(&search_block).collect::<String>();
    for (start, window) in normalized_lines.windows(window_size).enumerate() {
        let last = window_size - 1;
        // A fuzzy match replaces whole lines, so the boundary lines cannot contain
        // a prefix or suffix that was omitted from oldText.
        if !non_whitespace(&window[0]).eq(non_whitespace(&normalized_search[0]))
            || !non_whitespace(&window[last]).eq(non_whitespace(&normalized_search[last]))
        {
            continue;
        }
        let window_block = window.join("\n");
        let length_difference = window_block.chars().count().abs_diff(search_char_len);
        if search_char_len > 0
            && length_difference as f64 / search_char_len as f64
                > FUZZY_MATCH_THRESHOLD / FUZZY_WHITESPACE_PENALTY
        {
            continue;
        }
        let raw_distance = levenshtein_chars(&window_block, &search_block);
        let stripped_window = non_whitespace(&window_block).collect::<String>();
        let normalized_distance = levenshtein_chars(&stripped_window, &stripped_search);
        let weighted_distance = normalized_distance as f64
            + (raw_distance - normalized_distance) as f64 * FUZZY_WHITESPACE_PENALTY;
        let score = weighted_distance / search_char_len as f64;
        if score <= FUZZY_MATCH_THRESHOLD {
            candidates.push((start, score));
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    // 选取得分最高的非重叠窗口（重叠定义：起始行相距 < window_size）。
    candidates.sort_by(|left, right| {
        left.1
            .total_cmp(&right.1)
            .then_with(|| left.0.cmp(&right.0))
    });
    let mut selected: Vec<usize> = Vec::new();
    for (start, _) in candidates {
        if selected
            .iter()
            .all(|existing| existing.abs_diff(start) >= window_size)
        {
            selected.push(start);
        }
    }
    selected.sort_unstable();
    selected
        .into_iter()
        .map(|start| CandidateMatch {
            strategy: EditStrategy::Fuzzy,
            start: lines[start].start,
            end: lines[start + window_size - 1].end,
            line_range: LineRange::new(start as u64 + 1, (start + window_size) as u64),
        })
        .collect()
}

fn non_whitespace(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().filter(|character| !character.is_whitespace())
}

/// Shift the replacement as a block, preserving relative indentation and the target newline.
pub(super) fn align(target: &str, edit: &ReplaceEdit, new_text: &str) -> String {
    let old_text = normalize_to_lf(&edit.old_text);
    let common_indent = old_text
        .lines()
        .chain(new_text.lines())
        .filter(|line| !line.trim().is_empty())
        .map(leading_indent)
        .reduce(|common, indent| {
            let shared = common
                .bytes()
                .zip(indent.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            &common[..shared]
        })
        .unwrap_or_default();
    let first_indent = |text: &str| leading_indent(text.lines().next().unwrap_or_default()).len();
    let first_extra = first_indent(&old_text).saturating_sub(common_indent.len());
    let target_indent = leading_indent(target.lines().next().unwrap_or_default());
    let baseline = &target_indent[..target_indent.len().saturating_sub(first_extra)];
    let mut text = String::with_capacity(new_text.len());
    for line in new_text.split_inclusive('\n') {
        if line.trim().is_empty() {
            text.push_str(line);
        } else {
            text.push_str(baseline);
            text.push_str(&line[common_indent.len()..]);
        }
    }
    if target.ends_with('\n') && !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

fn leading_indent(line: &str) -> &str {
    let length = line
        .bytes()
        .take_while(|byte| matches!(byte, b' ' | b'\t'))
        .count();
    &line[..length]
}
