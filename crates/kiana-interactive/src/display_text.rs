use std::fmt::Write;

/// Displays terminal controls and Unicode Bidi_Control characters as visible escapes.
/// Callers split structured lines before escaping untrusted text.
pub(crate) fn escape_display_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() {
            let _ = write!(escaped, "\\x{:02x}", u32::from(ch));
        } else if matches!(
            ch,
            '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        ) {
            escaped.extend(ch.escape_unicode());
        } else {
            escaped.push(ch);
        }
    }
    escaped
}
