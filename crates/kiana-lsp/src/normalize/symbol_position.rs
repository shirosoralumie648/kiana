//! Resolves a symbol in a source line to a UTF-16 LSP position.

use std::sync::LazyLock;

use regex::Regex;

use super::Position;

static IDENTIFIER_CHARACTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[\p{XID_Continue}$]$").expect("valid identifier character pattern")
});

/// Finds an exact symbol on a one-based source line and returns its zero-based UTF-16 position.
/// Use `name#2` to select the second whole-symbol occurrence. Columns count tabs as one unit.
pub fn resolve_symbol_position(
    content: &str,
    one_based_line: u32,
    symbol: &str,
) -> Option<Position> {
    let line = one_based_line.checked_sub(1)?;
    let text = content
        .split('\n')
        .flat_map(|part| part.strip_suffix('\r').unwrap_or(part).split('\r'))
        .nth(line as usize)?;
    let (symbol, occurrence) = match symbol.rsplit_once('#') {
        Some((name, suffix))
            if !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            (name, suffix.parse::<usize>().ok()?.checked_sub(1)?)
        }
        _ => (symbol, 0),
    };
    if symbol.is_empty() {
        return None;
    }
    let (start, _) = text
        .match_indices(symbol)
        .filter(|(start, found)| {
            !text[..*start]
                .chars()
                .next_back()
                .is_some_and(is_identifier_character)
                && !text[start + found.len()..]
                    .chars()
                    .next()
                    .is_some_and(is_identifier_character)
        })
        .nth(occurrence)?;
    Some(Position {
        line,
        character: u32::try_from(text[..start].encode_utf16().count()).ok()?,
    })
}

fn is_identifier_character(character: char) -> bool {
    IDENTIFIER_CHARACTER.is_match(character.encode_utf8(&mut [0; 4]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_exact_occurrences_after_unicode_with_utf16_columns() {
        let source = "first\r\n\t汉😀 foo foods $foo foo 中文字段 中文\rlast";
        let first = resolve_symbol_position(source, 2, "foo").unwrap();
        let second = resolve_symbol_position(source, 2, "foo#2").unwrap();
        assert_eq!(
            first,
            Position {
                line: 1,
                character: 5
            }
        );
        assert_eq!(
            second,
            Position {
                line: 1,
                character: 20
            }
        );
        assert_eq!(
            resolve_symbol_position(source, 2, "中文")
                .unwrap()
                .character,
            29
        );
        assert_eq!(
            resolve_symbol_position(source, 3, "last")
                .unwrap()
                .character,
            0
        );
        assert!(resolve_symbol_position(source, 2, "foo#3").is_none());
        assert!(resolve_symbol_position(source, 2, "foo#0").is_none());
        assert!(resolve_symbol_position(source, 0, "first").is_none());
        assert!(resolve_symbol_position(source, 2, "").is_none());
    }
}
