//! Converts UTF-16 ranges to byte offsets and applies validated source edits.

use std::path::Path;

use serde::Deserialize;

use super::WorkspaceEditError;
use crate::normalize::{Position, Range};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TextEdit {
    range: Range,
    new_text: String,
}

pub(super) fn edit_text(
    source: &str,
    path: &Path,
    edits: &[TextEdit],
) -> Result<String, WorkspaceEditError> {
    let lines = line_spans(source);
    let offset = |position| {
        byte_offset(source, &lines, position).ok_or_else(|| WorkspaceEditError::InvalidPosition {
            path: path.to_owned(),
            position,
        })
    };
    let mut edits = edits
        .iter()
        .map(|edit| {
            Ok((
                offset(edit.range.start)?,
                offset(edit.range.end)?,
                &edit.new_text,
            ))
        })
        .collect::<Result<Vec<_>, WorkspaceEditError>>()?;
    // A stable sort keeps same-position inserts in their original LSP array order.
    edits.sort_by_key(|&(start, ..)| start);

    let mut result = String::with_capacity(source.len());
    let mut cursor = 0;
    for (start, end, insertion) in edits {
        if start < cursor || end < start {
            return Err(WorkspaceEditError::ConflictingRanges(path.to_owned()));
        }
        result.push_str(&source[cursor..start]);
        result.push_str(insertion);
        cursor = end;
    }
    result.push_str(&source[cursor..]);
    Ok(result)
}

fn line_spans(source: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut start = 0;
    let mut bytes = source.bytes().enumerate().peekable();
    while let Some((index, byte)) = bytes.next() {
        match byte {
            b'\r' | b'\n' => {
                spans.push((start, index));
                start = index + 1;
                if byte == b'\r' && bytes.next_if(|(_, byte)| *byte == b'\n').is_some() {
                    start += 1;
                }
            }
            _ => {}
        }
    }
    spans.push((start, source.len()));
    spans
}

fn byte_offset(source: &str, lines: &[(usize, usize)], position: Position) -> Option<usize> {
    let &(start, end) = lines.get(position.line as usize)?;
    let mut units = 0;
    for (index, character) in source[start..end].char_indices() {
        if units == position.character as usize {
            return Some(start + index);
        }
        units += character.len_utf16();
        if units > position.character as usize {
            return None;
        }
    }
    (units == position.character as usize).then_some(end)
}
