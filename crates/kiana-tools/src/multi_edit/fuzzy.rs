//! Whole-line fuzzy matching and replacement indentation.

use super::{CandidateMatch, EditStrategy, LineRange, content_lines, levenshtein_chars};
use crate::edit_diff::{normalize_for_fuzzy_match, normalize_to_lf};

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
        // Only indentation and trailing whitespace are safe to disregard. Internal
        // whitespace may be data, for example inside a string literal.
        if window
            .iter()
            .zip(&normalized_search)
            .any(|(actual, expected)| actual.trim() != expected.trim())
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IndentUnit {
    Tabs,
    Spaces(usize),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct IndentError;

pub(super) fn align_preserving_punctuation(
    target: &str,
    content: &str,
    old_text: &str,
    new_text: &str,
) -> Result<String, IndentError> {
    let preserved = preserve_original_punctuation(old_text, target, new_text)?;
    align(target, content, old_text, &preserved)
}

/// 把替换文本按文件实际的缩进单位换算到目标块所在层级。
///
/// 文件缩进单位（Tab / 空格宽度）或 oldText/newText 的缩进单位无法确定、
/// 混用缩进风格、或某行缩进无法整除时返回 `Err`，调用方不写盘并给出最近原文。
pub(super) fn align(
    target: &str,
    content: &str,
    old_text: &str,
    new_text: &str,
) -> Result<String, IndentError> {
    let old_text = normalize_to_lf(old_text);
    let new_text = normalize_to_lf(new_text);
    let file_unit = detect_indent_unit(content)?;
    let old_unit = detect_indent_unit(&old_text)?;
    let new_unit = detect_indent_unit(&new_text)?;
    // oldText 的缩进和文件逐行相同，说明模型是照着文件写的，newText 也按文件的缩进理解。
    let copied = target.lines().count() == old_text.lines().count()
        && target.lines().zip(old_text.lines()).all(|(file, old)| {
            old.trim().is_empty() || leading_indent(file) == leading_indent(old)
        });
    let in_file_unit = |text: &str| {
        indented_lines(text).all(|line| indent_level(leading_indent(line), file_unit).is_some())
    };
    let (old_unit, new_unit) = if copied && in_file_unit(&new_text) {
        (file_unit, file_unit)
    } else {
        share_unit(&old_text, old_unit, &new_text, new_unit)
    };
    let target_prefix = leading_indent(target.lines().next().unwrap_or_default());
    let target_first_level = indent_level(target_prefix, file_unit).ok_or(IndentError)?;
    let old_first_prefix = leading_indent(old_text.lines().next().unwrap_or_default());
    let old_first_level = indent_level(old_first_prefix, old_unit).ok_or(IndentError)?;

    let mut text = String::with_capacity(new_text.len());
    for line in new_text.split_inclusive('\n') {
        if line.trim().is_empty() {
            text.push_str(line);
            continue;
        }
        let prefix = leading_indent(line);
        let level = indent_level(prefix, new_unit).ok_or(IndentError)?;
        let delta = level as isize - old_first_level as isize;
        let target_level = (target_first_level as isize + delta).max(0) as usize;
        let rendered = indent_prefix(file_unit, target_level).ok_or(IndentError)?;
        text.push_str(&rendered);
        text.push_str(&line[prefix.len()..]);
    }
    if target.ends_with('\n') && !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

fn indented_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .filter(|line| !line.trim().is_empty() && !leading_indent(line).is_empty())
}

/// 只有一种缩进深度的片段看不出一级是几格：8 格可能是一级，也可能是四格缩进的两级。
/// 这时跟着另一段走，否则换掉整块时会悄悄少缩进一级。
fn share_unit(
    old_text: &str,
    old_unit: Option<IndentUnit>,
    new_text: &str,
    new_unit: Option<IndentUnit>,
) -> (Option<IndentUnit>, Option<IndentUnit>) {
    let (Some(IndentUnit::Spaces(old)), Some(IndentUnit::Spaces(new))) = (old_unit, new_unit)
    else {
        return (old_unit, new_unit);
    };
    let one_depth = |text: &str| {
        let mut depths = indented_lines(text).map(|line| leading_indent(line).len());
        let first = depths.next();
        depths.all(|depth| Some(depth) == first)
    };
    let shared = gcd(old, new);
    let unsure = match (one_depth(old_text), one_depth(new_text)) {
        (true, true) => shared > 1,
        (true, false) => shared == new,
        (false, true) => shared == old,
        (false, false) => false,
    };
    if unsure {
        let unit = Some(IndentUnit::Spaces(shared));
        (unit, unit)
    } else {
        (old_unit, new_unit)
    }
}

fn detect_indent_unit(text: &str) -> Result<Option<IndentUnit>, IndentError> {
    let mut saw_tabs = false;
    let mut saw_spaces = false;
    let mut widths = Vec::new();
    for line in text.split('\n') {
        if line.trim().is_empty() {
            continue;
        }
        let prefix = leading_indent(line);
        if prefix.is_empty() {
            continue;
        }
        let tabs = prefix.bytes().filter(|byte| *byte == b'\t').count();
        let spaces = prefix.len() - tabs;
        if tabs > 0 && spaces > 0 {
            return Err(IndentError);
        }
        if tabs > 0 {
            saw_tabs = true;
        } else {
            saw_spaces = true;
            widths.push(spaces);
        }
    }
    if saw_tabs && saw_spaces {
        return Err(IndentError);
    }
    if saw_tabs {
        return Ok(Some(IndentUnit::Tabs));
    }
    if !saw_spaces {
        return Ok(None);
    }
    let width = widths.into_iter().fold(0usize, gcd);
    if width <= 1 {
        return Err(IndentError);
    }
    Ok(Some(IndentUnit::Spaces(width)))
}

fn indent_level(prefix: &str, unit: Option<IndentUnit>) -> Option<usize> {
    if prefix.is_empty() {
        return Some(0);
    }
    match unit? {
        IndentUnit::Tabs => prefix
            .bytes()
            .all(|byte| byte == b'\t')
            .then_some(prefix.len()),
        IndentUnit::Spaces(width) => (width > 0
            && prefix.bytes().all(|byte| byte == b' ')
            && prefix.len().is_multiple_of(width))
        .then_some(prefix.len() / width),
    }
}

fn indent_prefix(unit: Option<IndentUnit>, level: usize) -> Option<String> {
    if level == 0 {
        return Some(String::new());
    }
    match unit? {
        IndentUnit::Tabs => Some("\t".repeat(level)),
        IndentUnit::Spaces(width) => Some(" ".repeat(level * width)),
    }
}

fn gcd(mut left: usize, mut right: usize) -> usize {
    while right != 0 {
        let remainder = left % right;
        left = right;
        right = remainder;
    }
    left
}

/// 保留原文里没有被要求改动的引号、破折号：按字符对齐 oldText → 原文，再对齐
/// oldText → newText，只把两边都视为未改动位置的标点还原成原文写法。
pub(super) fn preserve_original_punctuation(
    old_text: &str,
    original: &str,
    new_text: &str,
) -> Result<String, IndentError> {
    if new_text.is_empty() || original.is_empty() {
        return Ok(new_text.to_string());
    }
    let old_chars: Vec<char> = old_text.chars().collect();
    let original_chars: Vec<char> = original.chars().collect();
    let old_spaces = internal_whitespace_positions(&old_chars);
    let original_spaces = internal_whitespace_positions(&original_chars);
    if old_spaces.len() != original_spaces.len() {
        return Err(IndentError);
    }
    let origin_pairs = lcs_char_pairs(&old_chars, &original_chars, chars_equivalent);
    if old_chars.len().saturating_mul(original_chars.len()) > 1_000_000
        && has_unmapped_punctuation(&original_chars, &origin_pairs, false)
    {
        return Err(IndentError);
    }
    let mut origin_map: Vec<Option<char>> = vec![None; old_chars.len()];
    for (old_index, original_index) in origin_pairs {
        origin_map[old_index] = original_chars.get(original_index).copied();
    }
    let new_chars: Vec<char> = new_text.chars().collect();
    let mut result = new_chars.clone();
    let new_pairs = lcs_char_pairs(&old_chars, &new_chars, chars_identical);
    if old_chars.len().saturating_mul(new_chars.len()) > 1_000_000
        && has_unmapped_punctuation(&old_chars, &new_pairs, true)
    {
        return Err(IndentError);
    }
    // An equivalent Unicode space can be restored only if the unchanged old
    // position maps to a position in the replacement. Otherwise it is ambiguous.
    let new_spaces = internal_whitespace_positions(&new_chars);
    // Only a shared prefix or suffix gives an unambiguous position without
    // choosing between repeated LCS matches. Precompute indices and lines so
    // many equivalent spaces stay linear in the size of the text.
    let mut stable = vec![None; old_chars.len()];
    for (old_index, new_index) in prefix_suffix_pairs(&old_chars, &new_chars, chars_identical) {
        stable[old_index] = Some(new_index);
    }
    let old_lines = line_numbers(&old_chars);
    let new_lines = line_numbers(&new_chars);
    for (ordinal, (&old_index, &original_index)) in
        old_spaces.iter().zip(&original_spaces).enumerate()
    {
        if old_chars[old_index] == original_chars[original_index] {
            continue;
        }
        if old_spaces.len() != new_spaces.len() {
            return Err(IndentError);
        }
        let new_index = new_spaces[ordinal];
        if stable[old_index] != Some(new_index) || old_lines[old_index] != new_lines[new_index] {
            return Err(IndentError);
        }
        result[new_index] = original_chars[original_index];
    }
    for (old_index, new_index) in new_pairs {
        let Some(original_char) = origin_map.get(old_index).copied().flatten() else {
            continue;
        };
        if punctuation_class(original_char).is_some() {
            result[new_index] = original_char;
        }
    }
    Ok(result.into_iter().collect())
}

fn line_numbers(chars: &[char]) -> Vec<usize> {
    let mut line = 0;
    chars
        .iter()
        .map(|ch| {
            let current = line;
            if *ch == '\n' {
                line += 1;
            }
            current
        })
        .collect()
}

fn internal_whitespace_positions(chars: &[char]) -> Vec<usize> {
    let mut positions = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let end = chars[start..]
            .iter()
            .position(|ch| *ch == '\n')
            .map_or(chars.len(), |offset| start + offset);
        let line = &chars[start..end];
        let first = line
            .iter()
            .position(|ch| !ch.is_whitespace())
            .unwrap_or(line.len());
        let last = line
            .iter()
            .rposition(|ch| !ch.is_whitespace())
            .map_or(first, |index| index + 1);
        positions.extend(
            (first..last)
                .filter(|index| line[*index].is_whitespace())
                .map(|index| start + index),
        );
        start = end.saturating_add(1);
    }
    positions
}

