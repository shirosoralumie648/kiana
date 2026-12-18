//! 扫描 JSON 前缀中的容器、字符串和转义状态，判断再接收字符是否仍可能构成完整值。

use super::MAX_DEPTH;

/// Whether the input forms a strict JSON value or could become one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JsonPrefixState {
    /// A complete JSON value, optionally followed by JSON whitespace.
    Complete,
    /// An incomplete value that can be completed by appending to the input.
    Prefix,
    /// A syntax error or a nesting depth beyond the parser's limit.
    Invalid,
}

/// Classify strict JSON without building a value or allocating on the heap.
///
/// At the end of input, a complete number such as `12` is `Complete`, even
/// though digits could extend it. An unfinished number such as `1e+` is `Prefix`.
pub fn classify_json_prefix(text: &str) -> JsonPrefixState {
    let mut scanner = Scanner {
        bytes: text.as_bytes(),
        index: 0,
        closers: [0; MAX_DEPTH],
        depth: 0,
    };
    match scanner.scan() {
        Ok(()) => JsonPrefixState::Complete,
        Err(state) => state,
    }
}

pub(super) fn is_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

// Scan the bytes following a backslash, with the width excluding it.
pub(super) fn scan_escape(bytes: &[u8]) -> Result<usize, JsonPrefixState> {
    use JsonPrefixState::{Invalid, Prefix};

    let mut bytes = bytes.iter().copied();
    match bytes.next().ok_or(Prefix)? {
        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => Ok(1),
        b'u' => {
            for _ in 0..4 {
                if !bytes.next().ok_or(Prefix)?.is_ascii_hexdigit() {
                    return Err(Invalid);
                }
            }
            Ok(5)
        }
        _ => Err(Invalid),
    }
}

#[derive(Clone, Copy)]
enum Expect {
    Value,
    FirstArrayValue,
    FirstObjectKey,
    ObjectKey,
    Colon,
    CommaOrEnd,
    End,
}

struct Scanner<'a> {
    bytes: &'a [u8],
    index: usize,
    closers: [u8; MAX_DEPTH],
    depth: usize,
}

impl Scanner<'_> {
    fn scan(&mut self) -> Result<(), JsonPrefixState> {
        use Expect::{Colon, CommaOrEnd, End, FirstArrayValue, FirstObjectKey, ObjectKey, Value};
        use JsonPrefixState::{Invalid, Prefix};

        let mut expect = Value;
        while let Some(byte) = self.peek() {
            if is_whitespace(byte) {
                self.index += 1;
                continue;
            }
            expect = match expect {
                FirstObjectKey if byte == b'}' => self.close(),
                FirstArrayValue if byte == b']' => self.close(),
                FirstObjectKey | ObjectKey if byte == b'"' => {
                    self.scan_string()?;
                    Colon
                }
                Colon if byte == b':' => {
                    self.index += 1;
                    Value
                }
                Value | FirstArrayValue => match byte {
                    b'{' => self.open(b'}', FirstObjectKey)?,
                    b'[' => self.open(b']', FirstArrayValue)?,
                    _ => {
                        self.scan_scalar(byte)?;
                        self.after_value()
                    }
                },
                CommaOrEnd if byte == self.closers[self.depth - 1] => self.close(),
                CommaOrEnd if byte == b',' => {
                    self.index += 1;
                    if self.closers[self.depth - 1] == b'}' {
                        ObjectKey
                    } else {
                        Value
                    }
                }
                _ => return Err(Invalid),
            };
        }
        if matches!(expect, End) {
            Ok(())
        } else {
            Err(Prefix)
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.index).copied()
    }

    fn take(&mut self) -> Result<u8, JsonPrefixState> {
        let byte = self.peek().ok_or(JsonPrefixState::Prefix)?;
        self.index += 1;
        Ok(byte)
    }

    fn after_value(&self) -> Expect {
        if self.depth == 0 {
            Expect::End
        } else {
            Expect::CommaOrEnd
        }
    }

    fn open(&mut self, closer: u8, next: Expect) -> Result<Expect, JsonPrefixState> {
        let slot = self
            .closers
            .get_mut(self.depth)
            .ok_or(JsonPrefixState::Invalid)?;
        *slot = closer;
        self.depth += 1;
        self.index += 1;
        Ok(next)
    }

    fn close(&mut self) -> Expect {
        self.depth -= 1;
        self.index += 1;
        self.after_value()
    }

    fn scan_scalar(&mut self, byte: u8) -> Result<(), JsonPrefixState> {
        match byte {
            b'"' => self.scan_string(),
            b'-' | b'0'..=b'9' => self.scan_number(),
            b't' => self.scan_literal(b"true"),
            b'f' => self.scan_literal(b"false"),
            b'n' => self.scan_literal(b"null"),
            _ => Err(JsonPrefixState::Invalid),
        }
    }

    fn scan_string(&mut self) -> Result<(), JsonPrefixState> {
        self.index += 1;
        loop {
            match self.take()? {
                b'"' => return Ok(()),
                b'\\' => self.index += scan_escape(&self.bytes[self.index..])?,
                0..=0x1f => return Err(JsonPrefixState::Invalid),
                _ => {}
            }
        }
    }

    fn scan_number(&mut self) -> Result<(), JsonPrefixState> {
        if self.peek() == Some(b'-') {
            self.index += 1;
        }
        if self.peek() == Some(b'0') {
            self.index += 1;
        } else {
            self.scan_digits()?;
        }
        if self.peek() == Some(b'.') {
            self.index += 1;
            self.scan_digits()?;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.index += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.index += 1;
            }
            self.scan_digits()?;
        }
        Ok(())
    }

    fn scan_digits(&mut self) -> Result<(), JsonPrefixState> {
        if !self.take()?.is_ascii_digit() {
            return Err(JsonPrefixState::Invalid);
        }
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.index += 1;
        }
        Ok(())
    }

    fn scan_literal(&mut self, literal: &[u8]) -> Result<(), JsonPrefixState> {
        for &expected in literal {
            if self.take()? != expected {
                return Err(JsonPrefixState::Invalid);
            }
        }
        Ok(())
    }
}
