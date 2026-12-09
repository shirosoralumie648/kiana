use std::collections::{BTreeMap, HashMap};

use super::RecallCandidate;

const FIELD_COUNT: usize = 4;
// Field order: name, description, relative path, body.
const FIELD_WEIGHTS: [f64; FIELD_COUNT] = [3.0, 2.0, 1.0, 1.0];
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;

struct DocumentMatches<'a> {
    candidate: &'a RecallCandidate,
    lengths: [usize; FIELD_COUNT],
    frequencies: BTreeMap<usize, [usize; FIELD_COUNT]>,
    path_bonus: f64,
}

impl<'a> DocumentMatches<'a> {
    fn from_candidate(
        candidate: &'a RecallCandidate,
        body: &str,
        query_terms: &HashMap<&str, usize>,
        path_terms: &[&str],
    ) -> Self {
        let mut lengths = [0; FIELD_COUNT];
        let mut frequencies = BTreeMap::<usize, [usize; FIELD_COUNT]>::new();
        let path = candidate.relative_path.to_lowercase();
        let fields = [
            candidate.name.to_lowercase(),
            candidate.description.to_lowercase(),
            path,
            body.to_lowercase(),
        ];
        for (field_index, text) in fields.iter().enumerate() {
            visit_tokens(text, |token| {
                lengths[field_index] += 1;
                if let Some(&term) = query_terms.get(token) {
                    frequencies.entry(term).or_default()[field_index] += 1;
                }
            });
        }
        let matching_paths = path_terms
            .iter()
            .filter(|term| fields[2].contains(**term))
            .count();
        Self {
            candidate,
            lengths,
            frequencies,
            path_bonus: 3.0 * matching_paths as f64,
        }
    }

    fn score(&self, term_weights: &[f64], average_lengths: [f64; FIELD_COUNT]) -> f64 {
        let normalized_weights = std::array::from_fn::<_, FIELD_COUNT, _>(|field| {
            let length_ratio = self.lengths[field] as f64 / average_lengths[field];
            FIELD_WEIGHTS[field] / (1.0 - BM25_B + BM25_B * length_ratio)
        });
        let bm25 = self
            .frequencies
            .iter()
            .map(|(&term, frequencies)| {
                let frequency: f64 = frequencies
                    .iter()
                    .zip(normalized_weights)
                    .map(|(&frequency, weight)| frequency as f64 * weight)
                    .sum();
                term_weights[term] * (frequency * (BM25_K1 + 1.0)) / (frequency + BM25_K1)
            })
            .sum::<f64>();
        bm25 + self.path_bonus
    }
}

