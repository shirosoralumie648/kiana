//! Word-level overlays for paired lines in the configurable diff renderer.

use std::ops::Range;

pub(super) const MAX_INTRA_LINE_BYTES: usize = 8 * 1024;
pub(super) const MAX_INTRA_LINE_TOKENS: usize = 512;
pub(super) const MAX_EDIT_DISTANCE: usize = 256;
const MAX_HIGHLIGHT_BYTES: usize = 512 * 1024;
const MAX_HIGHLIGHT_LINES: usize = 4_096;
const MAX_HIGHLIGHT_WORK: usize = 256 * 1024;

pub(super) struct IntraLineBudget {
    enabled: bool,
    remaining: usize,
}

impl IntraLineBudget {
    pub(super) fn new(diff: &str) -> Self {
        let enabled = diff.len() <= MAX_HIGHLIGHT_BYTES
            && diff.split('\n').take(MAX_HIGHLIGHT_LINES + 1).count() <= MAX_HIGHLIGHT_LINES;
        Self {
            enabled,
            remaining: if enabled { MAX_HIGHLIGHT_WORK } else { 0 },
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(super) fn has_work(&self) -> bool {
        self.remaining != 0
    }

    pub(super) fn spend(&mut self, work: usize) -> Option<()> {
        if let Some(remaining) = self.remaining.checked_sub(work) {
            self.remaining = remaining;
            Some(())
        } else {
            self.remaining = 0;
            None
        }
    }

    pub(super) fn admit_pair(&mut self, old: &str, new: &str) -> Option<()> {
        if self.has_work() && old.len().max(new.len()) <= MAX_INTRA_LINE_BYTES {
            self.spend(old.len() + new.len())
        } else {
            None
        }
    }
}

/// Return ranges of unmatched tokens from a bounded longest common subsequence.
type WordChanges = (Vec<Range<usize>>, Vec<Range<usize>>);

struct Token<'a> {
    text: &'a str,
    range: Range<usize>,
}

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{1100}'..='\u{11FF}' // Hangul Jamo
            | '\u{2E80}'..='\u{2EFF}' // CJK Radicals Supplement
            | '\u{2F00}'..='\u{2FDF}' // Kangxi Radicals
            | '\u{3005}'..='\u{3007}' // CJK iteration / zero marks
            | '\u{3040}'..='\u{309F}' // Hiragana
            | '\u{30A0}'..='\u{30FF}' // Katakana
            | '\u{3100}'..='\u{312F}' // Bopomofo
            | '\u{3130}'..='\u{318F}' // Hangul Compatibility Jamo
            | '\u{31A0}'..='\u{31BF}' // Bopomofo Extended
            | '\u{31F0}'..='\u{31FF}' // Katakana Phonetic Extensions
            | '\u{3400}'..='\u{4DBF}' // CJK Unified Ideographs Extension A
            | '\u{4E00}'..='\u{9FFF}' // CJK Unified Ideographs
            | '\u{A960}'..='\u{A97F}' // Hangul Jamo Extended-A
            | '\u{AC00}'..='\u{D7AF}' // Hangul Syllables
            | '\u{D7B0}'..='\u{D7FF}' // Hangul Jamo Extended-B
            | '\u{F900}'..='\u{FAFF}' // CJK Compatibility Ideographs
            | '\u{FF66}'..='\u{FF9F}' // Halfwidth Katakana
            | '\u{20000}'..='\u{2A6DF}' // CJK Unified Ideographs Extension B
            | '\u{2A700}'..='\u{2B73F}' // CJK Unified Ideographs Extension C
            | '\u{2B740}'..='\u{2B81F}' // CJK Unified Ideographs Extension D
            | '\u{2B820}'..='\u{2CEAF}' // CJK Unified Ideographs Extension E
            | '\u{2CEB0}'..='\u{2EBEF}' // CJK Unified Ideographs Extension F
            | '\u{2F800}'..='\u{2FA1F}' // CJK Compatibility Ideographs Supplement
            | '\u{30000}'..='\u{3134F}' // CJK Unified Ideographs Extension G
            | '\u{31350}'..='\u{323AF}' // CJK Unified Ideographs Extension H
    )
}

fn is_non_cjk_word_char(ch: char) -> bool {
    !is_cjk_char(ch) && (ch.is_alphanumeric() || ch == '_')
}

