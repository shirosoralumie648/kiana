//! 分享前的敏感内容扫描器。

use std::sync::LazyLock;

use regex::Regex;

use super::{
    Kind, REDACTED, custom_home_patterns, is_cjk_punctuation, known_secrets, next_replacement,
};

/// 分享前扫描到的敏感内容类别。
///
/// 重叠的候选按 `Secret > EnvContent > Email > Phone > LocalPath` 的优先级合并。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
pub enum SensitiveKind {
    /// 密钥、令牌或凭据赋值。
    Secret,
    /// `.env` 风格的 `KEY=value` 行（只遮 value）。
    EnvContent,
    /// 邮箱地址。
    Email,
    /// 电话号码。
    Phone,
    /// 本地路径（含 `~/`、`/home/`、`/Users/`、`C:\Users\` 与当前目录）。
    LocalPath,
}

impl SensitiveKind {
    fn priority(self) -> u8 {
        match self {
            SensitiveKind::Secret => 0,
            SensitiveKind::EnvContent => 1,
            SensitiveKind::Email => 2,
            SensitiveKind::Phone => 3,
            SensitiveKind::LocalPath => 4,
        }
    }
}

/// 文本中的一处敏感片段。`start`/`end` 是字节偏移，`occurrence_id` 从 1 开始按出现顺序编号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SensitiveFinding {
    pub start: usize,
    pub end: usize,
    pub kind: SensitiveKind,
    pub occurrence_id: usize,
}

/// 扫描敏感内容时用到的上下文。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanContext {
    /// 用户主目录（如 `/home/alice`）。
    pub home_dir: Option<String>,
    /// 当前工作目录。
    pub cwd: Option<String>,
}

/// 扫描文本中的敏感内容，返回按出现顺序编号、互不重叠的片段。
pub fn scan_sensitive(text: &str, context: &ScanContext) -> Vec<SensitiveFinding> {
    let mut candidates = Vec::new();
    for (start, end) in secret_scan_spans(text) {
        candidates.push((start, end, SensitiveKind::Secret));
    }
    for (start, end) in env_content_spans(text) {
        candidates.push((start, end, SensitiveKind::EnvContent));
    }
    for (start, end) in email_spans(text) {
        candidates.push((start, end, SensitiveKind::Email));
    }
    for (start, end) in phone_spans(text) {
        candidates.push((start, end, SensitiveKind::Phone));
    }
    for (start, end) in local_path_spans(text, context) {
        candidates.push((start, end, SensitiveKind::LocalPath));
    }
    merge_sensitive_candidates(candidates)
}

fn secret_scan_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = crate::artifact_store::secret_pattern_spans(text);
    spans.extend(credential_scan_spans(text));
    spans
}

fn credential_scan_spans(text: &str) -> Vec<(usize, usize)> {
    let known = known_secrets(&[]);
    let homes = custom_home_patterns(&[]);
    let mut spans = Vec::new();
    let mut offset = 0usize;
    let mut rest = text;
    let mut previous = None;
    while let Some(ch) = rest.chars().next() {
        if let Some(tail) = rest.strip_prefix(REDACTED) {
            offset += REDACTED.len();
            rest = tail;
            previous = Some(']');
            continue;
        }
        if let Some(replacement) = next_replacement(rest, previous, &known, &homes, true)
            && replacement.end > 0
        {
            if !matches!(replacement.kind, Kind::Home) {
                spans.push((offset + replacement.start, offset + replacement.end));
            }
            offset += replacement.end;
            rest = &rest[replacement.end..];
            previous = None;
            continue;
        }
        offset += ch.len_utf8();
        rest = &rest[ch.len_utf8()..];
        previous = Some(ch);
    }
    spans
}

static EMAIL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[a-z0-9._%+\-]+@(?:[a-z0-9\-]+\.)+[a-z]{2,}").expect("email regex")
});

fn email_spans(text: &str) -> Vec<(usize, usize)> {
    EMAIL_RE
        .find_iter(text)
        .filter(|matched| email_boundary_ok(text, matched.start(), matched.end()))
        .filter(|matched| email_shape_ok(matched.as_str()))
        .map(|matched| (matched.start(), matched.end()))
        .collect()
}

fn email_boundary_ok(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    let blocked_before =
        |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '+' | '-' | '%');
    let blocked_after =
        |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '+' | '-' | '%');
    !before.is_some_and(blocked_before) && !after.is_some_and(blocked_after)
}

fn email_shape_ok(candidate: &str) -> bool {
    let Some((local, domain)) = candidate.split_once('@') else {
        return false;
    };
    if local.is_empty() || local.starts_with('.') || local.ends_with('.') || local.contains("..") {
        return false;
    }
    if domain.contains("..") || domain.starts_with('.') || domain.ends_with('.') {
        return false;
    }
    domain
        .rsplit('.')
        .next()
        .is_some_and(|last| last.len() >= 2 && last.chars().all(|ch| ch.is_ascii_alphabetic()))
}

