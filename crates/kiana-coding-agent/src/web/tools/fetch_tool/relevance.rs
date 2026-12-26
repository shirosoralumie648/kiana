use std::collections::HashSet;

use kiana_session_core::compaction::estimate_plain_text_tokens;

use super::{MAX_EXCERPT_LINES, MAX_WINDOW_BYTES};

pub(super) struct RelevanceResult {
    pub windows: Vec<(usize, usize)>,
    pub rendered: String,
    pub matched: bool,
    pub has_terms: bool,
    pub suggested_grep: Option<String>,
}

const STOPWORDS: &[&str] = &[
    "the", "and", "for", "are", "was", "were", "with", "this", "that", "from", "what", "when",
    "how", "does", "did", "can", "could", "please", "tell", "about", "page", "content", "show",
    "give", "list", "explain", "into", "have", "has", "will", "would", "there", "their", "is",
    "in", "of", "to", "it", "on", "at", "by", "or", "as", "be", "we", "us", "do", "no",
];

// Ordered longest-first so phrase removal never leaves partial stopword fragments.
const CJK_STOPWORDS: &[&str] = &[
    "说了什么",
    "讲了什么",
    "网页上",
    "有没有",
    "是什么",
    "有什么",
    "有哪些",
    "请告诉",
    "请问",
    "告诉",
    "什么",
    "哪些",
    "怎么",
    "怎样",
    "如何",
    "一下",
    "这个",
    "那个",
    "网页",
    "页面",
    "这里",
    "说了",
    "讲了",
    "有啥",
    "文中",
    "文章",
    "本文",
    "主要",
    "内容",
    "关于",
    "介绍",
    "帮我",
];

fn is_cjk(ch: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&ch)
}

fn push_term(out: &mut Vec<(String, u32)>, seen: &mut HashSet<String>, term: String, weight: u32) {
    if term.is_empty() || out.len() >= 64 || seen.contains(&term) {
        return;
    }
    seen.insert(term.clone());
    out.push((term, weight));
}

fn push_version_terms(prompt: &str, out: &mut Vec<(String, u32)>, seen: &mut HashSet<String>) {
    let chars: Vec<char> = prompt.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_alphanumeric() {
            let start = i;
            i += 1;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '.' | '_' | ':' | '-'))
            {
                i += 1;
            }
            let raw: String = chars[start..i].iter().collect();
            let trimmed = raw.trim_end_matches(['.', '-', '_', ':']).to_lowercase();
            if trimmed.chars().count() >= 2
                && trimmed.contains(|c: char| c == '.' || c.is_ascii_digit())
            {
                push_term(out, seen, trimmed, 5);
            }
        } else {
            i += 1;
        }
    }
}

fn push_ascii_terms(prompt: &str, out: &mut Vec<(String, u32)>, seen: &mut HashSet<String>) {
    let mut word = String::new();
    for ch in prompt.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_alphabetic() {
            word.push(ch.to_ascii_lowercase());
        } else {
            let n = word.chars().count();
            if !STOPWORDS.contains(&word.as_str()) {
                if n >= 3 {
                    push_term(out, seen, word.clone(), 3);
                } else if n == 2 {
                    push_term(out, seen, word.clone(), 1);
                }
            }
            word.clear();
        }
    }
}

fn push_cjk_terms(prompt: &str, out: &mut Vec<(String, u32)>, seen: &mut HashSet<String>) {
    let mut runs = Vec::new();
    let mut cur = String::new();
    for ch in prompt.chars() {
        if is_cjk(ch) {
            cur.push(ch);
        } else if !cur.is_empty() {
            runs.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        runs.push(cur);
    }
    for run in runs {
        let mut cleaned = run;
        for stop in CJK_STOPWORDS {
            cleaned = cleaned.replace(stop, " ");
        }
        cleaned = cleaned.replace(['的', '了'], " ");
        for raw_piece in cleaned.split_whitespace() {
            let piece = raw_piece.trim_matches(|c| matches!(c, '在' | '是' | '和' | '与'));
            let count = piece.chars().count();
            if (2..=4).contains(&count) {
                push_term(out, seen, piece.to_string(), 3);
            } else if count > 4 {
                let pcs: Vec<char> = piece.chars().collect();
                for w in pcs.windows(2) {
                    push_term(out, seen, w.iter().collect(), 2);
                }
            }
        }
    }
}

fn extract_terms(prompt: &str) -> Vec<(String, u32)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    push_version_terms(prompt, &mut out, &mut seen);
    push_ascii_terms(prompt, &mut out, &mut seen);
    push_cjk_terms(prompt, &mut out, &mut seen);
    out
}

