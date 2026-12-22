//! A bounded contiguous span of verbatim dialogue. Only literal query
//! matches start a result, while nearby explanations can extend its bounds.
use super::Turn;
use std::collections::BTreeSet;
use std::ops::Range;

pub(super) const BUDGET: usize = 768;
const MAX_TURNS: usize = 5;

fn terms(query: &str) -> BTreeSet<String> {
    let mut words = BTreeSet::new();
    let q = query.to_lowercase();
    for word in q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
    {
        if word.is_ascii() {
            if word.len() > 1
                && !matches!(
                    word,
                    "the"
                        | "it"
                        | "of"
                        | "and"
                        | "or"
                        | "for"
                        | "when"
                        | "why"
                        | "did"
                        | "what"
                        | "was"
                        | "is"
                        | "we"
                        | "to"
                        | "how"
                        | "do"
                        | "our"
                        | "are"
                        | "this"
                        | "you"
                )
            {
                words.insert(word.to_owned());
            }
        } else {
            let chars: Vec<_> = word.chars().collect();
            for pair in chars.windows(2) {
                let term: String = pair.iter().collect();
                if !matches!(
                    term.as_str(),
                    "为什么"
                        | "什么"
                        | "为什"
                        | "请问"
                        | "怎么"
                        | "是否"
                        | "那个"
                        | "我们"
                        | "当时"
                        | "可以"
                        | "之前"
                ) {
                    words.insert(term);
                }
            }
        }
    }
    words
}

fn causal(text: &str) -> bool {
    [
        "因为",
        "原因",
        "阻塞",
        "推迟",
        "改到",
        "更正",
        "延期",
        "改为",
        "决定",
        "修正",
        "because",
        "blocked",
        "instead",
        "postponed",
        "corrected",
        "correction:",
        "moved to",
        "decision:",
    ]
    .iter()
    .any(|cue| text.contains(cue))
}

pub(super) fn span(turns: &[Turn], query: &str, budget: usize) -> Option<Range<usize>> {
    let keywords = terms(query);
    if keywords.is_empty() {
        return None;
    }
    let scores: Vec<_> = turns
        .iter()
        .map(|turn| {
            let text = turn.text.to_lowercase();
            let hits = keywords
                .iter()
                .filter(|w| text.contains(w.as_str()))
                .collect::<Vec<_>>();
            (hits, causal(&text), turn.tokens())
        })
        .collect();
    let mut best = None;
    let mut best_score = 0i64;
    for start in 0..turns.len() {
        let mut matched = BTreeSet::new();
        let mut total = 0;
        let mut supporting = 0;
        for (i, (hits, cue, cost)) in scores.iter().enumerate().skip(start).take(MAX_TURNS) {
            total += cost;
            if total > budget {
                break;
            }
            matched.extend(hits.iter().copied());
            supporting += match (hits.is_empty(), cue) {
                (false, true) => 6,
                (false, false) => 3,
                (true, true) => 3,
                (true, false) => -2,
            };
            if matched.is_empty() {
                continue;
            }
            let score = matched.len() as i64 * 12 + supporting;
            if score >= best_score {
                best_score = score;
                best = Some(start..i + 1);
            }
        }
    }
    best
}

#[cfg(test)]
pub(super) fn fixed(turns: &[Turn], query: &str, budget: usize) -> Option<Range<usize>> {
    let keywords = terms(query);
    let center = turns
        .iter()
        .position(|t| keywords.iter().any(|k| t.text.to_lowercase().contains(k)))?;
    let mut range = center.saturating_sub(2)..turns.len().min(center + 3);
    while turns[range.clone()].iter().map(Turn::tokens).sum::<usize>() > budget {
        if range.start == center && range.end == center + 1 {
            return None;
        }
        if center - range.start > range.end - center - 1 {
            range.start += 1;
        } else {
            range.end -= 1;
        }
    }
    Some(range)
}
