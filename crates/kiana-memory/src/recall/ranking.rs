use std::collections::{BTreeMap, HashMap, HashSet};

use super::RecallCandidate;

const FIELD_COUNT: usize = 4;
// Field order: name, description, relative path, body.
const FIELD_WEIGHTS: [f64; FIELD_COUNT] = [3.0, 2.0, 1.0, 1.0];
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;
// Generic measure suffixes often appear in several unrelated policies. They still
// help tie-break, but cannot outweigh the subject of the query.
const GENERIC_MEASURE_FACTOR: f64 = 0.2;
// Synonym expansions are slightly discounted so an exact wording beats its paraphrase.
const EXPANSION_WEIGHT_FACTOR: f64 = 0.8;
// An opposite upper/lower limit is much less relevant than a matching polarity.
const OPPOSITE_DIRECTION_FACTOR: f64 = 0.15;

const GENERIC_MEASURE_TERMS: &[&str] = &[
    "上限", "下限", "额度", "限额", "标准", "规定", "制度", "规则", "规范", "政策", "金额",
];

// Bounded, general-purpose everyday near-synonyms for frequent workplace subjects.
// These are query-time expansions only; nothing is written to disk. Users can also
// put their own wording in `name` or `description`, which always rank as exact hits.
const SYNONYM_GROUPS: &[&[&str]] = &[
    &["出差", "差旅"],
    &["住店", "住宿"],
    &["报销", "报账"],
    &["礼品", "礼物"],
    &["工资", "薪资", "薪酬"],
    &["电脑", "计算机"],
    &["考勤", "打卡"],
    &["宿舍", "寝室"],
];

const UPPER_MARKERS: &[&str] = &["上限", "最高", "封顶", "最多"];
const LOWER_MARKERS: &[&str] = &["下限", "最低", "起付", "不少于"];

struct QueryPlan {
    terms: HashMap<String, usize>,
    term_weights: Vec<f64>,
    expansion_terms: Vec<usize>,
    long_terms: Vec<(usize, String)>,
    subject_terms: HashSet<String>,
    query_upper: bool,
    query_lower: bool,
}

impl QueryPlan {
    fn build(query: &str) -> Self {
        let mut terms = HashMap::new();
        let mut term_weights = Vec::new();
        visit_tokens(query, |token| {
            if is_stop_word(token) {
                return;
            }
            let weight = base_term_weight(token);
            terms.entry(token.to_owned()).or_insert_with(|| {
                let index = term_weights.len();
                term_weights.push(weight);
                index
            });
        });
        let mut expansions = Vec::new();
        for group in SYNONYM_GROUPS {
            if group.iter().any(|member| query.contains(member)) {
                expansions.extend(group.iter().copied());
            }
        }
        let mut expansion_terms = Vec::new();
        let mut long_terms = Vec::new();
        for member in expansions {
            if terms.contains_key(member) {
                continue;
            }
            let index = term_weights.len();
            term_weights.push(token_weight(member) * EXPANSION_WEIGHT_FACTOR);
            expansion_terms.push(index);
            // The tokenizer emits at most CJK bigrams, so only longer CJK
            // expansion terms need the extra substring scan. Ordinary words
            // keep whole-token boundaries.
            if member.chars().count() > 2 && member.chars().any(is_cjk) {
                long_terms.push((index, member.to_owned()));
            }
            terms.insert(member.to_owned(), index);
        }
        let mut subject_query = query.to_owned();
        for &marker in UPPER_MARKERS
            .iter()
            .chain(LOWER_MARKERS)
            .chain(GENERIC_MEASURE_TERMS)
        {
            subject_query = subject_query.replace(marker, " ");
        }
        let mut subject_terms = HashSet::new();
        visit_tokens(&subject_query, |token| {
            let single_cjk = token.chars().count() == 1 && token.chars().any(is_cjk);
            if !is_stop_word(token) && !single_cjk {
                subject_terms.insert(token.to_owned());
            }
        });
        for group in SYNONYM_GROUPS {
            if group.iter().any(|member| query.contains(member)) {
                for &member in *group {
                    subject_terms.insert(member.to_owned());
                }
            }
        }
        let query_upper = UPPER_MARKERS.iter().any(|marker| query.contains(marker));
        let query_lower = LOWER_MARKERS.iter().any(|marker| query.contains(marker));
        Self {
            terms,
            term_weights,
            expansion_terms,
            long_terms,
            subject_terms,
            query_upper,
            query_lower,
        }
    }
}

