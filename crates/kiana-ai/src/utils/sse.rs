//! Shared blank-line framing for provider SSE readers.

pub(crate) fn find_delimiter(buffer: &str) -> Option<(usize, usize)> {
    let bytes = buffer.as_bytes();
    let index = bytes
        .windows(2)
        .position(|pair| matches!(pair, [b'\n', b'\n' | b'\r'] | [b'\r', b'\r']))?;
    // A CRLF is one line ending. Include the CR before the first LF and the LF after the last CR.
    let start =
        index - usize::from(index > 0 && bytes[index] == b'\n' && bytes[index - 1] == b'\r');
    let end =
        index + 2 + usize::from(bytes[index + 1] == b'\r' && bytes.get(index + 2) == Some(&b'\n'));
    Some((start, end - start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_first_blank_line_with_mixed_line_endings() {
        for delimiter in ["\n\n", "\r\r", "\r\n\r\n", "\n\r\n", "\r\n\n", "\r\r\n"] {
            let frame = format!("data: one{delimiter}data: two\n\n");
            assert_eq!(find_delimiter(&frame), Some((9, delimiter.len())));
        }
        assert_eq!(find_delimiter("data: one\r\ndata: two\r\n"), None);
    }
}
