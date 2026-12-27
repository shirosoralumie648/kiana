use kiana_session_core::compaction::estimate_plain_text_tokens;

use super::{
    MAX_CONTINUATION_LINES, MAX_EXCERPT_LINES, MAX_WINDOW_BYTES, OMITTED_QUOTE_PLACEHOLDER,
    SOFT_WRAP_CHARS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PageBudget {
    pub body_tokens: u64,
    pub body_chars: usize,
    pub opening_tokens: u64,
    pub opening_chars: usize,
    pub excerpt_tokens: u64,
    pub excerpt_chars: usize,
    pub trailer_tokens: u64,
    pub trailer_chars: usize,
    pub full_trailer_tokens: u64,
    pub full_trailer_chars: usize,
    pub content_tokens: u64,
    pub content_chars: usize,
    pub header_url_tokens: u64,
    pub header_url_chars: usize,
    pub failure_url_tokens: u64,
    pub failure_url_chars: usize,
    pub failure_reason_tokens: u64,
    pub failure_reason_chars: usize,
    /// Whether compact per-slot budgets are used (slots = pages + failures >= 3).
    pub compact: bool,
}

impl PageBudget {
    /// Share `TOTAL_INLINE_TOKEN_BUDGET` and `TOTAL_INLINE_CHAR_BUDGET` across all
    /// `entry_count` result slots (pages plus failures). Each slot owns at most
    /// `per_tokens` / `per_chars` once headers, separators, and trailers are added.
    pub fn for_batch(entry_count: usize) -> Self {
        let count = entry_count.max(1);
        let n = count as u64;
        let per_tokens = super::TOTAL_INLINE_TOKEN_BUDGET / n;
        let per_chars = super::TOTAL_INLINE_CHAR_BUDGET / count;
        let compact = count >= 3;
        let (trailer_tokens, trailer_chars) = if compact { (105, 420) } else { (300, 1_200) };
        let (full_trailer_tokens, full_trailer_chars) = if compact { (30, 90) } else { (45, 120) };
        let header_url_tokens = (per_tokens / 16).min(40);
        let header_url_chars = (per_chars / 16).min(160);
        // Header fixed chars are at most 19 ("## " + " (status " + 5 digits + ")\n").
        let header_tokens = (19 + 4 * header_url_tokens).div_ceil(4) + 1;
        let header_chars = 19 + header_url_chars;
        let body_tokens =
            per_tokens.saturating_sub((per_tokens * 2 / 5).min(super::TRAILER_RESERVE_TOKENS));
        let body_chars =
            per_chars.saturating_sub((per_chars * 2 / 5).min(super::TRAILER_RESERVE_CHARS));
        let content_tokens = per_tokens.saturating_sub(trailer_tokens + header_tokens + 1);
        let content_chars = per_chars.saturating_sub(trailer_chars + header_chars + 1);
        let opening_tokens = body_tokens * 2 / 5;
        let opening_chars = body_chars * 2 / 5;
        let excerpt_tokens = body_tokens.saturating_sub(opening_tokens + 2);
        let excerpt_chars = body_chars.saturating_sub(opening_chars + 2);
        Self {
            body_tokens,
            body_chars,
            opening_tokens,
            opening_chars,
            excerpt_tokens,
            excerpt_chars,
            trailer_tokens,
            trailer_chars,
            full_trailer_tokens,
            full_trailer_chars,
            content_tokens,
            content_chars,
            header_url_tokens,
            header_url_chars,
            failure_url_tokens: (per_tokens / 8).min(40),
            failure_url_chars: (per_chars / 8).min(160),
            failure_reason_tokens: (per_tokens / 4).min(100),
            failure_reason_chars: (per_chars / 4).min(400),
            compact,
        }
    }
}

pub(super) struct OpeningSlice {
    pub text: String,
    pub end_line: usize,
    pub partial_first_line: bool,
}

impl OpeningSlice {
    pub fn next_offset(&self) -> usize {
        if self.partial_first_line {
            1
        } else {
            self.end_line + 1
        }
    }
}

pub(super) fn normalize_text(raw: &str) -> String {
    let unified = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(unified.len());
    for (index, line) in unified.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let mut count = 0usize;
        for ch in line.chars() {
            if count == SOFT_WRAP_CHARS {
                out.push('\n');
                count = 0;
            }
            out.push(ch);
            count += 1;
        }
    }
    while out.ends_with('\n') {
        out.pop();
    }
    out
}

pub(super) fn opening_slice(lines: &[&str], max_chars: usize, max_tokens: u64) -> OpeningSlice {
    let mut acc = String::new();
    let mut k = 0usize;
    for (i, line) in lines.iter().enumerate().take(MAX_EXCERPT_LINES) {
        let candidate = if i == 0 {
            (*line).to_string()
        } else {
            format!("{acc}\n{line}")
        };
        if candidate.chars().count() <= max_chars
            && estimate_plain_text_tokens(&candidate) <= max_tokens
        {
            acc = candidate;
            k = i + 1;
        } else {
            break;
        }
    }
    let line1_non_blank = lines.get(1).is_some_and(|l| !l.is_empty());
    if k >= 1 && !(k == 1 && lines[0].is_empty() && line1_non_blank) {
        return OpeningSlice {
            text: acc,
            end_line: k,
            partial_first_line: false,
        };
    }
    let (src_idx, end_line) = if k == 1 && lines[0].is_empty() && line1_non_blank {
        (1, 1)
    } else {
        (0, 0)
    };
    let mut prefix = String::new();
    for ch in lines.get(src_idx).copied().unwrap_or("").chars() {
        prefix.push(ch);
        if prefix.chars().count() > max_chars || estimate_plain_text_tokens(&prefix) > max_tokens {
            prefix.pop();
            break;
        }
    }
    OpeningSlice {
        text: prefix,
        end_line,
        partial_first_line: true,
    }
}

