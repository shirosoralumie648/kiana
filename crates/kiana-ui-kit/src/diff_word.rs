//! Word-level overlays for paired lines in the configurable diff renderer.

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

/// Return ranges of unmatched tokens from a bounded longest common subsequence.
pub(super) fn changed_words(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    static WORDS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\w+|\s+|[^\w\s]").expect("word tokenizer"));
    // Avoid building a quadratic table for generated or minified lines.
    if old.len().max(new.len()) > 16_384 {
        return (Vec::new(), Vec::new());
    }
    let old: Vec<_> = WORDS.find_iter(old).collect();
    let new: Vec<_> = WORDS.find_iter(new).collect();
    let width = new.len() + 1;
    let cells = (old.len() + 1) * width;
    if cells > 65_536 {
        return (Vec::new(), Vec::new());
    }
    let mut lengths = vec![0u16; cells];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            let cell = i * width + j;
            lengths[cell] = if old[i].as_str() == new[j].as_str() {
                1 + lengths[cell + width + 1]
            } else {
                lengths[cell + width].max(lengths[cell + 1])
            };
        }
    }

    let (mut i, mut j) = (0, 0);
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    while i < old.len() && j < new.len() {
        if old[i].as_str() == new[j].as_str() {
            i += 1;
            j += 1;
        } else if lengths[(i + 1) * width + j] >= lengths[i * width + j + 1] {
            removed.push(old[i].range());
            i += 1;
        } else {
            added.push(new[j].range());
            j += 1;
        }
    }
    removed.extend(old[i..].iter().map(regex::Match::range));
    added.extend(new[j..].iter().map(regex::Match::range));
    (removed, added)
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
        let ansi_len = kiana_tui::text::ansi_code_length(&text, offset);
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