fn tokenize_words(input: &str, limit: usize) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut chars = input.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if tokens.len() >= limit {
            break;
        }
        let mut end = start + ch.len_utf8();
        if ch.is_whitespace() {
            while let Some(&(next_idx, next_ch)) = chars.peek() {
                if next_ch.is_whitespace() {
                    end = next_idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
        } else if is_non_cjk_word_char(ch) {
            while let Some(&(next_idx, next_ch)) = chars.peek() {
                if is_non_cjk_word_char(next_ch) {
                    end = next_idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
        }
        tokens.push(Token {
            text: &input[start..end],
            range: start..end,
        });
    }
    tokens
}

pub(super) fn changed_words(
    old: &str,
    new: &str,
    budget: &mut IntraLineBudget,
) -> Option<WordChanges> {
    budget.admit_pair(old, new)?;
    let old = tokenize_words(old, MAX_INTRA_LINE_TOKENS + 1);
    let new = tokenize_words(new, (MAX_INTRA_LINE_TOKENS + 1).saturating_sub(old.len()));
    if old.len() + new.len() > MAX_INTRA_LINE_TOKENS {
        return None;
    }
    let width = new.len() + 1;
    let cells = (old.len() + 1) * width;
    budget.spend(cells)?;
    let mut lengths = vec![0u16; cells];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            let cell = i * width + j;
            lengths[cell] = if old[i].text == new[j].text {
                1 + lengths[cell + width + 1]
            } else {
                lengths[cell + width].max(lengths[cell + 1])
            };
        }
    }
    if old.len() + new.len() - 2 * usize::from(lengths[0]) > MAX_EDIT_DISTANCE {
        return None;
    }

    let (mut i, mut j) = (0, 0);
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    while i < old.len() && j < new.len() {
        if old[i].text == new[j].text {
            i += 1;
            j += 1;
        } else if lengths[(i + 1) * width + j] >= lengths[i * width + j + 1] {
            removed.push(old[i].range.clone());
            i += 1;
        } else {
            added.push(new[j].range.clone());
            j += 1;
        }
    }
    removed.extend(old[i..].iter().map(|token| token.range.clone()));
    added.extend(new[j..].iter().map(|token| token.range.clone()));
    Some((removed, added))
}

/// Overlay reverse video by visible byte offset, preserving syntax color sequences.
pub(super) fn highlight_changes(text: String, changed: &[Range<usize>]) -> String {
    if changed.is_empty() {
        return text;
    }
    let mut output = String::new();
    let mut offset = 0;
    let mut visible = 0;
    let mut reversed = false;
    let mut changes = changed.iter().peekable();
    while offset < text.len() {
        let ansi_len = crate::text::ansi_code_length(&text, offset);
        if ansi_len > 0 {
            output.push_str(&text[offset..offset + ansi_len]);
            offset += ansi_len;
            continue;
        }
        while changes.peek().is_some_and(|range| range.end <= visible) {
            changes.next();
        }
        let reverse = changes.peek().is_some_and(|range| range.contains(&visible));
        if reverse != reversed {
            output.push_str(if reverse { "\x1b[7m" } else { "\x1b[27m" });
            reversed = reverse;
        }
        let ch = text[offset..].chars().next().expect("character boundary");
        output.push(ch);
        visible += ch.len_utf8();
        offset += ch.len_utf8();
    }
    if reversed {
        output.push_str("\x1b[27m");
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice_ranges<'a>(text: &'a str, ranges: &[Range<usize>]) -> Vec<&'a str> {
        ranges.iter().map(|range| &text[range.clone()]).collect()
    }

    #[test]
    fn chinese_single_character_edit_highlights_only_that_character() {
        let old = "请检查当前会话的缓存命中率统计";
        let new = "请检查当前会话的缓存失败率统计";
        let mut budget = IntraLineBudget::new(old);
        let (removed, added) = changed_words(old, new, &mut budget).expect("diff");
        assert_eq!(slice_ranges(old, &removed), vec!["命", "中"]);
        assert_eq!(slice_ranges(new, &added), vec!["失", "败"]);

        let one_old = "今天天气很好";
        let one_new = "今天天气极好";
        let (one_removed, one_added) = changed_words(one_old, one_new, &mut budget).expect("diff");
        assert_eq!(slice_ranges(one_old, &one_removed), vec!["很"]);
        assert_eq!(slice_ranges(one_new, &one_added), vec!["极"]);
        assert_eq!(
            highlight_changes(one_old.to_string(), &one_removed),
            "今天天气\x1b[7m很\x1b[27m好"
        );
        assert_eq!(
            highlight_changes(one_new.to_string(), &one_added),
            "今天天气\x1b[7m极\x1b[27m好"
        );
    }

    #[test]
    fn mixed_cjk_and_latin_keeps_ascii_words_grouped() {
        let old = "更新 cache_hit_ratio 计算逻辑";
        let new = "更新 cache_miss_ratio 计算方式";
        let mut budget = IntraLineBudget::new(old);
        let (removed, added) = changed_words(old, new, &mut budget).expect("diff");
        assert_eq!(
            slice_ranges(old, &removed),
            vec!["cache_hit_ratio", "逻", "辑"]
        );
        assert_eq!(
            slice_ranges(new, &added),
            vec!["cache_miss_ratio", "方", "式"]
        );
    }

    #[test]
    fn japanese_and_korean_split_by_character() {
        let mut budget = IntraLineBudget::new("sample");
        let (ja_old, ja_new) = ("ファイルを保存しました", "ファイルを削除しました");
        let (removed, added) = changed_words(ja_old, ja_new, &mut budget).expect("ja diff");
        assert_eq!(slice_ranges(ja_old, &removed), vec!["保", "存"]);
        assert_eq!(slice_ranges(ja_new, &added), vec!["削", "除"]);

        let (ko_old, ko_new) = ("설정을 저장했습니다", "설정을 삭제했습니다");
        let (removed, added) = changed_words(ko_old, ko_new, &mut budget).expect("ko diff");
        assert_eq!(slice_ranges(ko_old, &removed), vec!["저", "장"]);
        assert_eq!(slice_ranges(ko_new, &added), vec!["삭", "제"]);
    }
}
