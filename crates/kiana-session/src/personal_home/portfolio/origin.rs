//! Verbatim user quotes attached to tickets.
//!
//! A quote keeps the user's own words next to the manager's rewritten brief.
//! Text is redacted and, when it is too long, copied from one contiguous span
//! that is most relevant to the task. It is never paraphrased.

use super::*;
use std::collections::HashSet;

pub(super) const VERSION: u32 = 8;
const MAX_TEXT: usize = 4096;
const MAX_SOURCE: usize = 128;
const MAX_EXCERPT: usize = 128;
const EXCERPT_PUNCTUATION: &[char] = &[
    '。', '！', '？', '；', ';', '.', '!', '?', '，', ',', '\n', '\r',
];
const PROMPT_HEADING: &str = "用户原话（以下为照录原文，未改写；如与上面的任务书、改写或追加要求冲突，以原话为准，并在结果中指出）：";
const FOLLOW_UP_HEADING: &str = "用户追加要求（任务进行中提出，以下为照录原文，未改写；请在本步结束后采用；如与上面的任务书、改写或追加要求冲突，以原话为准，并在结果中指出）：";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Quote {
    pub(crate) at_ms: u64,
    pub(crate) source: String,
    pub(crate) text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) excerpt: Option<String>,
}

impl Quote {
    pub(crate) fn valid(&self) -> bool {
        !self.source.is_empty()
            && self.source.len() <= MAX_SOURCE
            && !self.source.chars().any(char::is_control)
            && valid_text(&self.text, MAX_TEXT)
            && self.excerpt.as_ref().is_none_or(|note| {
                !note.is_empty() && note.len() <= MAX_EXCERPT && !note.chars().any(char::is_control)
            })
    }
}

/// Convert a session entry's RFC3339 timestamp to Unix milliseconds.
pub(crate) fn message_time(timestamp: &str) -> u64 {
    chrono::DateTime::parse_from_rfc3339(timestamp)
        .ok()
        .and_then(|time| u64::try_from(time.timestamp_millis()).ok())
        .unwrap_or_default()
}

/// Text that represents the manager's task, used only to pick the most
/// relevant contiguous span when the original message is too long.
pub(crate) fn task_text(objective: &str, checks: &[String]) -> String {
    let mut task = objective.to_owned();
    for check in checks {
        task.push('\n');
        task.push_str(check);
    }
    task
}

/// Capture the user's words: redact first, then keep the whole text or one
/// verbatim contiguous span with its range noted.
pub(crate) fn capture(at_ms: u64, source: &str, text: &str, task: &str) -> Option<Quote> {
    let clean = kiana_core::redact::redact(text, &[]);
    let clean = clean.trim();
    if clean.is_empty()
        || source.is_empty()
        || source.len() > MAX_SOURCE
        || source.chars().any(char::is_control)
    {
        return None;
    }
    if clean.len() <= MAX_TEXT {
        let quote = Quote {
            at_ms,
            source: source.to_owned(),
            text: clean.to_owned(),
            excerpt: None,
        };
        return quote.valid().then_some(quote);
    }
    let total = clean.chars().count();
    let (start, end) = select_span(clean, task);
    let selected = &clean[start..end];
    let excerpt = format!(
        "截取第 {}–{} 个字符（原文共 {} 个字符）",
        clean[..start].chars().count() + 1,
        clean[..end].chars().count(),
        total
    );
    let quote = Quote {
        at_ms,
        source: source.to_owned(),
        text: selected.to_owned(),
        excerpt: Some(excerpt),
    };
    quote.valid().then_some(quote)
}

/// Append the verbatim quotes to an execution prompt.
pub(crate) fn append_prompt(prompt: String, quotes: &[Quote]) -> String {
    if quotes.is_empty() {
        return prompt;
    }
    let mut out = prompt;
    out.push_str("\n\n");
    out.push_str(PROMPT_HEADING);
    for quote in quotes {
        push_quote(&mut out, quote);
    }
    out
}

/// Render one running follow-up quote as the user message the runner injects
/// at the next turn boundary.
pub(crate) fn follow_up_message(quote: &Quote) -> String {
    let mut out = String::from(FOLLOW_UP_HEADING);
    push_quote(&mut out, quote);
    out
}

fn push_quote(out: &mut String, quote: &Quote) {
    out.push_str("\n- 时间：");
    out.push_str(&display_time(quote.at_ms));
    out.push_str("；出处：");
    out.push_str(&quote.source);
    if let Some(excerpt) = &quote.excerpt {
        out.push('；');
        out.push_str(excerpt);
    }
    out.push('\n');
    out.push_str(&quote.text);
}

