//! Per-file text encoding detection and lossless write-back.
//!
//! Detection is intentionally conservative: UTF-8 is always preferred when the bytes
//! are valid UTF-8, BOMs are honored, and non-UTF-8 guesses (GBK/GB18030 and BOM-less
//! UTF-16) must pass plausibility checks. When the bytes are ambiguous we return
//! [`DetectError::Uncertain`] instead of guessing, so edit/write never rewrite a file
//! based on a coin flip.

use std::borrow::Cow;
use std::fmt;

use encoding_rs::{EncoderResult, Encoding, GB18030, GBK, UTF_8, UTF_16BE, UTF_16LE};

pub(crate) const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
pub(crate) const UTF16LE_BOM: &[u8] = &[0xFF, 0xFE];
pub(crate) const UTF16BE_BOM: &[u8] = &[0xFE, 0xFF];

/// Where a detected encoding came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EncodingSource {
    Bom,
    Utf8,
    Hint,
    Guess,
}

/// The encoding chosen for one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DetectedEncoding {
    pub(crate) encoding: &'static Encoding,
    pub(crate) bom: &'static [u8],
    pub(crate) source: EncodingSource,
    pub(crate) confident: bool,
}

impl DetectedEncoding {
    pub(crate) fn display_name(self) -> &'static str {
        self.encoding.name()
    }

    /// Hint appended to read output so the model knows the file is not UTF-8.
    pub(crate) fn read_note(self) -> Option<String> {
        if self.encoding == UTF_8 {
            return None;
        }
        Some(format!(
            "\n\n[Encoding: {}，按 UTF-8 显示]",
            self.display_name()
        ))
    }
}

/// Why detection failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DetectError {
    /// Binary bytes (NUL bytes that are not valid UTF-16, or non-text payloads).
    Binary,
    /// Bytes are not valid UTF-8 and no supported text encoding matched.
    InvalidUtf8,
    /// A BOM or explicit hint selected an encoding but the bytes are invalid for it.
    InvalidEncoding(&'static Encoding),
    /// Bytes decode plausibly as more than one non-UTF-8 encoding.
    Uncertain,
}

/// Why encoding text back to bytes failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EncodeError {
    Unmappable(char),
}

impl fmt::Display for EncodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unmappable(ch) => write!(formatter, "character '{ch}' (U+{:04X})", *ch as u32),
        }
    }
}

fn bom_for(encoding: &'static Encoding) -> &'static [u8] {
    if encoding == UTF_8 {
        UTF8_BOM
    } else if encoding == UTF_16LE {
        UTF16LE_BOM
    } else if encoding == UTF_16BE {
        UTF16BE_BOM
    } else {
        &[]
    }
}

fn strict_decode<'a>(bytes: &'a [u8], encoding: &'static Encoding) -> Option<Cow<'a, str>> {
    encoding.decode_without_bom_handling_and_without_replacement(bytes)
}

fn body_without_bom<'a>(bytes: &'a [u8], bom: &[u8]) -> &'a [u8] {
    if bom.is_empty() {
        bytes
    } else {
        bytes.strip_prefix(bom).unwrap_or(bytes)
    }
}

/// Decode bytes using a previously detected encoding (used by edit/write).
pub(crate) fn decode_with<'a>(
    bytes: &'a [u8],
    detected: DetectedEncoding,
) -> Result<Cow<'a, str>, DetectError> {
    let body = body_without_bom(bytes, detected.bom);
    strict_decode(body, detected.encoding).ok_or(DetectError::InvalidEncoding(detected.encoding))
}

/// Detect and strictly decode a file.
///
/// `hint` comes from `tools.read.encoding` and only acts as a hint: a valid UTF-8 file
/// is still read as UTF-8, and when the hint does not decode the bytes we continue with
/// automatic detection.
pub(crate) fn decode<'a>(
    bytes: &'a [u8],
    hint: Option<&'static Encoding>,
) -> Result<(Cow<'a, str>, DetectedEncoding), DetectError> {
    let detected = detect(bytes, hint)?;
    let body = body_without_bom(bytes, detected.bom);
    let text = strict_decode(body, detected.encoding)
        .ok_or(DetectError::InvalidEncoding(detected.encoding))?;
    Ok((text, detected))
}

