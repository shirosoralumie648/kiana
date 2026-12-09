use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::MemoryEntry;

/// On-disk version of the code-reference locator.
pub const REFERENCE_VERSION: u32 = 1;
pub(crate) const MAX_REFERENCES: usize = 16;

/// Workspace-relative file and location to capture from the current working tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferenceRequest {
    pub file_path: String,
    pub target: ReferenceTarget,
}

/// Select a unique symbol or a one-based source line when writing a citation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReferenceTarget {
    Symbol(String),
    Line(usize),
}

/// Stored citation tied to a specific observed Git state and source line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryReference {
    pub anchor_version: u32,
    pub file_path: String,
    pub commit_sha: String,
    pub symbol_or_line_hash: MemoryReferenceLocator,
}

/// A unique line hash, optionally paired with a named symbol on that line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum MemoryReferenceLocator {
    Symbol { name: String, line_hash: String },
    LineHash(String),
}

/// Entry and revision reached through the repository/path reference index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferenceLocation {
    pub entry_id: String,
    pub entry_revision: u64,
    pub anchor: MemoryReference,
}

/// Inverted index over citation metadata, keyed by repository identity and relative path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReferenceIndex {
    repositories: BTreeMap<String, BTreeMap<String, Vec<ReferenceLocation>>>,
}

impl ReferenceIndex {
    pub fn from_entries<'a>(entries: impl IntoIterator<Item = &'a MemoryEntry>) -> Self {
        let mut index = Self::default();
        for entry in entries {
            let Some(fingerprint) = &entry.repo_fingerprint else {
                continue;
            };
            if entry.references.is_empty() {
                continue;
            }
            let paths = index.repositories.entry(fingerprint.clone()).or_default();
            for anchor in &entry.references {
                paths
                    .entry(anchor.file_path.clone())
                    .or_default()
                    .push(ReferenceLocation {
                        entry_id: entry.id.clone(),
                        entry_revision: entry.revision,
                        anchor: anchor.clone(),
                    });
            }
        }
        index
    }

    pub fn lookup(&self, repo_fingerprint: &str, file_path: &str) -> &[ReferenceLocation] {
        self.repositories
            .get(repo_fingerprint)
            .and_then(|files| files.get(file_path))
            .map_or(&[], Vec::as_slice)
    }
}

impl MemoryReference {
    pub(super) fn is_valid(&self) -> bool {
        self.anchor_version == REFERENCE_VERSION
            && is_reference_path(&self.file_path)
            && (is_hex(&self.commit_sha, 40) || is_hex(&self.commit_sha, 64))
            && match &self.symbol_or_line_hash {
                MemoryReferenceLocator::Symbol { name, line_hash } => {
                    is_symbol(name) && is_hex(line_hash, 64)
                }
                MemoryReferenceLocator::LineHash(hash) => is_hex(hash, 64),
            }
    }
}

pub(crate) fn is_reference_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1_024
        && !path
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\\' | ':'))
        && path.split('/').all(|part| {
            !part.is_empty() && !part.ends_with(['.', ' ']) && !part.eq_ignore_ascii_case(".git")
        })
        && crate::redact::redact(path) == path
}

pub(crate) fn is_symbol(symbol: &str) -> bool {
    !symbol.is_empty()
        && symbol.len() <= 256
        && symbol
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '$'))
        && crate::redact::redact(symbol) == symbol
}

pub(super) fn is_hex(value: &str, length: usize) -> bool {
    value.len() == length && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
