//! Local, read-only, explicitly scoped literal memory inspection.
//!
//! Queries are neither retained nor logged. A result is an inspection hint,
//! not authorization to delete; any later mutation must independently pin the
//! observed content and pass the normal permission gate.
use super::{
    MemoryAdmin, MemoryAdminError, MemoryEntryView, MemoryScope, parse_topic, read_topic,
    validate_id,
};
use kiana_memory::{MemoryEntry, ScopePaths, WriteSource, content_digest};
use std::fs;
use std::io;

/// Version of the whole serialized entry, for a subsequent explicit review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryLiteralVersion {
    /// Entry revision, which alone is insufficient if an ID is recreated.
    pub revision: u64,
    /// Digest of the complete canonical entry, compatible with the store's
    /// pinned-entry check. Keep this transient and do not display it by default.
    pub entry_digest: String,
}

/// Only the identity, scope and transient version of one matching entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryLiteralMatch {
    pub name: String,
    pub id: String,
    pub scope: MemoryScope,
    pub version: MemoryLiteralVersion,
}

/// A missing scope is distinct from an initialized scope with no matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryLiteralResults {
    Uninitialized,
    Matches(Vec<MemoryLiteralMatch>),
}

impl MemoryAdmin {
    fn check_root(&self, scope: MemoryScope) -> Result<(), MemoryAdminError> {
        if let Some(paths) = self.paths(scope) {
            check_directory(&paths.root)?;
        }
        Ok(())
    }

    /// Commit after explicit, single-item confirmation in the active session.
    /// Never fall back to a trusted administrative store if the scope or the
    /// session is disabled. Do not include the search string in the audit.
    pub(crate) fn forget_confirmed(
        &self,
        selected: &MemoryLiteralMatch,
    ) -> Result<usize, MemoryAdminError> {
        self.load_literal_match(selected)?;
        let memory = self
            .session
            .as_ref()
            .ok_or_else(|| MemoryAdminError::Io("No active memory session".into()))?;
        let scope = selected.scope;
        let active = memory
            .scope(scope)
            .map_err(|e| MemoryAdminError::from_memory(scope, e))?;
        if active.service.store().paths().root != self.root(scope) {
            return Err(MemoryAdminError::PinnedEntryChanged);
        }
        memory
            .forget_reviewed(
                scope,
                &selected.id,
                "confirmed local memory review",
                WriteSource::Approval,
                Some(&selected.version.entry_digest),
            )
            .map(|report| report.removed.len())
            .map_err(|e| MemoryAdminError::from_memory(scope, e))
    }

    /// Search exactly one explicitly selected local scope by case-sensitive,
    /// literal substring of title, ID, description or body. Empty queries are rejected.
    /// Neither the query nor matching bodies are returned or written anywhere.
    pub fn search_literal(
        &self,
        scope: MemoryScope,
        query: &str,
    ) -> Result<MemoryLiteralResults, MemoryAdminError> {
        if query.is_empty() {
            return Err(MemoryAdminError::InvalidFormat {
                reason: "A nonempty literal query is required.".into(),
                saved_path: None,
            });
        }
        self.check_root(scope)?;
        let Some(store) = self.open_existing(scope)? else {
            return Ok(MemoryLiteralResults::Uninitialized);
        };
        let mut hits = read_matching(store.paths(), query)?;
        hits.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(MemoryLiteralResults::Matches(hits))
    }

    /// Re-read only a selected match and fail if its complete entry changed.
    /// Returned content is for the user's explicit inspection; this method
    /// does not approve or perform deletion.
    pub fn load_literal_match(
        &self,
        selected: &MemoryLiteralMatch,
    ) -> Result<MemoryEntryView, MemoryAdminError> {
        validate_id(&selected.id)?;
        self.check_root(selected.scope)?;
        let store = self.require_existing(selected.scope)?;
        check_topics(store.paths())?;
        let path = store.paths().entry_path(&selected.id);
        let bytes = read_topic(&path, selected.scope, &selected.id)?;
        let entry = parse_topic(&path, &selected.id, &bytes)?;
        if entry.name != selected.name || entry_version(&entry) != selected.version {
            return Err(MemoryAdminError::PinnedEntryChanged);
        }
        Ok(MemoryEntryView {
            preference_scope: entry.preference_scope.clone(),
            recall: super::RecallState::for_entry(&entry),
            id: entry.id,
            name: entry.name,
            description: entry.description,
            mtype: entry.mtype.as_str().into(),
            revision: entry.revision,
            bytes: entry.body.len(),
            body: entry.body,
            path,
        })
    }
}

fn entry_version(entry: &MemoryEntry) -> MemoryLiteralVersion {
    MemoryLiteralVersion {
        revision: entry.revision,
        entry_digest: content_digest(&entry.to_file_bytes()),
    }
}

// The explicitly chosen root and its topics directory must not redirect
// to another scope. read_topic independently refuses symlinked files.
fn check_directory(path: &std::path::Path) -> Result<bool, MemoryAdminError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(true),
        Ok(_) => Err(MemoryAdminError::Io(
            "Expected a local memory directory".into(),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(MemoryAdminError::io(path, error)),
    }
}

fn check_topics(paths: &ScopePaths) -> Result<bool, MemoryAdminError> {
    check_directory(&paths.topics_dir)
}

fn read_matching(
    paths: &ScopePaths,
    query: &str,
) -> Result<Vec<MemoryLiteralMatch>, MemoryAdminError> {
    if !check_topics(paths)? {
        return Ok(Vec::new());
    }
    let mut matches = Vec::new();
    super::topics::visit_topics(paths, true, |_, entry| {
        if entry.id.contains(query)
            || entry.name.contains(query)
            || entry.body.contains(query)
            || entry.description.contains(query)
        {
            let version = entry_version(&entry);
            matches.push(MemoryLiteralMatch {
                name: entry.name,
                id: entry.id,
                scope: paths.scope,
                version,
            });
        }
    })?;
    Ok(matches)
}
