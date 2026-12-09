//! Unicode and CJK tokenization shared by tool_search and Codemode.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

/// `STOP_WORDS`（逐字 21 项；TS 数组长度就是 21）。
static STOP_WORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    [
        "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "in", "is", "it", "of",
        "on", "or", "that", "the", "this", "to", "with",
    ]
    .into_iter()
    .collect()
});

/// 朴素的单数形式，让 `issues` 命中 `issue`、`searches` 命中 `search`。
///
/// TS 的 `term.length` / `term.slice` 都按 UTF-16 code unit 计算（ARCHITECTURE §4.6），因此
/// 这里也按 code unit 判长与截断。被去掉的后缀都是 ASCII，截断点必然落在码点边界上。
///
/// # 规则顺序与边界
///
/// 三条规则依次短路：`ies`（长度 > 4）、`ches|shes|sses|xes|zes`（长度 > 4）、单个 `s`
/// 但不是 `ss`（长度 > 3）。因此 `boxes`→`box`、`classes`→`class`，而 `status`→`statu`
/// （TS 的既有行为，本文件测试锁定；spec §2.15.3 的示例写成 `status`→`status`，与 TS 源码
/// 不符）。不规则复数不处理：`tickets` 不会匹配 `issues`，这是 `tests/tool_search.rs` 的
/// `returns_nothing_for_unknown_or_empty_queries` 锁定的 v1 限制。
///
/// 长度阈值按 UTF-16 code unit 计：`😀s` 的长度是 3，不满足 `> 3`，因此保持原样
/// （`stems_by_utf16_code_units` 锁定）。
pub fn stem(term: &str) -> String {
    let units: Vec<u16> = term.encode_utf16().collect();
    let length = units.len();
    let ends_with = |suffix: &str| {
        let suffix: Vec<u16> = suffix.encode_utf16().collect();
        length >= suffix.len() && units[length - suffix.len()..] == suffix[..]
    };
    if length > 4 && ends_with("ies") {
        return format!("{}y", utf16_slice(&units, 0, length - 3));
    }
    if length > 4
        && (ends_with("ches")
            || ends_with("shes")
            || ends_with("sses")
            || ends_with("xes")
            || ends_with("zes"))
    {
        return utf16_slice(&units, 0, length - 2);
    }
    if length > 3 && ends_with("s") && !ends_with("ss") {
        return utf16_slice(&units, 0, length - 1);
    }
    term.to_string()
}

/// 把 UTF-16 code unit 片段转回 `String`（截断点总在码点边界上）。
fn utf16_slice(units: &[u16], start: usize, end: usize) -> String {
    String::from_utf16_lossy(&units[start..end])
}

/// 切分 Unicode 单词和 CamelCase。CJK 保留单字及相邻双字，便于匹配长描述中的短查询。
pub fn tokenize(text: &str) -> Vec<String> {
    static LOWER_UPPER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"([a-z0-9])([A-Z])").expect("valid regex"));
    static ACRONYM: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"([A-Z]+)([A-Z][a-z])").expect("valid regex"));
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?P<cjk>[\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}\p{Bopomofo}]+)",
            r"|[[\p{Alphabetic}\p{M}\p{N}]--[\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}\p{Bopomofo}]]+",
        )).expect("valid token classes")
    });
    let spaced = LOWER_UPPER.replace_all(text, "$1 $2");
    let spaced = ACRONYM.replace_all(&spaced, "$1 $2");
    let lower = spaced.to_lowercase();
    let mut tokens = Vec::new();
    for capture in TOKENS.captures_iter(&lower) {
        let term = &capture[0];
        if capture.name("cjk").is_some() {
            let mut previous = None;
            for (start, ch) in term.char_indices() {
                let end = start + ch.len_utf8();
                tokens.push(term[start..end].to_owned());
                if let Some(previous) = previous {
                    tokens.push(term[previous..end].to_owned());
                }
                previous = Some(start);
            }
        } else if !STOP_WORDS.contains(term) {
            tokens.push(if term.is_ascii() {
                stem(term)
            } else {
                term.to_owned()
            });
        }
    }
    tokens
}