/// Detect the encoding of `bytes`.
pub(crate) fn detect(
    bytes: &[u8],
    hint: Option<&'static Encoding>,
) -> Result<DetectedEncoding, DetectError> {
    // 1. BOM wins.
    if let Some((encoding, bom_len)) = Encoding::for_bom(bytes) {
        let bom = bom_for(encoding);
        let body = &bytes[bom_len..];
        if strict_decode(body, encoding).is_some() {
            return Ok(DetectedEncoding {
                encoding,
                bom,
                source: EncodingSource::Bom,
                confident: true,
            });
        }
        return Err(DetectError::InvalidEncoding(encoding));
    }

    if bytes.is_empty() {
        return Ok(utf8());
    }

    let has_nul = bytes.contains(&0);

    // 2. BOM-less UTF-16: explicit UTF-16 hint, then NUL-pattern heuristic.
    if let Some(encoding) = hint.filter(|encoding| *encoding == UTF_16LE || *encoding == UTF_16BE)
        && let Some(detected) = detect_utf16_hint(bytes, encoding)
    {
        return Ok(detected);
    }
    // A BOM-less UTF-16 CJK file can look like LE ASCII + NULs (or even valid UTF-8
    // with embedded NUL, for example `一一\n`). Check the CJK interpretation before the
    // generic NUL pattern and UTF-8, since NUL is not valid in supported UTF-8 text.
    if has_nul && let Some((detected, _, _)) = detect_utf16_cjk(bytes) {
        return Ok(detected);
    }
    if has_nul && let Some(detected) = detect_utf16_nul_pattern(bytes) {
        return Ok(detected);
    }

    // 3. Valid UTF-8 always wins (the hint cannot override it).
    if strict_decode(bytes, UTF_8).is_some() {
        return Ok(utf8());
    }

    // 4. Explicit non-UTF-8 hint, if it decodes plausibly.
    if let Some(encoding) = hint.filter(|encoding| *encoding != UTF_8)
        && let Some(text) = strict_decode(bytes, encoding)
        && looks_like_text(&text)
    {
        return Ok(DetectedEncoding {
            encoding,
            bom: &[],
            source: EncodingSource::Hint,
            confident: true,
        });
    }

    // 5. BOM-less UTF-16 with CJK content, and GBK/GB18030 guesses. These can be
    // ambiguous; only accept when one interpretation is clearly plausible.
    let utf16 = detect_utf16_cjk(bytes);
    let gbk = detect_gbk(bytes);

    match (utf16, gbk) {
        (Some((utf16_detected, utf16_cjk, _)), Some((_, gbk_cjk, gbk_ascii))) => {
            // UTF-16LE "中文" bytes also decode as GBK to a mix of ASCII and one CJK
            // character. Prefer UTF-16 only in that clear case; otherwise refuse to guess.
            if utf16_cjk >= 2 && gbk_cjk < utf16_cjk && gbk_ascii > 0 {
                Ok(utf16_detected)
            } else {
                Err(DetectError::Uncertain)
            }
        }
        (Some((utf16_detected, _, _)), None) => Ok(utf16_detected),
        (None, Some((gbk_detected, _, _))) => Ok(gbk_detected),
        (None, None) => {
            if has_nul {
                Err(DetectError::Binary)
            } else {
                Err(DetectError::InvalidUtf8)
            }
        }
    }
}

pub(crate) fn utf8() -> DetectedEncoding {
    DetectedEncoding {
        encoding: UTF_8,
        bom: &[],
        source: EncodingSource::Utf8,
        confident: true,
    }
}

fn detect_utf16_hint(bytes: &[u8], encoding: &'static Encoding) -> Option<DetectedEncoding> {
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let text = strict_decode(bytes, encoding)?;
    if !looks_like_text(&text) {
        return None;
    }
    Some(DetectedEncoding {
        encoding,
        bom: &[],
        source: EncodingSource::Hint,
        confident: true,
    })
}