fn has_unmapped_punctuation(chars: &[char], pairs: &[(usize, usize)], left: bool) -> bool {
    let mut mapped = vec![false; chars.len()];
    for &(a, b) in pairs {
        mapped[if left { a } else { b }] = true;
    }
    chars
        .iter()
        .zip(mapped)
        .any(|(ch, mapped)| !mapped && punctuation_class(*ch).is_some())
}

fn punctuation_class(character: char) -> Option<u8> {
    match character {
        '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' | '\u{2032}' => Some(1),
        '"' | '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{201f}' | '\u{2033}' => Some(2),
        '-' | '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
        | '\u{2212}' => Some(3),
        _ => None,
    }
}

fn chars_equivalent(left: char, right: char) -> bool {
    left == right
        || (is_inline_space(left) && is_inline_space(right))
        || matches!(
            (punctuation_class(left), punctuation_class(right)),
            (Some(left_class), Some(right_class)) if left_class == right_class
        )
}

fn is_inline_space(character: char) -> bool {
    character != '\n' && character != '\r' && character.is_whitespace()
}

fn chars_identical(left: char, right: char) -> bool {
    left == right
}

fn lcs_char_pairs(
    left: &[char],
    right: &[char],
    equivalent: fn(char, char) -> bool,
) -> Vec<(usize, usize)> {
    if left.is_empty() || right.is_empty() {
        return Vec::new();
    }
    if left.len().saturating_mul(right.len()) > 1_000_000 {
        return prefix_suffix_pairs(left, right, equivalent);
    }
    let width = right.len() + 1;
    let mut table = vec![0u32; (left.len() + 1) * width];
    for left_index in (0..left.len()).rev() {
        for right_index in (0..right.len()).rev() {
            table[left_index * width + right_index] =
                if equivalent(left[left_index], right[right_index]) {
                    table[(left_index + 1) * width + right_index + 1] + 1
                } else {
                    table[(left_index + 1) * width + right_index]
                        .max(table[left_index * width + right_index + 1])
                };
        }
    }
    let mut pairs = Vec::new();
    let (mut left_index, mut right_index) = (0usize, 0usize);
    while left_index < left.len() && right_index < right.len() {
        if equivalent(left[left_index], right[right_index])
            && table[left_index * width + right_index]
                == table[(left_index + 1) * width + right_index + 1] + 1
        {
            pairs.push((left_index, right_index));
            left_index += 1;
            right_index += 1;
        } else if table[(left_index + 1) * width + right_index]
            >= table[left_index * width + right_index + 1]
        {
            left_index += 1;
        } else {
            right_index += 1;
        }
    }
    pairs
}

fn prefix_suffix_pairs(
    left: &[char],
    right: &[char],
    equivalent: fn(char, char) -> bool,
) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    let mut prefix = 0usize;
    while prefix < left.len() && prefix < right.len() && equivalent(left[prefix], right[prefix]) {
        pairs.push((prefix, prefix));
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < left.len().saturating_sub(prefix)
        && suffix < right.len().saturating_sub(prefix)
        && equivalent(
            left[left.len() - 1 - suffix],
            right[right.len() - 1 - suffix],
        )
    {
        pairs.push((left.len() - 1 - suffix, right.len() - 1 - suffix));
        suffix += 1;
    }
    pairs
}

fn leading_indent(line: &str) -> &str {
    let length = line
        .bytes()
        .take_while(|byte| matches!(byte, b' ' | b'\t'))
        .count();
    &line[..length]
}