static PHONE_CANDIDATE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\+?\d[\d \t().\-]{5,}\d").expect("phone regex"));

fn phone_spans(text: &str) -> Vec<(usize, usize)> {
    PHONE_CANDIDATE_RE
        .find_iter(text)
        .filter(|matched| phone_boundary_ok(text, matched.start(), matched.end()))
        .filter(|matched| phone_shape_ok(text, matched.start(), matched.end()))
        .map(|matched| (matched.start(), matched.end()))
        .collect()
}

fn phone_boundary_ok(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    let blocked_before =
        |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '+' | '-' | '.');
    let blocked_after = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '+' | '-');
    !before.is_some_and(blocked_before) && !after.is_some_and(blocked_after)
}

fn phone_shape_ok(text: &str, start: usize, end: usize) -> bool {
    let candidate = &text[start..end];
    let digits = candidate.chars().filter(|ch| ch.is_ascii_digit()).count();
    if !(7..=15).contains(&digits) {
        return false;
    }
    if is_date_like(candidate) || is_ipv4_like(candidate) || is_decimal_like(candidate) {
        return false;
    }
    let groups: Vec<&str> = candidate.split_whitespace().collect();
    if groups.len() > 1
        && groups
            .iter()
            .skip(1)
            .any(|group| group.chars().filter(|ch| ch.is_ascii_digit()).count() < 2)
    {
        return false;
    }
    let separated = candidate
        .chars()
        .any(|ch| matches!(ch, '+' | '(' | ')' | '-' | '.' | ' ' | '\t'));
    separated || is_mainland_mobile(candidate) || phone_context_ok(text, start, end)
}

fn is_mainland_mobile(candidate: &str) -> bool {
    candidate.len() == 11
        && candidate.starts_with('1')
        && candidate
            .as_bytes()
            .get(1)
            .is_some_and(|byte| (b'3'..=b'9').contains(byte))
        && candidate.chars().all(|ch| ch.is_ascii_digit())
}

fn phone_context_ok(text: &str, start: usize, end: usize) -> bool {
    const WORDS: [&str; 12] = [
        "phone", "tel", "mobile", "cell", "call", "contact", "whatsapp", "号码", "电话", "手机",
        "联系", "拨打",
    ];
    let before: String = text[..start]
        .chars()
        .rev()
        .take(24)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let after: String = text[end..].chars().take(24).collect();
    let window = format!("{before}{after}").to_lowercase();
    WORDS.iter().any(|word| window.contains(word))
}

fn is_date_like(candidate: &str) -> bool {
    for separator in ['-', '.', '/'] {
        if !candidate.contains(separator) {
            continue;
        }
        let parts: Vec<&str> = candidate.split(separator).collect();
        if parts.len() == 3
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
        {
            let lengths: Vec<usize> = parts.iter().map(|part| part.len()).collect();
            let date = (lengths[0] == 4 && lengths[1] <= 2 && lengths[2] <= 2)
                || (lengths[0] <= 2 && lengths[1] <= 2 && lengths[2] == 4);
            if date {
                return true;
            }
        }
    }
    false
}

fn is_ipv4_like(candidate: &str) -> bool {
    let parts: Vec<&str> = candidate.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 3
                && part.chars().all(|ch| ch.is_ascii_digit())
                && part.parse::<u16>().is_ok_and(|value| value <= 255)
        })
}

fn is_decimal_like(candidate: &str) -> bool {
    let parts: Vec<&str> = candidate.split('.').collect();
    parts.len() == 2
        && !parts[0].is_empty()
        && !parts[1].is_empty()
        && parts
            .iter()
            .all(|part| part.chars().all(|ch| ch.is_ascii_digit()))
}

static LOCAL_PATH_PREFIX_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:~/|/home/|/Users/|/root/|/var/folders/|/private/var/folders/|/private/tmp/|/tmp/|[a-z]:[\\/]users[\\/])",
    )
    .expect("local path regex")
});

fn local_path_spans(text: &str, context: &ScanContext) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    for matched in LOCAL_PATH_PREFIX_RE.find_iter(text) {
        if !path_start_boundary_ok(text, matched.start()) {
            continue;
        }
        let end = path_token_end(text, matched.start());
        if end > matched.start() {
            spans.push((matched.start(), end));
        }
    }
    for pattern in [context.cwd.as_deref(), context.home_dir.as_deref()]
        .into_iter()
        .flatten()
    {
        let pattern = pattern.trim_end_matches(['/', '\\']);
        if pattern.len() < 2 {
            continue;
        }
        for (start, _) in text.match_indices(pattern) {
            if !path_start_boundary_ok(text, start) {
                continue;
            }
            let end = path_token_end(text, start);
            if end > start {
                spans.push((start, end));
            }
        }
    }
    spans
}