fn detect_utf16_nul_pattern(bytes: &[u8]) -> Option<DetectedEncoding> {
    if bytes.len() < 2 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let pairs = bytes.len() / 2;
    let odd_zero = (0..pairs).filter(|index| bytes[index * 2 + 1] == 0).count();
    let even_zero = (0..pairs).filter(|index| bytes[index * 2] == 0).count();
    let non_zero_odd = pairs - odd_zero;
    let non_zero_even = pairs - even_zero;
    let candidates = [
        (
            UTF_16LE,
            odd_zero >= pairs.div_ceil(2) && non_zero_even >= pairs.div_ceil(2),
        ),
        (
            UTF_16BE,
            even_zero >= pairs.div_ceil(2) && non_zero_odd >= pairs.div_ceil(2),
        ),
    ];
    let mut found = None;
    for (encoding, matches) in candidates {
        if !matches {
            continue;
        }
        let Some(text) = strict_decode(bytes, encoding) else {
            continue;
        };
        if !looks_like_text(&text) || text.trim().is_empty() {
            continue;
        }
        if found.is_some() {
            // Both byte orders look plausible; refuse to guess.
            return None;
        }
        found = Some(DetectedEncoding {
            encoding,
            bom: &[],
            source: EncodingSource::Guess,
            confident: true,
        });
    }
    found
}

fn detect_utf16_cjk(bytes: &[u8]) -> Option<(DetectedEncoding, usize, usize)> {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut found = None;
    for encoding in [UTF_16LE, UTF_16BE] {
        let Some(text) = strict_decode(bytes, encoding) else {
            continue;
        };
        let Some((cjk, ascii, other)) = text_stats(&text) else {
            continue;
        };
        // CJK-only (plus ASCII punctuation/whitespace) is required to avoid matching
        // arbitrary binary data; at least two CJK characters are needed for a confident
        // guess, except when ASCII context makes the interpretation unambiguous.
        if other != 0 || cjk < 2 {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some((
            DetectedEncoding {
                encoding,
                bom: &[],
                source: EncodingSource::Guess,
                confident: true,
            },
            cjk,
            ascii,
        ));
    }
    found
}

fn detect_gbk(bytes: &[u8]) -> Option<(DetectedEncoding, usize, usize)> {
    let text = strict_decode(bytes, GB18030)?;
    let (cjk, ascii, other) = text_stats(&text)?;
    // Reject short invalid UTF-8 fixtures that happen to decode as a single rare CJK
    // character (for example `c0 80`), and payloads that are only symbols.
    if other > 0 && other > cjk.saturating_add(ascii) {
        return None;
    }
    if cjk == 0 && ascii == 0 {
        return None;
    }
    if cjk < 2 && ascii == 0 {
        return None;
    }
    // Prefer GBK when it round-trips the exact bytes; otherwise use GB18030.
    let encoding = if encode(&text, GBK).is_ok_and(|encoded| encoded == bytes) {
        GBK
    } else if encode(&text, GB18030).is_ok_and(|encoded| encoded == bytes) {
        GB18030
    } else {
        return None;
    };
    Some((
        DetectedEncoding {
            encoding,
            bom: &[],
            source: EncodingSource::Guess,
            confident: true,
        },
        cjk,
        ascii,
    ))
}

/// Returns `(cjk_count, ascii_text_count, other_count)` or `None` if the text contains
/// bytes that look like binary/control data.
fn text_stats(text: &str) -> Option<(usize, usize, usize)> {
    if text
        .chars()
        .any(|ch| ch == '\u{FFFD}' || is_disallowed_control(ch) || is_private_use(ch))
    {
        return None;
    }
    let mut cjk = 0;
    let mut ascii = 0;
    let mut other = 0;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii += 1;
        } else if is_cjk_like(ch) {
            cjk += 1;
        } else {
            other += 1;
        }
    }
    Some((cjk, ascii, other))
}

fn looks_like_text(text: &str) -> bool {
    text.chars()
        .all(|ch| !(ch == '\u{FFFD}' || is_disallowed_control(ch) || is_private_use(ch)))
}

fn is_disallowed_control(ch: char) -> bool {
    ch.is_control() && !matches!(ch, '\n' | '\r' | '\t')
}

fn is_private_use(ch: char) -> bool {
    matches!(ch as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD)
}

fn is_cjk_like(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2B73F
            | 0x2B740..=0x2B81F
            | 0x2B820..=0x2CEAF
            | 0x2CEB0..=0x2EBEF
            | 0x30000..=0x3134F
    )
}

