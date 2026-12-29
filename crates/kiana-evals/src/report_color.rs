use super::{COLORS_16, COLORS_16M};

/// `internal/tty` 的 `TERM_ENVS` 表。
pub(super) fn named_term_color(term: &str) -> Option<u8> {
    Some(match term {
        "eterm" | "cons25" | "console" | "cygwin" | "dtterm" | "gnome" | "hurd" | "jfbterm"
        | "konsole" | "kterm" | "mlterm" | "putty" | "st" => COLORS_16,
        "mosh" | "rxvt-unicode-24bit" | "terminator" | "xterm-kitty" => COLORS_16M,
        _ => return None,
    })
}

/// `internal/tty` 的 `TERM_ENVS_REG_EXP`（对已小写的 `TERM` 匹配）。
pub(super) fn term_pattern_matches(term: &str) -> bool {
    if ["ansi", "color", "linux", "direct"]
        .iter()
        .any(|needle| term.contains(needle))
    {
        return true;
    }
    if let Some(rest) = term.strip_prefix("con") {
        let bytes = rest.as_bytes();
        let mut index = 0;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if bytes.get(index) == Some(&b'x') && bytes.get(index + 1).is_some_and(u8::is_ascii_digit) {
            return true;
        }
    }
    ["rxvt", "screen", "xterm", "vt100", "vt220"]
        .iter()
        .any(|prefix| term.starts_with(prefix))
}

/// `/^[0-2]\./`：iTerm 2 及更早版本按 256 色处理。
pub(super) fn starts_with_legacy_iterm_version(version: &str) -> bool {
    let mut characters = version.chars();
    matches!(characters.next(), Some('0' | '1' | '2')) && characters.next() == Some('.')
}

/// `/^(9\.(0*[1-9]\d*)\.|\d{2,}\.)/`：TeamCity 9.1+ 支持 16 色。
pub(super) fn teamcity_supports_color(version: &str) -> bool {
    let bytes = version.as_bytes();
    let leading_digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if leading_digits >= 2 && bytes.get(leading_digits) == Some(&b'.') {
        return true;
    }
    if let Some(rest) = version.strip_prefix("9.") {
        let rest = rest.as_bytes();
        let mut index = 0;
        while index < rest.len() && rest[index] == b'0' {
            index += 1;
        }
        if index < rest.len() && (b'1'..=b'9').contains(&rest[index]) {
            index += 1;
            while index < rest.len() && rest[index].is_ascii_digit() {
                index += 1;
            }
            return rest.get(index) == Some(&b'.');
        }
    }
    false
}
