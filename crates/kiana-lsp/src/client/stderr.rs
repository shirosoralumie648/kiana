//! Keeps a bounded tail of language-server stderr for diagnostics.

use std::collections::VecDeque;

const MAX_BYTES: usize = 4 * 1024;
const MAX_LINES: usize = 32;

#[derive(Default)]
pub(super) struct StderrTail {
    bytes: VecDeque<u8>,
    truncated: bool,
}

impl StderrTail {
    pub(super) fn push(&mut self, bytes: &[u8]) {
        let chunk = &bytes[bytes.len().saturating_sub(MAX_BYTES)..];
        let discard = (self.bytes.len() + chunk.len()).saturating_sub(MAX_BYTES);
        self.truncated |= discard > 0 || bytes.len() > MAX_BYTES;
        self.bytes.drain(..discard);
        self.bytes.extend(chunk);

        // The final newline terminates the last line instead of starting an extra line.
        let trailing_newline = usize::from(self.bytes.back() == Some(&b'\n'));
        let excess_lines = self
            .bytes
            .iter()
            .enumerate()
            .rev()
            .skip(trailing_newline)
            .filter(|(_, byte)| **byte == b'\n')
            .nth(MAX_LINES - 1)
            .map(|(index, _)| index);
        if let Some(index) = excess_lines {
            self.bytes.drain(..=index);
        }
    }

    pub(super) fn text(&self) -> String {
        let bytes: Vec<_> = self.bytes.iter().copied().collect();
        let start = if self.truncated {
            // A byte boundary can cut through the first UTF-8 character in the tail.
            bytes
                .iter()
                .position(|byte| byte & 0xc0 != 0x80)
                .unwrap_or(bytes.len())
        } else {
            0
        };
        let text = String::from_utf8_lossy(&bytes[start..]);
        let text = text.trim_end_matches(['\r', '\n']);
        let first_byte = text.ceil_char_boundary(text.len().saturating_sub(MAX_BYTES));
        text[first_byte..].to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_last_32_lines_including_an_unterminated_line() {
        let mut tail = StderrTail::default();
        for i in 0..40 {
            tail.push(format!("line {i}\r\n").as_bytes());
        }
        tail.push("最后一行".as_bytes());

        let text = tail.text();
        assert_eq!(text.lines().count(), MAX_LINES);
        assert!(text.starts_with("line 9\r\n"));
        assert!(text.ends_with("最后一行"));
    }

    #[test]
    fn bounds_one_large_line_without_splitting_a_utf8_character() {
        let mut tail = StderrTail::default();
        tail.push("旧行\n".as_bytes());
        for _ in 0..8 {
            tail.push("汉".repeat(2400).as_bytes());
        }
        // Keep a UTF-8 code point that arrived across two pipe reads.
        let emoji = "😀".as_bytes();
        tail.push(&emoji[..2]);
        tail.push(&emoji[2..]);

        let text = tail.text();
        assert_eq!(tail.bytes.len(), MAX_BYTES);
        assert!(text.len() <= MAX_BYTES);
        assert!(text.ends_with('😀'));
        assert!(!text.contains(['旧', '�']));
    }

    #[test]
    fn bounds_the_decoded_text_even_when_malformed_bytes_expand() {
        let mut tail = StderrTail::default();
        tail.push(&[0xff; MAX_BYTES]);
        tail.push(b"error");

        let text = tail.text();
        assert!(text.len() <= MAX_BYTES);
        assert!(text.starts_with('�'));
        assert!(text.ends_with("error"));
    }
}