/// Encode `text` into the given encoding, without a BOM and without replacement.
pub(crate) fn encode(text: &str, encoding: &'static Encoding) -> Result<Vec<u8>, EncodeError> {
    if encoding == UTF_8 {
        return Ok(text.as_bytes().to_vec());
    }
    if encoding == UTF_16LE || encoding == UTF_16BE {
        let mut bytes = Vec::with_capacity(text.len().saturating_mul(2));
        for unit in text.encode_utf16() {
            let pair = if encoding == UTF_16LE {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            };
            bytes.extend_from_slice(&pair);
        }
        return Ok(bytes);
    }
    let mut encoder = encoding.new_encoder();
    let mut output = Vec::new();
    let mut remaining = text;
    loop {
        let reserve = encoder
            .max_buffer_length_from_utf8_if_no_unmappables(remaining.len())
            .unwrap_or_else(|| remaining.len().saturating_mul(4).saturating_add(16));
        output.reserve(reserve);
        let (result, read) =
            encoder.encode_from_utf8_to_vec_without_replacement(remaining, &mut output, true);
        remaining = &remaining[read..];
        match result {
            EncoderResult::InputEmpty => break,
            EncoderResult::OutputFull => continue,
            EncoderResult::Unmappable(ch) => return Err(EncodeError::Unmappable(ch)),
        }
    }
    Ok(output)
}

/// Encode `text` and prepend the original BOM (if any).
pub(crate) fn encode_with_bom(
    text: &str,
    detected: DetectedEncoding,
) -> Result<Vec<u8>, EncodeError> {
    let body = encode(text, detected.encoding)?;
    if detected.bom.is_empty() {
        return Ok(body);
    }
    let mut bytes = Vec::with_capacity(detected.bom.len() + body.len());
    bytes.extend_from_slice(detected.bom);
    bytes.extend_from_slice(&body);
    Ok(bytes)
}

/// User-facing explanation for an encoding failure during read.
pub(crate) fn detect_error(error: DetectError) -> (&'static str, String) {
    match error {
        DetectError::Binary => (
            "binary",
            "binary: Cannot read a binary file as text.".to_string(),
        ),
        DetectError::InvalidUtf8 => (
            "invalid_utf8",
            "invalid_utf8: File content is not valid UTF-8 and no supported text encoding matched. If you know the encoding, set tools.read.encoding.".to_string(),
        ),
        DetectError::InvalidEncoding(encoding) => (
            "invalid_encoding",
            format!(
                "invalid_encoding: File content is not valid {}. Check tools.read.encoding.",
                encoding.name()
            ),
        ),
        DetectError::Uncertain => (
            "encoding_uncertain",
            "encoding_uncertain: Could not confidently determine the file encoding (编码猜不准) because the bytes are ambiguous between UTF-16 and GBK. Refusing to guess; set tools.read.encoding if you know the encoding.".to_string(),
        ),
    }
}

