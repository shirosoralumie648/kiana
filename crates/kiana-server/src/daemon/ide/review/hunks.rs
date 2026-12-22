//! Computes bounded exact hunk previews and locates unchanged context.

use kiana_tools::edit_diff::generate_unified_patch_with_context;

use super::super::{files, git};
use super::write::stale;
use super::{IdeError, State, text};

const DIFF_LINES: usize = 2_000;
const DIFF_BYTES: usize = 160 * 1024;

pub(super) fn changes(path: &str, before: Option<&str>, after: Option<&str>) -> Vec<git::Hunk> {
    let (Some(before), Some(after)) = (before, after) else {
        return Vec::new();
    };
    if before.len().max(after.len()) > DIFF_BYTES
        || before.lines().take(DIFF_LINES + 1).count() > DIFF_LINES
        || after.lines().take(DIFF_LINES + 1).count() > DIFF_LINES
    {
        return Vec::new();
    }
    let patch = generate_unified_patch_with_context("review", before, after, 2);
    git::hunks(path, &patch)
}

pub(super) fn reverse(
    path: &str,
    before: &State,
    reviewed: &State,
    disk: &State,
    id: &str,
) -> Result<(State, State), IdeError> {
    if before.permissions != disk.permissions || reviewed.permissions != disk.permissions {
        return Err(stale());
    }
    let selected = changes(path, text(Some(before)), text(Some(reviewed)))
        .into_iter()
        .find(|hunk| hunk.hunk_id == id)
        .ok_or_else(stale)?;
    let (before, after) = git::patch_sides(&selected.patch)?;
    let disk_bytes = updated(disk, &before, &after)?;
    let reviewed_bytes = updated(reviewed, &before, &after)?;
    Ok((disk_bytes, reviewed_bytes))
}

fn updated(state: &State, before: &[u8], after: &[u8]) -> Result<State, IdeError> {
    // Context must still appear once, at a line boundary, in the current file.
    // A moved or ambiguous block is deliberately left for manual resolution.
    let bytes = state.bytes.as_deref().ok_or_else(stale)?;
    if after.is_empty() {
        return Err(stale());
    }
    let mut matches = bytes
        .windows(after.len())
        .enumerate()
        .filter_map(|(index, span)| {
            (span == after && (index == 0 || bytes[index - 1] == b'\n')).then_some(index)
        });
    let offset = matches.next().ok_or_else(stale)?;
    if matches.next().is_some() {
        return Err(stale());
    }
    let bytes = [&bytes[..offset], before, &bytes[offset + after.len()..]].concat();
    if bytes.len() > files::MAX_PREVIEW {
        return Err(stale());
    }
    Ok(State {
        etag: files::etag(&bytes),
        bytes: Some(bytes),
        permissions: state.permissions.clone(),
    })
}