fn suggested_grep(terms: &[(String, u32)]) -> Option<String> {
    terms
        .iter()
        .filter(|(t, _)| t.chars().count() <= 40)
        .max_by_key(|(t, w)| {
            let tier = if *w >= 3 { 1 } else { 0 };
            (tier, *w, t.chars().count())
        })
        .map(|(t, _)| t.clone())
}

fn contains_term(line_lower: &str, term: &str) -> bool {
    if !term.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return line_lower.contains(term);
    }
    let mut start = 0;
    while let Some(pos) = line_lower[start..].find(term) {
        let abs = start + pos;
        let prev = line_lower[..abs].chars().next_back();
        let after = &line_lower[abs + term.len()..];
        let next = after.chars().next();
        let prev_ok = !prev.is_some_and(|c| c.is_ascii_digit() || c == '.');
        let next_ok = !next.is_some_and(|c| c.is_ascii_digit());
        if prev_ok && next_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

fn heading_level(line: &str) -> Option<usize> {
    let t = line.trim_start();
    if !t.starts_with('#') {
        return None;
    }
    Some(t.chars().take_while(|c| *c == '#').count())
}

fn line_byte_len(lines: &[&str], s: usize, e: usize) -> usize {
    lines[s..=e].iter().map(|l| l.len()).sum::<usize>() + (e - s)
}

fn range_within_limits(lines: &[&str], s: usize, e: usize) -> bool {
    e >= s && e - s < MAX_EXCERPT_LINES && line_byte_len(lines, s, e) <= MAX_WINDOW_BYTES
}

fn build_candidates(lines: &[&str], scores: &[u32]) -> Vec<(usize, usize, u32)> {
    let total = lines.len();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (i, score) in scores.iter().enumerate() {
        if *score == 0 {
            continue;
        }
        let s = i.saturating_sub(2);
        let mut e = (i + 2).min(total - 1);
        if let Some(level) = heading_level(lines[i]) {
            let max_end = (i + 60).min(total - 1);
            for (j, line) in lines.iter().enumerate().take(max_end + 1).skip(i + 1) {
                if let Some(next_level) = heading_level(line)
                    && next_level <= level
                {
                    break;
                }
                if !range_within_limits(lines, s, j) {
                    break;
                }
                e = j;
            }
        }
        while e > i && !range_within_limits(lines, s, e) {
            e -= 1;
        }
        ranges.push((s, e));
    }
    ranges.sort_unstable_by_key(|r| r.0);
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (s, e) in ranges {
        if let Some(last) = merged.last_mut()
            && s <= last.1 + 2
            && range_within_limits(lines, last.0, last.1.max(e))
        {
            last.1 = last.1.max(e);
        } else {
            merged.push((s, e));
        }
    }
    let mut scored: Vec<(usize, usize, u32)> = merged
        .into_iter()
        .map(|(s, e)| {
            let score: u32 = scores[s..=e].iter().sum();
            (s, e, score)
        })
        .collect();
    scored.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    scored
}

fn render_block(
    lines: &[&str],
    headings: &[usize],
    start: usize,
    end: usize,
    compact: bool,
) -> String {
    let body = lines
        .iter()
        .skip(start - 1)
        .take(end - start + 1)
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    let mut header = format!("[Relevant excerpt: lines {start}-{end} of {}]", lines.len());
    if !compact && start >= 1 && start <= headings.len() {
        let heading = headings[start - 1];
        if heading != usize::MAX {
            let h: String = lines[heading].chars().take(40).collect();
            header.push_str(&format!(" (section: {h})"));
        }
    }
    format!("{header}\n{body}")
}

fn fits(text: &str, max_chars: usize, max_tokens: u64) -> bool {
    text.chars().count() <= max_chars && estimate_plain_text_tokens(text) <= max_tokens
}

struct WindowChoice {
    start: usize,
    end: usize,
    score: u32,
    block: String,
}

fn pick_anchor(
    scores: &[u32],
    s: usize,
    e: usize,
    chosen: &[WindowChoice],
    failed: &[usize],
) -> Option<usize> {
    (s..=e)
        .filter(|i| scores[*i] > 0)
        .filter(|i| !failed.contains(i))
        .filter(|i| !chosen.iter().any(|w| *i >= w.start && *i <= w.end))
        .max_by_key(|i| (scores[*i], std::cmp::Reverse(*i)))
}

fn bounds_around_anchor(a: usize, s: usize, e: usize, chosen: &[WindowChoice]) -> (usize, usize) {
    let mut lo = s;
    let mut hi = e;
    for w in chosen {
        if w.end < a {
            lo = lo.max(w.end + 1);
        } else if w.start > a {
            hi = hi.min(w.start.saturating_sub(1));
        }
    }
    (lo.min(a), hi.max(a))
}

fn grow_window(
    lines: &[&str],
    headings: &[usize],
    a: usize,
    (lo, hi): (usize, usize),
    cap_chars: usize,
    cap_tokens: u64,
    compact: bool,
) -> Option<(usize, usize, String)> {
    let mut ws = a;
    let mut we = a;
    let mut cur = render_block(lines, headings, ws + 1, we + 1, compact);
    if !fits(&cur, cap_chars, cap_tokens) || !range_within_limits(lines, ws, we) {
        return None;
    }
    loop {
        let mut grew = false;
        if ws > lo {
            let next_ws = ws - 1;
            let block = render_block(lines, headings, next_ws + 1, we + 1, compact);
            if range_within_limits(lines, next_ws, we) && fits(&block, cap_chars, cap_tokens) {
                ws = next_ws;
                cur = block;
                grew = true;
            }
        }
        if we < hi {
            let next_we = we + 1;
            let block = render_block(lines, headings, ws + 1, next_we + 1, compact);
            if range_within_limits(lines, ws, next_we) && fits(&block, cap_chars, cap_tokens) {
                we = next_we;
                cur = block;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    Some((ws, we, cur))
}

struct SelectorState {
    chosen: Vec<WindowChoice>,
    headings: Vec<usize>,
    rem_chars: usize,
    rem_tokens: u64,
    compact: bool,
    max_chars: usize,
    max_tokens: u64,
}

impl SelectorState {
    fn push_choice(&mut self, scores: &[u32], ws: usize, we: usize, block: String) {
        self.rem_chars = self.rem_chars.saturating_sub(block.chars().count() + 2);
        self.rem_tokens = self
            .rem_tokens
            .saturating_sub(estimate_plain_text_tokens(&block) + 2);
        // Score a window by its strongest matching line so a large weak-match
        // block cannot outrank a short, highly relevant answer window.
        let score: u32 = scores[ws..=we].iter().copied().max().unwrap_or(0);
        self.chosen.push(WindowChoice {
            start: ws,
            end: we,
            score,
            block,
        });
    }

    fn try_round_window(
        &mut self,
        lines: &[&str],
        scores: &[u32],
        bounds: (usize, usize),
        cap: (usize, u64),
        a: usize,
        first_round: bool,
    ) -> bool {
        let (lo, hi) = bounds;
        let (cap_c, cap_t) = cap;
        if let Some((ws, we, block)) = grow_window(
            lines,
            &self.headings,
            a,
            (lo, hi),
            cap_c,
            cap_t,
            self.compact,
        ) {
            self.push_choice(scores, ws, we, block);
            return true;
        }
        if first_round {
            // Tight multi-candidate budgets may not fit a grown block per candidate;
            // still admit a bare anchor line when it fits the total budget so the
            // final peak-score trim can pick the best anchors.
            let block = render_block(lines, &self.headings, a + 1, a + 1, self.compact);
            if range_within_limits(lines, a, a) && fits(&block, self.max_chars, self.max_tokens) {
                self.push_choice(scores, a, a, block);
                return true;
            }
        }
        false
    }
}

fn select_windows(
    lines: &[&str],
    headings: Vec<usize>,
    scores: &[u32],
    candidates: &[(usize, usize, u32)],
    max_chars: usize,
    max_tokens: u64,
) -> Vec<WindowChoice> {
    // Rank candidates by their strongest matching line, then total score, so a
    // long index block repeating a version number cannot crowd out a specific
    // multi-keyword answer section.
    let mut ordered: Vec<(usize, usize, u32, u32)> = candidates
        .iter()
        .map(|(s, e, total)| {
            let peak = scores[*s..=*e].iter().copied().max().unwrap_or(0);
            (*s, *e, peak, *total)
        })
        .collect();
    ordered.sort_by(|a, b| b.2.cmp(&a.2).then(b.3.cmp(&a.3)).then(a.0.cmp(&b.0)));

    let mut state = SelectorState {
        chosen: Vec::new(),
        headings,
        rem_chars: max_chars,
        rem_tokens: max_tokens,
        compact: max_tokens < 400 || max_chars < 1_600,
        max_chars,
        max_tokens,
    };
    let mut failed: Vec<Vec<usize>> = vec![Vec::new(); ordered.len()];
    let mut cand_counts = vec![0usize; ordered.len()];

    for round in 0..6 {
        if state.chosen.len() >= 6 || (round > 0 && (state.rem_chars == 0 || state.rem_tokens == 0))
        {
            break;
        }
        let mut order: Vec<usize> = (0..ordered.len()).collect();
        order.sort_by_key(|ci| (cand_counts[*ci], *ci));
        let mut progressed = false;
        for ci in order {
            if state.chosen.len() >= 6 {
                break;
            }
            let (s, e, _, _) = ordered[ci];
            for _ in 0..4 {
                let Some(a) = pick_anchor(scores, s, e, &state.chosen, &failed[ci]) else {
                    break;
                };
                let bounds = bounds_around_anchor(a, s, e, &state.chosen);
                let cap = if round == 0 {
                    let remaining_first = cand_counts.iter().filter(|n| **n == 0).count().max(1);
                    (
                        (state.rem_chars / remaining_first).max(1),
                        (state.rem_tokens / remaining_first as u64).max(1),
                    )
                } else {
                    (state.rem_chars, state.rem_tokens)
                };
                if state.try_round_window(lines, scores, bounds, cap, a, round == 0) {
                    cand_counts[ci] += 1;
                    progressed = true;
                    break;
                }
                failed[ci].push(a);
            }
        }
        if !progressed {
            break;
        }
    }

    let mut chosen = state.chosen;
    chosen.sort_by_key(|w| w.start);
    while !chosen.is_empty() {
        let blocks: Vec<String> = chosen.iter().map(|w| w.block.clone()).collect();
        if fits(&blocks.join("\n\n"), max_chars, max_tokens) {
            return chosen;
        }
        let drop_idx = chosen
            .iter()
            .enumerate()
            .min_by_key(|(idx, w)| (w.score, *idx))
            .map(|(idx, _)| idx)
            .unwrap_or(0);
        chosen.remove(drop_idx);
    }
    chosen
}

pub(super) fn relevant_excerpts(
    lines: &[&str],
    prompt: &str,
    max_chars: usize,
    max_tokens: u64,
) -> RelevanceResult {
    let terms = extract_terms(prompt);
    let has_terms = !terms.is_empty();
    let suggested_grep = suggested_grep(&terms);
    if lines.is_empty() || max_chars == 0 || max_tokens == 0 || terms.is_empty() {
        return RelevanceResult {
            windows: Vec::new(),
            rendered: String::new(),
            matched: false,
            has_terms,
            suggested_grep,
        };
    }
    let lower_lines: Vec<String> = lines.iter().map(|l| l.to_lowercase()).collect();
    let scores: Vec<u32> = lower_lines
        .iter()
        .map(|line| {
            terms
                .iter()
                .filter(|(t, _)| contains_term(line, t))
                .map(|(_, w)| *w)
                .sum()
        })
        .collect();
    let matched = scores.iter().any(|s| *s > 0);
    if !matched {
        return RelevanceResult {
            windows: Vec::new(),
            rendered: String::new(),
            matched,
            has_terms,
            suggested_grep,
        };
    }
    let candidates = build_candidates(lines, &scores);
    // Precompute each line's nearest heading at-or-before it once so rendering a
    // window is O(1) instead of rescanning the whole prefix on every growth step.
    let mut headings = Vec::new();
    if max_tokens >= 400 && max_chars >= 1_600 {
        headings.reserve_exact(lines.len());
        let mut last = usize::MAX;
        for (i, line) in lines.iter().enumerate() {
            if heading_level(line).is_some() {
                last = i;
            }
            headings.push(last);
        }
    }
    let chosen = select_windows(lines, headings, &scores, &candidates, max_chars, max_tokens);
    let windows: Vec<(usize, usize)> = chosen.iter().map(|w| (w.start + 1, w.end + 1)).collect();
    let rendered = chosen
        .iter()
        .map(|w| w.block.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    RelevanceResult {
        windows,
        rendered,
        matched,
        has_terms,
        suggested_grep,
    }
}
