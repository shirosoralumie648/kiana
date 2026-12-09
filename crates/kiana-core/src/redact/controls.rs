//! Terminal escape and control-character handling for diagnostic text.

/// Remove terminal escapes and control characters from a diagnostic line.
pub fn strip_controls(text: &str) -> String {
    clean_controls(text, false)
}

pub(super) fn clean_controls(text: &str, multiline: bool) -> String {
    let mut chars = text.chars().peekable();
    let mut clean = String::with_capacity(text.len());
    while let Some(ch) = chars.next() {
        let escape = if ch == '\x1b' {
            match chars.next_if(|ch| matches!(ch, '[' | ']' | 'P' | 'X' | '^' | '_')) {
                Some('[') => '\u{009b}',
                Some(']') => '\u{009d}',
                Some(_) => '\u{0090}',
                None => {
                    while chars.next_if(|ch| (' '..='/').contains(ch)).is_some() {}
                    chars.next_if(|ch| ('0'..='~').contains(ch));
                    continue;
                }
            }
        } else {
            ch
        };
        match escape {
            '\u{009b}' => {
                chars.by_ref().find(|next| ('@'..='~').contains(next));
            }
            '\u{0090}' | '\u{0098}' | '\u{009d}' | '\u{009e}' | '\u{009f}' => {
                let mut escaped = false;
                for next in chars.by_ref() {
                    if next == '\u{009c}'
                        || (escape == '\u{009d}' && next == '\x07')
                        || (escaped && next == '\\')
                    {
                        break;
                    }
                    escaped = next == '\x1b';
                }
            }
            '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => {}
            '\r' if multiline && chars.peek() == Some(&'\n') => {}
            '\n' | '\r' if multiline => clean.push('\n'),
            '\t' | '\r' | '\n' | '\x0b' | '\x0c' => clean.push(' '),
            ch if ch.is_control() => {}
            ch => clean.push(ch),
        }
    }
    clean
}
