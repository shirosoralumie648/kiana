//! Normalize paths, identify edges and merge repeated observations.

use super::*;

pub(super) fn merge_edge(existing: &mut RelationEdge, incoming: RelationEdge) {
    let incoming_is_lsp = incoming
        .notes
        .as_deref()
        .is_some_and(|note| note.starts_with("lsp"));
    let existing_is_lsp = existing
        .notes
        .as_deref()
        .is_some_and(|note| note.starts_with("lsp"));

    if existing.range.is_none() || (incoming_is_lsp && !existing_is_lsp && incoming.range.is_some())
    {
        existing.range = incoming.range;
    }
    if existing.file_revision.is_none() {
        existing.file_revision = incoming.file_revision;
    }
    if existing.observed_workspace_revision.is_none() {
        existing.observed_workspace_revision = incoming.observed_workspace_revision;
    } else if let (Some(a), Some(b)) = (
        existing.observed_workspace_revision,
        incoming.observed_workspace_revision,
    ) {
        existing.observed_workspace_revision = Some(a.max(b));
    }
    if existing.evidence_ref.is_none() {
        existing.evidence_ref = incoming.evidence_ref;
    }
    if existing.confidence.is_none()
        || incoming.confidence.unwrap_or(0) > existing.confidence.unwrap_or(0)
    {
        existing.confidence = incoming.confidence;
    }
    if (incoming_is_lsp && !existing_is_lsp) || existing.notes.is_none() {
        existing.notes = incoming.notes;
    }
    existing.stale = existing.stale && incoming.stale;
}

pub(super) fn compute_edge_id(
    from: &RelationNodeRef,
    to: &RelationNodeRef,
    kind: RelationKind,
    source: RelationSource,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(from.identity_key().as_bytes());
    hasher.update(b"\0");
    hasher.update(to.identity_key().as_bytes());
    hasher.update(b"\0");
    hasher.update(format!("{kind:?}\0{source:?}").as_bytes());
    let digest = hasher.finalize();
    format!("rel_{}", hex_prefix(&digest, 12))
}

/// Computes lowercase hex SHA-256 of arbitrary bytes.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex_encode(&digest)
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub(super) fn hex_prefix(bytes: &[u8], byte_count: usize) -> String {
    let len = byte_count.min(bytes.len());
    hex_encode(&bytes[..len])
}

/// Normalizes a workspace-relative path to POSIX forward slashes without leading `./`.
pub(crate) fn normalize_rel_path(raw: &str) -> String {
    let mut normalized = raw.replace('\\', "/");
    while let Some(stripped) = normalized.strip_prefix("./") {
        normalized = stripped.to_owned();
    }
    while normalized.starts_with('/') {
        normalized.remove(0);
    }
    normalized
}

/// Returns `(start_byte, end_byte_excluding_newline)` for each 1-based line in `source`.
pub(crate) fn line_byte_spans(source: &str) -> Vec<(usize, usize)> {
    if source.is_empty() {
        return Vec::new();
    }
    let bytes = source.as_bytes();
    let mut spans = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            let end = if i > start && bytes[i - 1] == b'\r' {
                i - 1
            } else {
                i
            };
            spans.push((start, end));
            start = i + 1;
        }
        i += 1;
    }
    if start < bytes.len() {
        let end = if bytes[bytes.len() - 1] == b'\r' {
            bytes.len() - 1
        } else {
            bytes.len()
        };
        spans.push((start, end));
    }
    spans
}