pub(super) fn is_script_shell(normalized: &str) -> bool {
    if normalized.chars().count() > 400 {
        return false;
    }
    let mut collapsed = String::new();
    for ch in normalized.replace('’', "'").chars() {
        if ch.is_whitespace() {
            if !collapsed.is_empty() && !collapsed.ends_with(' ') {
                collapsed.push(' ');
            }
        } else {
            collapsed.extend(ch.to_lowercase());
        }
    }
    let collapsed = trim_shell_punctuation(collapsed.trim()).to_string();
    let no_space: String = collapsed.chars().filter(|c| !c.is_whitespace()).collect();
    let compact_alnum = compact_alnum_text(&collapsed);
    const PHRASES: &[&str] = &[
        "enable javascript and cookies to continue",
        "javascript is required",
        "you must enable javascript",
        "please enable javascript",
        "please enable javascript to view this page",
        "you need to enable javascript to run this app",
        "javascript required",
        "please enable javascript to continue",
        "please enable javascript in your browser to view this page",
        "please enable javascript in your browser to view this page to continue",
        "javascript is disabled please enable javascript in your browser to view this page",
        "javascript is disabled please enable javascript to view this page",
        "please enable javascript to continue using our site",
        "please enable javascript to continue using this site",
        "please enable javascript in your browser to continue",
        "请开启 javascript",
        "请启用 javascript",
        "请打开 javascript",
        "请启用 javascript 以继续",
        "请开启 javascript 后继续",
        "需要开启 javascript",
        "需要启用 javascript",
        "开启 javascript",
        "启用 javascript",
        "您的浏览器未启用 javascript，请开启后重试",
        // Deliberately NOT included: bare "javascript is disabled",
        // "javascript is not enabled", "javascript 已禁用", "javascript 不可用".
    ];
    if PHRASES.iter().any(|phrase| {
        collapsed == *phrase
            || no_space
                == phrase
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>()
            || compact_alnum == compact_alnum_text(phrase)
    }) {
        return true;
    }
    is_vue_shell(&compact_alnum)
}

fn is_vue_shell(compact: &str) -> bool {
    let rest = compact
        .strip_prefix("weresorrybut")
        .or_else(|| compact.strip_prefix("javascriptisdisabledweresorrybut"))
        .or_else(|| compact.strip_prefix("sorryweresorrybut"));
    rest.is_some_and(|r| {
        r.contains("doesntworkproperlywithoutjavascriptenabled")
            && r.ends_with("pleaseenableittocontinue")
    })
}

fn compact_alnum_text(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn trim_shell_punctuation(mut s: &str) -> &str {
    loop {
        let trimmed = s.trim_end_matches(['.', '!', '。', '！']).trim_end();
        if trimmed.len() == s.len() {
            return s;
        }
        s = trimmed;
    }
}

pub(super) fn default_grep_pattern(normalized: &str) -> Option<String> {
    let first_lines: Vec<&str> = normalized.split('\n').take(20).collect();
    for line in first_lines
        .iter()
        .filter(|l| l.trim_start().starts_with('#'))
    {
        if let Some(word) = ascii_word(line, 3) {
            return Some(word);
        }
    }
    for line in &first_lines {
        if let Some(word) = ascii_word(line, 3) {
            return Some(word);
        }
    }
    for line in &first_lines {
        let mut run = String::new();
        for ch in line.chars() {
            if ('\u{4e00}'..='\u{9fff}').contains(&ch) {
                run.push(ch);
                if run.chars().count() == 2 {
                    return Some(run);
                }
            } else {
                run.clear();
            }
        }
    }
    None
}

fn ascii_word(line: &str, min_len: usize) -> Option<String> {
    let mut run = String::new();
    for ch in line.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_alphanumeric() {
            run.push(ch);
        } else {
            if run.chars().count() >= min_len {
                return Some(run);
            }
            run.clear();
        }
    }
    None
}

pub(super) fn is_usable_summary(s: &str) -> bool {
    !s.trim().is_empty() && !s.replace(OMITTED_QUOTE_PLACEHOLDER, "").trim().is_empty()
}

pub(super) fn continuation_limit(lines: &[&str], next_offset: usize) -> usize {
    if next_offset == 0 || next_offset > lines.len() {
        return 1;
    }
    let mut bytes = 0usize;
    let mut count = 0usize;
    for line in lines.iter().skip(next_offset - 1) {
        let cost = line.len() + 10;
        if count >= MAX_CONTINUATION_LINES || (count > 0 && bytes + cost > MAX_WINDOW_BYTES) {
            break;
        }
        bytes += cost;
        count += 1;
    }
    count.max(1)
}