struct DocumentMatches<'a> {
    candidate: &'a RecallCandidate,
    lengths: [usize; FIELD_COUNT],
    frequencies: BTreeMap<usize, [usize; FIELD_COUNT]>,
    path_bonus: f64,
    direction_factor: f64,
}

impl<'a> DocumentMatches<'a> {
    fn from_candidate(
        candidate: &'a RecallCandidate,
        body: &str,
        plan: &QueryPlan,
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
                if let Some(&term) = plan.terms.get(token) {
                    frequencies.entry(term).or_default()[field_index] += 1;
                }
            });
            for (index, term) in &plan.long_terms {
                let occurrences = text.matches(term.as_str()).count();
                if occurrences > 0 {
                    frequencies.entry(*index).or_default()[field_index] += occurrences;
                }
            }
        }
        // 有效旧名称并入名称字段的命中频率，但不增加名称长度，避免改变无别名条目的打分。
        for alias in &candidate.aliases {
            let text = alias.to_lowercase();
            visit_tokens(&text, |token| {
                if let Some(&term) = plan.terms.get(token) {
                    frequencies.entry(term).or_default()[0] += 1;
                }
            });
            for (index, term) in &plan.long_terms {
                let occurrences = text.matches(term.as_str()).count();
                if occurrences > 0 {
                    frequencies.entry(*index).or_default()[0] += occurrences;
                }
            }
        }
        let matching_paths = path_terms
            .iter()
            .filter(|term| fields[2].contains(**term))
            .count();
        let searchable_fields = [fields[0].as_str(), fields[1].as_str(), fields[3].as_str()];
        let doc_upper = searchable_fields
            .iter()
            .any(|&field| contains_associated_marker(field, UPPER_MARKERS, &plan.subject_terms));
        let doc_lower = searchable_fields
            .iter()
            .any(|&field| contains_associated_marker(field, LOWER_MARKERS, &plan.subject_terms));
        let opposite = (plan.query_lower && !plan.query_upper && doc_upper && !doc_lower)
            || (plan.query_upper && !plan.query_lower && doc_lower && !doc_upper);
        Self {
            candidate,
            lengths,
            frequencies,
            path_bonus: 3.0 * matching_paths as f64,
            direction_factor: if opposite {
                OPPOSITE_DIRECTION_FACTOR
            } else {
                1.0
            },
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
        (bm25 + self.path_bonus) * self.direction_factor
    }
}

/// 查询实际命中旧名称、且没有命中当前名称或正文时，返回命中的旧名称。
pub(super) fn matched_alias(
    query: &str,
    name: &str,
    body: &str,
    aliases: &[String],
) -> Option<String> {
    if aliases.is_empty() {
        return None;
    }
    let query = query.to_lowercase();
    let plan = QueryPlan::build(&query);
    if plan.terms.is_empty() {
        return None;
    }
    let matches = |text: &str| {
        let text = text.to_lowercase();
        let mut matched = false;
        visit_tokens(&text, |token| {
            if plan.terms.contains_key(token) {
                matched = true;
            }
        });
        matched
            || plan
                .long_terms
                .iter()
                .any(|(_, term)| text.contains(term.as_str()))
    };
    if matches(name) || matches(body) {
        return None;
    }
    aliases
        .iter()
        .find(|alias| matches(alias.as_str()))
        .cloned()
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
    rank_documents(query, candidates, max, true)
}