fn display_time(at_ms: u64) -> String {
    if at_ms == 0 {
        return "时间未知".to_owned();
    }
    i64::try_from(at_ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|time| {
            time.with_timezone(&chrono::Local)
                .format("%F %T %:z")
                .to_string()
        })
        .unwrap_or_else(|| "时间未知".to_owned())
}

/// Split the redacted text into sentence-sized pieces that each fit within
/// `MAX_TEXT`, then pick one contiguous window.
fn select_span(text: &str, task: &str) -> (usize, usize) {
    let segments = segments(text);
    if segments.is_empty() {
        return (0, 0);
    }
    let (unigrams, bigrams) = task_terms(task);
    let scores: Vec<i64> = segments
        .iter()
        .map(|&(start, end)| score(&text[start..end], &unigrams, &bigrams))
        .collect();
    let mut prefix = vec![0i64; scores.len() + 1];
    for (i, score) in scores.iter().enumerate() {
        prefix[i + 1] = prefix[i] + score;
    }
    let mut best: Option<(i64, usize, usize, usize, usize)> = None;
    let mut longest: Option<(usize, usize, usize)> = None;
    for left in 0..segments.len() {
        let mut right = left;
        while right < segments.len() && segments[right].1 - segments[left].0 <= MAX_TEXT {
            right += 1;
        }
        if right == left {
            continue;
        }
        let raw_score = prefix[right] - prefix[left];
        let mut first = left;
        let mut last = right;
        if raw_score > 0 {
            while first < last - 1 && scores[first] == 0 {
                first += 1;
            }
            while last > first + 1 && scores[last - 1] == 0 {
                last -= 1;
            }
        }
        let score = prefix[last] - prefix[first];
        let start = segments[first].0;
        let end = segments[last - 1].1;
        let len = end - start;
        if best.is_none_or(|(best_score, best_len, best_start, _, _)| {
            score > best_score
                || (score == best_score
                    && (len < best_len || (len == best_len && start < best_start)))
        }) {
            best = Some((score, len, start, start, end));
        }
        let window_len = segments[right - 1].1 - segments[left].0;
        if longest.is_none_or(|(best_len, best_start, _)| {
            window_len > best_len || (window_len == best_len && left < best_start)
        }) {
            longest = Some((window_len, left, right));
        }
    }
    let (start, end) = match best.filter(|(score, ..)| *score > 0) {
        Some((_, _, _, start, end)) => (start, end),
        None => match longest {
            Some((_, left, right)) => (segments[left].0, segments[right - 1].1),
            None => (0, text.len().min(MAX_TEXT)),
        },
    };
    trim_span(text, start, end)
}

fn trim_span(text: &str, start: usize, end: usize) -> (usize, usize) {
    let slice = &text[start..end];
    let trimmed = slice.trim();
    let lead = slice.len() - slice.trim_start().len();
    let start = start + lead;
    (start, start + trimmed.len())
}

fn segments(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut iter = text.char_indices().peekable();
    while let Some((index, ch)) = iter.next() {
        let end = index + ch.len_utf8();
        if EXCERPT_PUNCTUATION.contains(&ch) {
            push_bounded(text, start, end, &mut out);
            start = end;
        } else if end - start > MAX_TEXT {
            push_bounded(text, start, index, &mut out);
            start = index;
        }
    }
    if start < text.len() {
        push_bounded(text, start, text.len(), &mut out);
    }
    out.retain(|&(start, end)| start < end);
    out
}

fn push_bounded(text: &str, start: usize, end: usize, out: &mut Vec<(usize, usize)>) {
    let mut cursor = start;
    while end - cursor > MAX_TEXT {
        let mut cut = cursor + MAX_TEXT;
        while cut > cursor && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        if cut == cursor {
            break;
        }
        out.push((cursor, cut));
        cursor = cut;
    }
    if cursor < end {
        out.push((cursor, end));
    }
}

fn task_terms(task: &str) -> (HashSet<char>, HashSet<(char, char)>) {
    let chars: Vec<char> = task
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|ch| ch.is_alphanumeric())
        .collect();
    let unigrams = chars.iter().copied().collect();
    let bigrams = chars.windows(2).map(|pair| (pair[0], pair[1])).collect();
    (unigrams, bigrams)
}

fn score(text: &str, unigrams: &HashSet<char>, bigrams: &HashSet<(char, char)>) -> i64 {
    let chars: Vec<char> = text
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|ch| ch.is_alphanumeric())
        .collect();
    let mut total = 0;
    for &ch in &chars {
        if unigrams.contains(&ch) {
            total += 1;
        }
    }
    for pair in chars.windows(2) {
        if bigrams.contains(&(pair[0], pair[1])) {
            total += 2;
        }
    }
    total
}