fn path_start_boundary_ok(text: &str, start: usize) -> bool {
    let before = text[..start].chars().next_back();
    !before.is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

fn path_token_end(text: &str, start: usize) -> usize {
    let mut end = start;
    for (offset, ch) in text[start..].char_indices() {
        if ch.is_whitespace()
            || ch.is_control()
            || is_cjk_punctuation(ch)
            || ch == '：'
            || matches!(
                ch,
                '"' | '\''
                    | '`'
                    | '<'
                    | '>'
                    | '|'
                    | ','
                    | ';'
                    | '!'
                    | '?'
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
            )
        {
            break;
        }
        end = start + offset + ch.len_utf8();
    }
    while end > start {
        let last = text[..end].chars().next_back().unwrap();
        if matches!(last, '.' | ',' | ';' | '!' | '?' | ')' | ']' | '}') {
            end -= last.len_utf8();
        } else {
            break;
        }
    }
    end
}

fn env_content_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut offset = 0usize;
    for raw in text.split_inclusive('\n') {
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some((start, end)) = env_value_span(line) {
            spans.push((offset + start, offset + end));
        }
        offset += raw.len();
    }
    spans
}

fn env_value_span(line: &str) -> Option<(usize, usize)> {
    let bytes = line.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() && matches!(bytes[index], b' ' | b'\t') {
        index += 1;
    }
    if index >= bytes.len() || bytes[index] == b'#' {
        return None;
    }
    let mut exported = false;
    if line[index..].starts_with("export")
        && bytes
            .get(index + 6)
            .is_some_and(|byte| matches!(byte, b' ' | b'\t'))
    {
        exported = true;
        index += 6;
        while index < bytes.len() && matches!(bytes[index], b' ' | b'\t') {
            index += 1;
        }
    }
    let key_start = index;
    if index >= bytes.len() || !(bytes[index].is_ascii_alphabetic() || bytes[index] == b'_') {
        return None;
    }
    index += 1;
    while index < bytes.len() && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_') {
        index += 1;
    }
    let key = &line[key_start..index];
    if key.len() < 2 {
        return None;
    }
    let env_like = key.contains('_') || key.bytes().all(|byte| !byte.is_ascii_lowercase());
    if !env_like && !exported {
        return None;
    }
    while index < bytes.len() && matches!(bytes[index], b' ' | b'\t') {
        index += 1;
    }
    if bytes.get(index) != Some(&b'=') {
        return None;
    }
    index += 1;
    while index < bytes.len() && matches!(bytes[index], b' ' | b'\t') {
        index += 1;
    }
    if index >= bytes.len() {
        return None;
    }
    let value_start = index;
    let value_end = env_value_end(line, value_start);
    (value_end > value_start).then_some((value_start, value_end))
}

fn env_value_end(line: &str, start: usize) -> usize {
    let rest = &line[start..];
    let first = rest.chars().next().unwrap();
    if first == '"' || first == '\'' {
        let mut escaped = false;
        for (offset, ch) in rest.char_indices().skip(1) {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == first {
                return start + offset + ch.len_utf8();
            }
        }
        return line.len();
    }
    let mut end = line.len();
    for (offset, ch) in rest.char_indices() {
        if ch == '#'
            && (offset == 0
                || rest[..offset]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_whitespace))
        {
            end = start + offset;
            break;
        }
    }
    let trimmed = line[..end].trim_end_matches([' ', '\t']);
    trimmed.len().max(start)
}

fn merge_sensitive_candidates(
    mut candidates: Vec<(usize, usize, SensitiveKind)>,
) -> Vec<SensitiveFinding> {
    candidates.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| right.1.cmp(&left.1))
            .then_with(|| left.2.priority().cmp(&right.2.priority()))
    });
    let mut merged: Vec<(usize, usize, SensitiveKind)> = Vec::new();
    for (start, end, kind) in candidates {
        if start >= end {
            continue;
        }
        if let Some(last) = merged.last_mut()
            && start < last.1
        {
            if end > last.1 {
                last.1 = end;
            }
            if kind.priority() < last.2.priority() {
                last.2 = kind;
            }
            continue;
        }
        merged.push((start, end, kind));
    }
    merged
        .into_iter()
        .enumerate()
        .map(|(index, (start, end, kind))| SensitiveFinding {
            start,
            end,
            kind,
            occurrence_id: index + 1,
        })
        .collect()
}