/// User-facing explanation for an encoding failure during edit/write.
pub(crate) fn encode_error(encoding: &'static Encoding, error: EncodeError) -> String {
    match error {
        EncodeError::Unmappable(ch) => format!(
            "Cannot write this content as {}: the character '{ch}' (U+{:04X}) cannot be represented in {}. No changes were written.",
            encoding.name(),
            ch as u32,
            encoding.name()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_bom_encodings() {
        let (text, detected) = decode(&[0xEF, 0xBB, 0xBF, b'h', b'i'], None).unwrap();
        assert_eq!(&*text, "hi");
        assert_eq!(detected.encoding, UTF_8);
        assert_eq!(detected.bom, UTF8_BOM);

        let (text, detected) = decode(&[0xFF, 0xFE, b'h', 0, b'i', 0], None).unwrap();
        assert_eq!(&*text, "hi");
        assert_eq!(detected.encoding, UTF_16LE);
        assert_eq!(detected.bom, UTF16LE_BOM);

        let (text, detected) = decode(&[0xFE, 0xFF, 0, b'h', 0, b'i'], None).unwrap();
        assert_eq!(&*text, "hi");
        assert_eq!(detected.encoding, UTF_16BE);
        assert_eq!(detected.bom, UTF16BE_BOM);
    }

    #[test]
    fn prefers_utf8_over_hint() {
        let bytes = "中文".as_bytes();
        let (text, detected) = decode(bytes, Some(GBK)).unwrap();
        assert_eq!(&*text, "中文");
        assert_eq!(detected.encoding, UTF_8);
        assert_eq!(detected.source, EncodingSource::Utf8);
    }

    #[test]
    fn detects_gbk_and_round_trips() {
        let bytes = encode("中文\n下一行", GBK).unwrap();
        let (text, detected) = decode(&bytes, None).unwrap();
        assert_eq!(&*text, "中文\n下一行");
        assert_eq!(detected.encoding, GBK);
        assert_eq!(detected.source, EncodingSource::Guess);
        let rewritten = encode_with_bom(&text, detected).unwrap();
        assert_eq!(rewritten, bytes);
    }

    #[test]
    fn hint_does_not_affect_other_files() {
        let gbk = encode("中文", GBK).unwrap();
        let (text, detected) = decode(&gbk, Some(UTF_8)).unwrap();
        assert_eq!(&*text, "中文");
        assert_eq!(detected.encoding, GBK);
    }

    #[test]
    fn rejects_short_invalid_utf8_fixtures() {
        assert!(matches!(
            decode(&[0xC0, 0x80], None),
            Err(DetectError::InvalidUtf8)
        ));
        assert!(matches!(
            decode(&[0xE2, 0x82], None),
            Err(DetectError::InvalidUtf8)
        ));
        assert!(matches!(
            decode(&[0x80, 0x80, 0x80], None),
            Err(DetectError::InvalidUtf8)
        ));
        assert!(matches!(
            decode(&[0x00, 0xFF, 0x61], None),
            Err(DetectError::Binary)
        ));
    }

    #[test]
    fn detects_bomless_utf16_cjk_including_valid_utf8_lookalikes() {
        for (text, little_endian) in [
            ("一一\n", true),
            ("一一\n", false),
            ("第一行\r\n第二行\r\n", true),
        ] {
            let bytes: Vec<u8> = text
                .encode_utf16()
                .flat_map(|unit| {
                    if little_endian {
                        unit.to_le_bytes()
                    } else {
                        unit.to_be_bytes()
                    }
                })
                .collect();
            let (decoded, detected) = decode(&bytes, None).unwrap();
            assert_eq!(&*decoded, text);
            assert_eq!(
                detected.encoding,
                if little_endian { UTF_16LE } else { UTF_16BE }
            );
            assert!(detected.bom.is_empty());
            assert_eq!(encode_with_bom(&decoded, detected).unwrap(), bytes);
        }
    }

    #[test]
    fn invalid_utf8_goldens_round_trip_as_bomless_utf16le() {
        for (bytes, text) in [
            ([0xf0, 0x80, 0x80, 0x80], "胰肀"),
            ([0xf5, 0x80, 0x80, 0x80], "胵肀"),
        ] {
            let (decoded, detected) = decode(&bytes, None).unwrap();
            assert_eq!(&*decoded, text);
            assert_eq!(detected.encoding, UTF_16LE);
            assert!(detected.bom.is_empty());
            assert_eq!(encode_with_bom(&decoded, detected).unwrap(), bytes);
        }
    }

    #[test]
    fn refuses_ambiguous_utf16_and_gbk_bytes() {
        let bytes = [0xa0, 0x4e, 0xa0, 0x4e];
        assert_eq!(decode(&bytes, None), Err(DetectError::Uncertain));
        let (_, message) = detect_error(DetectError::Uncertain);
        assert!(message.contains("编码猜不准"), "{message}");
    }

    #[test]
    fn reports_unmappable_character() {
        let bytes = encode("中文", GBK).unwrap();
        let (_, detected) = decode(&bytes, None).unwrap();
        let error = encode("中文😀", detected.encoding).unwrap_err();
        assert_eq!(error, EncodeError::Unmappable('😀'));
        let message = encode_error(detected.encoding, error);
        assert!(message.contains('😀'));
        assert!(message.contains("No changes were written"));
    }

    #[test]
    fn gb18030_handles_four_byte_characters() {
        let bytes = encode("中文𠮷", GB18030).unwrap();
        let (text, detected) = decode(&bytes, None).unwrap();
        assert_eq!(&*text, "中文𠮷");
        assert_eq!(detected.encoding, GB18030);
        assert_eq!(encode_with_bom(&text, detected).unwrap(), bytes);
    }
}
