//! Bounded line reads from a session's stored artifacts.

use std::io::{BufRead, BufReader};

use super::{
    ARTIFACT_SCHEME, ArtifactError, ArtifactStore, base_lock, io_error, open_artifact,
    validate_component,
};

/// Result of a 1-based line-range read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactLines {
    /// Original UTF-8 text including any line endings that fit the byte budget.
    pub text: String,
    /// First unread line, if there is more content.
    pub next_offset: Option<u64>,
    /// More lines remain, or a line exceeded the byte budget.
    pub truncated: bool,
}

impl ArtifactStore {
    /// Read at most `limit` lines starting at 1-based `offset`, with at most
    /// `max_bytes` of UTF-8 output. Only a session-local `artifact://` handle
    /// is accepted, never a raw id or filesystem path. Empty ranges are errors.
    ///
    /// When a single line exceeds the remaining byte budget, return its valid
    /// UTF-8 prefix and set `truncated`. The unread suffix of that line is not
    /// represented by `next_offset`: when more lines exist it points at the
    /// next line. Callers requiring the suffix need a byte-range API or a larger
    /// budget. This avoids repeatedly returning the same overlong line.
    /// Memory use is bounded by `max_bytes` plus the fixed reader buffer;
    /// reaching an offset or skipping an oversized line scans preceding bytes.
    pub fn read_lines(
        &self,
        handle: &str,
        offset: u64,
        limit: u64,
        max_bytes: usize,
    ) -> Result<ArtifactLines, ArtifactError> {
        let id = handle
            .strip_prefix(ARTIFACT_SCHEME)
            .ok_or_else(|| ArtifactError::PathTraversal("expected artifact URI".into()))?;
        validate_component(id, "artifact id")?;
        if offset == 0 || limit == 0 || max_bytes == 0 {
            return Err(ArtifactError::Io(
                "offset, limit and max_bytes must be positive".into(),
            ));
        }
        // The same base lock used by removal/GC protects resolution and reading.
        let Some((_base, _guard)) = base_lock(&self.base_dir, false)? else {
            return Err(ArtifactError::NotFound(id.to_owned()));
        };
        let path = self.checked_path_for_id(id)?;
        let mut reader = BufReader::new(open_artifact(&path)?);
        let mut line = 1u64;
        while line < offset {
            if !consume_line(&mut reader, None)?.0 {
                return Ok(ArtifactLines {
                    text: String::new(),
                    next_offset: None,
                    truncated: false,
                });
            }
            line = line
                .checked_add(1)
                .ok_or_else(|| ArtifactError::Io("line index overflow".into()))?;
        }

        let mut bytes = Vec::new();
        let mut line_cut = false;
        let mut count = 0u64;
        while count < limit {
            let (exists, cut) = consume_line(&mut reader, Some((&mut bytes, max_bytes)))?;
            if !exists {
                break;
            }
            count += 1;
            line = line
                .checked_add(1)
                .ok_or_else(|| ArtifactError::Io("line index overflow".into()))?;
            if cut {
                line_cut = true;
                break;
            }
            if bytes.len() == max_bytes {
                break;
            }
        }
        let more = !reader.fill_buf().map_err(io_error)?.is_empty();
        let text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => {
                let utf8 = error.utf8_error();
                // A byte-budget cut may split only the final UTF-8 character.
                if !line_cut || utf8.error_len().is_some() {
                    return Err(ArtifactError::NotUtf8);
                }
                let mut bytes = error.into_bytes();
                bytes.truncate(utf8.valid_up_to());
                String::from_utf8(bytes).map_err(|_| ArtifactError::NotUtf8)?
            }
        };
        Ok(ArtifactLines {
            text,
            next_offset: more.then_some(line),
            truncated: line_cut || more,
        })
    }
}

/// Consume one whole line without allocating it. `output` is bounded across
/// all returned lines, including newlines; `cut` reports omitted bytes.
fn consume_line<R: BufRead>(
    reader: &mut R,
    mut output: Option<(&mut Vec<u8>, usize)>,
) -> Result<(bool, bool), ArtifactError> {
    let mut exists = false;
    let mut cut = false;
    loop {
        let buffer = reader.fill_buf().map_err(io_error)?;
        if buffer.is_empty() {
            return Ok((exists, cut));
        }
        exists = true;
        let end = buffer
            .iter()
            .position(|&b| b == b'\n')
            .map_or(buffer.len(), |i| i + 1);
        let newline = buffer[end - 1] == b'\n';
        if let Some((bytes, limit)) = output.as_mut() {
            let available = limit.saturating_sub(bytes.len());
            let take = end.min(available);
            bytes.extend_from_slice(&buffer[..take]);
            cut |= take < end;
        }
        reader.consume(end);
        if newline {
            return Ok((true, cut));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn setup(content: &str) -> (TempDir, ArtifactStore, String) {
        let dir = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(dir.path(), "one").unwrap();
        let uri = store.save("tool", content).unwrap().uri();
        (dir, store, uri)
    }

    #[test]
    fn reads_lines_and_continues_without_phantom_final_line() {
        let (_dir, store, uri) = setup("one\ntwo\nthree\n");
        assert_eq!(
            store.read_lines(&uri, 2, 1, 100).unwrap(),
            ArtifactLines {
                text: "two\n".into(),
                next_offset: Some(3),
                truncated: true,
            }
        );
        assert_eq!(
            store.read_lines(&uri, 3, 3, 100).unwrap(),
            ArtifactLines {
                text: "three\n".into(),
                next_offset: None,
                truncated: false,
            }
        );
        assert_eq!(store.read_lines(&uri, 4, 1, 100).unwrap().text, "");
    }

    #[test]
    fn rejects_bad_handles_ranges_and_other_session() {
        let (dir, store, uri) = setup("content");
        for bad in [
            "1",
            "../one",
            "artifact://../one",
            "artifact://",
            "/etc/passwd",
        ] {
            assert!(store.read_lines(bad, 1, 1, 8).is_err());
        }
        for (offset, limit, max) in [(0, 1, 4), (1, 0, 4), (1, 1, 0)] {
            assert!(store.read_lines(&uri, offset, limit, max).is_err());
        }
        let other = ArtifactStore::new(dir.path(), "other").unwrap();
        assert!(matches!(
            other.read_lines(&uri, 1, 1, 8),
            Err(ArtifactError::NotFound(_))
        ));
    }

    #[test]
    fn cuts_very_long_lines_on_utf8_boundaries_and_advances() {
        let (_dir, store, uri) = setup(&format!("你{}\nlast", "x".repeat(200_000)));
        let part = store.read_lines(&uri, 1, 1, 2).unwrap();
        assert_eq!(part.text, "");
        assert!(part.truncated);
        assert_eq!(part.next_offset, Some(2));
        assert_eq!(store.read_lines(&uri, 2, 1, 10).unwrap().text, "last");
    }

    #[test]
    fn handles_eof_boundary_and_crlf() {
        let (_dir, store, uri) = setup("a\r\n好");
        let first = store.read_lines(&uri, 1, 10, 3).unwrap();
        assert_eq!(first.text, "a\r\n");
        assert_eq!(first.next_offset, Some(2));
        let last = store.read_lines(&uri, 2, 1, 3).unwrap();
        assert_eq!(last.text, "好");
        assert_eq!(last.next_offset, None);
        assert!(!last.truncated);
    }
}
