//! Compiles query text and path filters for IDE search and replacement.

use std::str::FromStr;

use super::{IdeError, MAX_RESPONSE_BYTES, Span, response_limit};

// The slice cannot change dependencies. Use the Rust regex type already exposed by kiana-tui.
fn parse_like<T: FromStr>(source: &str, _: fn() -> &'static T) -> Result<T, IdeError> {
    source
        .parse()
        .map_err(|_| IdeError::invalid("Invalid search pattern"))
}

pub(super) fn content(
    q: &str,
    regex: bool,
    case_sensitive: bool,
) -> Result<impl Fn(&str) -> Result<Vec<Span>, IdeError>, IdeError> {
    let mut source = String::new();
    if !case_sensitive {
        source.push_str("(?i)");
    }
    if regex {
        source.push_str(q);
    } else {
        for ch in q.chars() {
            literal(&mut source, ch);
        }
    }
    let regex = parse_like(&source, kiana_core::punctuation_regex)?;
    Ok(move |line: &str| {
        let mut spans = Vec::new();
        for hit in regex.find_iter(line) {
            if spans.len() >= MAX_RESPONSE_BYTES / 32 {
                return Err(response_limit());
            }
            spans.push(Span {
                start: hit.start(),
                end: hit.end(),
            });
        }
        Ok(spans)
    })
}

pub(super) type PathMatcher = Box<dyn Fn(&str) -> bool>;

pub(super) fn glob(pattern: &str, gitignore: bool) -> Result<PathMatcher, IdeError> {
    let unanchored = !pattern.contains('/');
    let pattern = pattern.strip_prefix('/').unwrap_or(pattern);
    let mut source = String::from(if unanchored { "(?:^|/)" } else { "^" });
    let mut chars = pattern.chars().peekable();
    let mut previous = None;
    let mut braces = 0usize;
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => literal(
                &mut source,
                chars
                    .next()
                    .ok_or_else(|| IdeError::invalid("Unterminated glob escape"))?,
            ),
            '*' => {
                let multiple = chars.peek() == Some(&'*');
                while chars.peek() == Some(&'*') {
                    chars.next();
                }
                if multiple && matches!(previous, None | Some('/')) {
                    match chars.peek() {
                        Some('/') => {
                            chars.next();
                            source.push_str("(?:.*/)?");
                            previous = Some('/');
                            continue;
                        }
                        None => source.push_str(".*"),
                        _ => source.push_str("[^/]*"),
                    }
                } else {
                    source.push_str("[^/]*");
                }
            }
            '?' => source.push_str("[^/]"),
            '[' => character_class(&mut source, &mut chars)?,
            '{' if !gitignore => {
                source.push_str("(?:");
                braces += 1;
            }
            '}' if braces > 0 => {
                source.push(')');
                braces -= 1;
            }
            ',' if braces > 0 => source.push('|'),
            _ => literal(&mut source, ch),
        }
        previous = Some(ch);
    }
    source.push('$');
    let regex = parse_like(&source, kiana_core::punctuation_regex)?;
    Ok(Box::new(move |path: &str| regex.is_match(path)))
}

fn character_class(
    source: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> Result<(), IdeError> {
    source.push_str("[[");
    if matches!(chars.peek(), Some('!' | '^')) {
        chars.next();
        source.push('^');
    }
    if chars.peek() == Some(&']') {
        chars.next();
        source.push_str("\\]");
    }
    while let Some(ch) = chars.next() {
        match ch {
            ']' => {
                source.push_str("]&&[^/]]");
                return Ok(());
            }
            '\\' => {
                if let Some(ch) = chars.next() {
                    if matches!(ch, '-' | '&' | '~') {
                        source.push('\\');
                        source.push(ch);
                    } else {
                        literal(source, ch);
                    }
                }
            }
            '[' | '&' | '~' => {
                source.push('\\');
                source.push(ch);
            }
            _ => source.push(ch),
        }
    }
    Err(IdeError::invalid("Unterminated glob character class"))
}

fn literal(source: &mut String, ch: char) {
    if ".*+?()|[]{}^$\\".contains(ch) {
        source.push('\\');
    }
    source.push(ch);
}