pub(super) fn select<'a>(
    query: &str,
    candidates: impl Iterator<Item = (&'a RecallCandidate, String)>,
    max: usize,
) -> Vec<String> {
    select_scored(query, candidates, max)
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

pub(super) fn select_scored<'a>(
    query: &str,
    candidates: impl Iterator<Item = (&'a RecallCandidate, String)>,
    max: usize,
) -> Vec<(String, f64)> {
    let query = query.to_lowercase();
    let mut terms = HashMap::new();
    let mut term_weights = Vec::new();
    visit_tokens(&query, |token| {
        if is_stop_word(token) {
            return;
        }
        terms.entry(token).or_insert_with(|| {
            let index = term_weights.len();
            term_weights.push(token_weight(token));
            index
        });
    });
    let path_terms: Vec<_> = query
        .split_whitespace()
        .filter(|term| term.contains('/'))
        .map(|term| term.trim_matches('/'))
        .filter(|term| !term.is_empty())
        .collect();
    if max == 0 || (terms.is_empty() && path_terms.is_empty()) {
        return Vec::new();
    }

    let mut document_frequencies = vec![0; terms.len()];
    let mut total_lengths = [0; FIELD_COUNT];
    let documents: Vec<_> = candidates
        .map(|(candidate, body)| {
            let document = DocumentMatches::from_candidate(candidate, &body, &terms, &path_terms);
            for &term in document.frequencies.keys() {
                document_frequencies[term] += 1;
            }
            for (total, length) in total_lengths.iter_mut().zip(document.lengths) {
                *total += length;
            }
            document
        })
        .collect();
    if documents.is_empty() {
        return Vec::new();
    }

    let total_documents = documents.len() as f64;
    let average_lengths = total_lengths.map(|length| (length as f64 / total_documents).max(1.0));
    for (weight, count) in term_weights.iter_mut().zip(document_frequencies) {
        let count = f64::from(count);
        let inverse_document_frequency = ((total_documents - count + 0.5) / (count + 0.5)).ln_1p();
        *weight *= inverse_document_frequency;
    }
    let mut scored: Vec<_> = documents
        .into_iter()
        .map(|document| {
            (
                document.score(&term_weights, average_lengths),
                document.candidate,
            )
        })
        .filter(|(score, _)| *score > 0.0)
        .collect();
    scored.sort_by(|(left_score, left), (right_score, right)| {
        right_score
            .total_cmp(left_score)
            .then_with(|| right.mtime_ms.cmp(&left.mtime_ms))
            .then_with(|| left.id.cmp(&right.id))
    });
    scored
        .into_iter()
        .take(max)
        .map(|(score, candidate)| (candidate.id.clone(), score))
        .collect()
}

/// Emit Unicode words and CJK characters with adjacent bigrams, without copying token text.
fn visit_tokens<'a>(text: &'a str, mut visit: impl FnMut(&'a str)) {
    let mut word_start = None;
    let mut previous_cjk = None;
    for (start, ch) in text.char_indices() {
        let alphanumeric = ch.is_alphanumeric();
        let cjk = alphanumeric && is_cjk(ch);
        if alphanumeric && !cjk {
            word_start.get_or_insert(start);
        } else if let Some(word_start) = word_start.take() {
            visit(&text[word_start..start]);
        }
        if cjk {
            let end = start + ch.len_utf8();
            visit(&text[start..end]);
            if let Some(previous) = previous_cjk {
                visit(&text[previous..end]);
            }
            previous_cjk = Some(start);
        } else {
            previous_cjk = None;
        }
    }
    if let Some(start) = word_start {
        visit(&text[start..]);
    }
}

pub(super) fn is_cjk(ch: char) -> bool {
    matches!(
        ch,
        '\u{1100}'..='\u{11ff}' // Hangul Jamo
            | '\u{3040}'..='\u{312f}' // Hiragana, Katakana and Bopomofo
            | '\u{3130}'..='\u{318f}' // Hangul Compatibility Jamo
            | '\u{31a0}'..='\u{31bf}' // Bopomofo Extended
            | '\u{31f0}'..='\u{31ff}' // Katakana Phonetic Extensions
            | '\u{3400}'..='\u{4dbf}' // Han Extension A
            | '\u{4e00}'..='\u{9fff}' // Han
            | '\u{a960}'..='\u{a97f}' // Hangul Jamo Extended-A
            | '\u{ac00}'..='\u{d7ff}' // Hangul Syllables and Jamo Extended-B
            | '\u{f900}'..='\u{faff}' // Compatibility Ideographs
            | '\u{ff66}'..='\u{ff9f}' // Halfwidth Katakana
            | '\u{1aff0}'..='\u{1b16f}' // Kana Supplement and Extended
            | '\u{20000}'..='\u{2fa1f}' // Han Extensions and Compatibility Supplement
            | '\u{30000}'..='\u{3347f}' // Han Extensions G–J
            | '々' | '〇' | '〻'
    )
}

fn token_weight(token: &str) -> f64 {
    let mut chars = token.chars();
    if chars.next().is_some_and(is_cjk) {
        if chars.next().is_some() { 2.0 } else { 0.35 }
    } else {
        1.0
    }
}

fn is_stop_word(token: &str) -> bool {
    matches!(
        token,
        "a" | "an"
            | "and"
            | "for"
            | "in"
            | "is"
            | "of"
            | "or"
            | "the"
            | "to"
            | "with"
            | "的"
            | "了"
            | "是"
            | "我"
            | "请"
            | "帮"
            | "吗"
            | "呢"
            | "吧"
            | "一下"
            | "请帮"
            | "帮我"
    )
}