// The offline paired replay changes only this prioritization step.
pub(super) fn rank_documents<'a>(
    query: &str,
    candidates: impl Iterator<Item = (&'a RecallCandidate, String)>,
    max: usize,
    complement: bool,
) -> Vec<(String, f64)> {
    // O(候选数 × 查询词数)：候选扫描上限默认 200（scan_max_files），扩展组固定且很小。
    let query = query.to_lowercase();
    let mut plan = QueryPlan::build(&query);
    let path_terms: Vec<_> = query
        .split_whitespace()
        .filter(|term| term.contains('/'))
        .map(|term| term.trim_matches('/'))
        .filter(|term| !term.is_empty())
        .collect();
    if max == 0 || (plan.terms.is_empty() && path_terms.is_empty()) {
        return Vec::new();
    }

    let mut document_frequencies = vec![0; plan.term_weights.len()];
    let mut total_lengths = [0; FIELD_COUNT];
    let documents: Vec<_> = candidates
        .map(|(candidate, body)| {
            let document = DocumentMatches::from_candidate(candidate, &body, &plan, &path_terms);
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
    for (weight, &count) in plan.term_weights.iter_mut().zip(&document_frequencies) {
        let count = f64::from(count);
        let inverse_document_frequency = ((total_documents - count + 0.5) / (count + 0.5)).ln_1p();
        *weight *= inverse_document_frequency;
    }
    let covered_original: f64 = plan
        .term_weights
        .iter()
        .zip(&document_frequencies)
        .map(|(weight, &count)| if count > 0 { *weight } else { 0.0 })
        .sum();
    if covered_original <= 0.0 {
        // No term matched anywhere. Explicit path queries can still score, but
        // unrelated term matches must not add noise to their path bonus.
        if !documents.iter().any(|document| document.path_bonus > 0.0) {
            return Vec::new();
        }
        plan.term_weights.fill(0.0);
    }
    for (term, &index) in &plan.terms {
        let absent = document_frequencies[index] == 0;
        if absent || GENERIC_MEASURE_TERMS.contains(&term.as_str()) {
            plan.term_weights[index] *= GENERIC_MEASURE_FACTOR;
        }
    }
    let scored: Vec<_> = documents
        .into_iter()
        .map(|document| {
            (
                document.score(&plan.term_weights, average_lengths),
                document.candidate,
                document.frequencies.keys().copied().collect::<Vec<_>>(),
            )
        })
        .filter(|(score, _, _)| *score > 0.0)
        .collect();
    let mut ordered = scored;
    ordered.sort_by(|(a, left, _), (b, right, _)| {
        b.total_cmp(a)
            .then_with(|| right.mtime_ms.cmp(&left.mtime_ms))
            .then_with(|| left.id.cmp(&right.id))
    });
    if complement && ordered.len() > 1 {
        // A term absent from the entire pool cannot be recovered by changing order.
        // Synonym expansions also must not earn missing-fact coverage credit.
        for &index in &plan.expansion_terms {
            plan.term_weights[index] = 0.0;
        }
        for (weight, count) in plan.term_weights.iter_mut().zip(document_frequencies) {
            if count == 0 {
                *weight = 0.0;
            }
        }
        prefer_missing_terms(&mut ordered, &plan.term_weights, max);
    }
    ordered
        .into_iter()
        .take(max)
        .map(|(score, item, _)| (item.id.clone(), score))
        .collect()
}

/// Keep the strongest hit. Only a match for a still missing query term can
/// promote a second source. Ties, ambiguous single terms and exhausted
/// coverage retain the original ranking, including contradictory evidence.
fn prefer_missing_terms(
    documents: &mut [(f64, &RecallCandidate, Vec<usize>)],
    weights: &[f64],
    max: usize,
) {
    let peak = documents[0].0;
    let mut covered = HashSet::<usize>::new();
    for position in 1..documents.len().min(max) {
        covered.extend(documents[position - 1].2.iter().copied());
        let remaining: f64 = weights
            .iter()
            .enumerate()
            .filter(|(term, _)| !covered.contains(term))
            .map(|(_, weight)| weight)
            .sum();
        if remaining <= 0.0 {
            break;
        }
        let mut best = position;
        let mut score = 0.0;
        for (index, (base, _, terms)) in documents.iter().enumerate().skip(position) {
            let gain = terms
                .iter()
                .filter(|term| !covered.contains(*term))
                .map(|term| weights[*term])
                .sum::<f64>()
                / remaining;
            let value = base + peak * 0.5 * gain;
            if value > score {
                best = index;
                score = value;
            }
        }
        // Keep the base order of all remaining alternatives.
        documents[position..=best].rotate_right(1);
    }
}

fn contains_associated_marker(
    text: &str,
    markers: &[&str],
    subject_terms: &HashSet<String>,
) -> bool {
    if subject_terms.is_empty() {
        return false;
    }
    text.split(is_clause_break).any(|clause| {
        markers.iter().any(|marker| clause.contains(*marker))
            && mentions_subject(clause, subject_terms)
    })
}

fn mentions_subject(clause: &str, subject_terms: &HashSet<String>) -> bool {
    let mut matched = false;
    visit_tokens(clause, |token| {
        if subject_terms.contains(token) {
            matched = true;
        }
    });
    matched
        || subject_terms.iter().any(|term| {
            term.chars().count() > 2 && term.chars().any(is_cjk) && clause.contains(term.as_str())
        })
}

fn is_clause_break(ch: char) -> bool {
    matches!(
        ch,
        '\n' | '\r'
            | '\t'
            | '，'
            | '。'
            | '；'
            | '：'
            | ','
            | '.'
            | ';'
            | ':'
            | '!'
            | '?'
            | '！'
            | '？'
    )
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

fn base_term_weight(token: &str) -> f64 {
    let weight = token_weight(token);
    if GENERIC_MEASURE_TERMS.contains(&token) {
        weight * GENERIC_MEASURE_FACTOR
    } else {
        weight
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

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(id: &str, name: &str) -> RecallCandidate {
        RecallCandidate {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            mtype: None,
            relative_path: format!("{id}.md"),
            mtime_ms: 1,
            age_days: 0,
            aliases: Vec::new(),
        }
    }

    #[test]
    fn fills_a_remaining_query_fact_before_redundant_matches() {
        let pool: [(RecallCandidate, String); 5] = [
            (
                candidate("db-a", "database version"),
                "test database version".into(),
            ),
            (
                candidate("db-b", "database version"),
                "test database version".into(),
            ),
            (
                candidate("db-c", "database version"),
                "test database version".into(),
            ),
            (
                candidate("db-d", "database version"),
                "test database version".into(),
            ),
            (
                candidate("mail", "test email policy"),
                "test email policy".into(),
            ),
        ];
        let selected = select_scored(
            "test database version email policy",
            pool.iter()
                .map(|(candidate, body)| (candidate, body.clone())),
            2,
        );
        let ids: Vec<_> = selected.into_iter().map(|(id, _)| id).collect();
        assert!(ids.contains(&"db-a".to_owned()));
        assert!(ids.contains(&"mail".to_owned()));
    }

    #[test]
    fn keeps_base_relevance_when_no_uncovered_query_term_remains() {
        let pool: [(RecallCandidate, String); 2] = [
            (
                candidate("strong", "database version"),
                "test database version".into(),
            ),
            (candidate("weak", "database"), "test database".into()),
        ];
        let selected = select_scored(
            "test database version",
            pool.iter()
                .map(|(candidate, body)| (candidate, body.clone())),
            2,
        );
        assert_eq!(selected[0].0, "strong");
    }

    #[test]
    fn single_term_ties_still_prefer_newest_then_stable_id() {
        let mut older = candidate("a", "release");
        let current = candidate("b", "release");
        let alternative = candidate("c", "release");
        older.mtime_ms = 0;
        let result = select(
            "release",
            [&older, &alternative, &current]
                .into_iter()
                .map(|entry| (entry, String::new())),
            3,
        );
        assert_eq!(result, ["b", "c", "a"]);
    }

    #[test]
    fn english_words_match_on_token_boundaries_not_substrings() {
        let notes = candidate("notes", "工作笔记");
        let trusted = candidate("trusted", "Trusted contacts");
        let pool = [
            (notes, "I use Rust daily.".to_owned()),
            (trusted, String::new()),
        ];
        let selected = select_scored(
            "rust",
            pool.iter()
                .map(|(candidate, body)| (candidate, body.clone())),
            2,
        );
        let ids: Vec<_> = selected.into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, ["notes"]);
    }

    #[test]
    fn path_only_query_with_stop_word_components_keeps_path_matches() {
        let mut policy = candidate("policy", "Policy");
        policy.relative_path = "a/policy.md".into();
        let other = candidate("other", "Other");
        let pool = [(policy, String::new()), (other, String::new())];
        let selected = select_scored(
            "/a/",
            pool.iter()
                .map(|(candidate, body)| (candidate, body.clone())),
            5,
        );
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].0, "policy");
        assert!((selected[0].1 - 3.0).abs() < f64::EPSILON);
    }

    #[test]
    fn synonym_expansion_does_not_earn_missing_fact_coverage() {
        let process = candidate("process", "出差报销流程");
        let invoice = candidate("invoice", "出差报销发票");
        let trip = candidate("trip", "差旅安排");
        let pool = [
            (process, String::new()),
            (invoice, String::new()),
            (trip, String::new()),
        ];
        let selected = select_scored(
            "出差报销",
            pool.iter()
                .map(|(candidate, body)| (candidate, body.clone())),
            2,
        );
        let ids: Vec<_> = selected.into_iter().map(|(id, _)| id).collect();
        assert!(ids.contains(&"process".to_owned()));
        assert!(ids.contains(&"invoice".to_owned()));
        assert!(!ids.contains(&"trip".to_owned()));
    }
}
