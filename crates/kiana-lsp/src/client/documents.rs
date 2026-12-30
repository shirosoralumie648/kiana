//! Tracks open document versions, disk stamps, and synchronization with the language server.

mod file_events;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::{fs::Metadata, time::SystemTime};

use indexmap::IndexMap;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, MutexGuard};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{EndPosition, LspClient, TextDocumentChange, apply_text_changes};
use crate::LspError;

pub use file_events::FileChangeKind;

/// Default bound on the cached open documents tracked by a client.
pub const DEFAULT_OPEN_DOCUMENT_LIMIT: usize = 64;

#[derive(Default)]
pub(super) struct DocumentStore {
    opened: RwLock<IndexMap<Url, OpenDocument>>,
    operations: Mutex<()>,
    last_version: AtomicI32,
}

#[derive(Clone)]
struct OpenDocument {
    version: i32,
    stamp: Option<DiskStamp>,
    digest: [u8; 32],
    end: EndPosition,
    text: Arc<str>,
    unsaved: bool,
    editor_refs: usize,
}

type DiskStamp = (SystemTime, u64);

fn read_disk_stamp(metadata: &Metadata) -> Option<DiskStamp> {
    Some((metadata.modified().ok()?, metadata.len()))
}

const POISONED: &str = "a panicking writer may have left the document cache inconsistent";
impl LspClient {
    fn opened(&self) -> RwLockReadGuard<'_, IndexMap<Url, OpenDocument>> {
        self.inner.documents.opened.read().expect(POISONED)
    }

    fn opened_mut(&self) -> RwLockWriteGuard<'_, IndexMap<Url, OpenDocument>> {
        self.inner.documents.opened.write().expect(POISONED)
    }

    /// Returns the current server-facing version, if the document is tracked.
    pub fn document_version(&self, uri: &Url) -> Option<i32> {
        self.opened().get(uri).map(|doc| doc.version)
    }

    /// Returns whether the document currently tracks an unsaved in-memory editor buffer.
    pub fn has_unsaved_document(&self, uri: &Url) -> bool {
        self.opened().get(uri).is_some_and(|doc| doc.unsaved)
    }

    pub(crate) fn has_any_unsaved_documents(&self) -> bool {
        self.opened()
            .values()
            .any(|doc| doc.unsaved || doc.editor_refs > 0)
    }

    pub(crate) fn document_matches(&self, uri: &Url, text: &str) -> bool {
        let digest: [u8; 32] = Sha256::digest(text.as_bytes()).into();
        self.opened()
            .get(uri)
            .is_some_and(|doc| doc.digest == digest)
    }

    pub(crate) fn open_document_paths(&self) -> Vec<PathBuf> {
        self.opened()
            .keys()
            .filter_map(|uri| uri.to_file_path().ok())
            .collect()
    }

    pub(crate) fn open_document_snapshots(&self) -> Vec<(PathBuf, Option<Arc<str>>, usize)> {
        self.opened()
            .iter()
            .filter_map(|(uri, doc)| {
                Some((
                    uri.to_file_path().ok()?,
                    doc.unsaved.then(|| Arc::clone(&doc.text)),
                    doc.editor_refs,
                ))
            })
            .collect()
    }

    /// Opens a document, then sends changes when its contents differ.
    pub async fn open_document(
        &self,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<Url, LspError> {
        self.open_document_editor(path, None, 0, cancel).await
    }

    /// Opens or updates a document using an in-memory editor buffer without reading stale disk.
    pub async fn open_document_text(
        &self,
        path: &Path,
        text: &str,
        cancel: &CancellationToken,
    ) -> Result<Url, LspError> {
        self.open_document_editor(path, Some(text), 0, cancel).await
    }

    /// Opens a document on behalf of an editor client, optionally adding shared open refs.
    pub async fn open_document_editor(
        &self,
        path: &Path,
        text: Option<&str>,
        ref_delta: usize,
        cancel: &CancellationToken,
    ) -> Result<Url, LspError> {
        let _operation = self.lock_documents(cancel).await?;
        let uri = self.document_uri(path)?;
        let caps = self.sync_capabilities();
        match text {
            Some(text) => {
                self.commit_document(
                    path,
                    &uri,
                    text.to_owned(),
                    caps,
                    None,
                    true,
                    ref_delta,
                    None,
                )?;
            }
            None => {
                let mut doc = self.sync_document(path, &uri, caps, false, cancel).await?;
                if ref_delta > 0 {
                    doc.editor_refs = doc.editor_refs.saturating_add(ref_delta);
                    self.store_document(&uri, doc);
                }
            }
        }
        Ok(uri)
    }

    /// Replaces the tracked in-memory buffer and notifies the server via `didOpen`/`didChange`.
    pub async fn change_document_text(
        &self,
        path: &Path,
        text: &str,
        cancel: &CancellationToken,
    ) -> Result<Url, LspError> {
        let change = TextDocumentChange {
            range: None,
            text: text.to_owned(),
        };
        self.change_document_content(path, &[change], cancel).await
    }

    /// Applies full or incremental UTF-16 editor changes to the tracked in-memory buffer.
    pub async fn change_document_content(
        &self,
        path: &Path,
        changes: &[TextDocumentChange],
        cancel: &CancellationToken,
    ) -> Result<Url, LspError> {
        let _operation = self.lock_documents(cancel).await?;
        let uri = self.document_uri(path)?;
        if changes.is_empty() {
            return Ok(uri);
        }
        let caps = self.sync_capabilities();
        let previous = self.opened().get(&uri).cloned();
        let mut buffer = match &previous {
            Some(doc) => doc.text.to_string(),
            None if changes[0].range.is_none() => String::new(),
            None => {
                self.read_disk(
                    cancel,
                    tokio::fs::read_to_string(self.inner.root.join(path)),
                )
                .await?
            }
        };
        apply_text_changes(&mut buffer, changes);
        let incremental = (previous.is_some()
            && caps.change == ChangeKind::Incremental
            && changes.iter().all(|c| c.range.is_some()))
        .then_some(changes);
        self.commit_document(path, &uri, buffer, caps, None, true, 0, incremental)?;
        Ok(uri)
    }

    /// Closes a tracked document when no editor client still holds it open.
    pub async fn close_document(
        &self,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<(), LspError> {
        self.close_document_editor(path, false, cancel).await
    }

    /// Releases an optional editor ref and sends `didClose` once no editor references remain.
    pub async fn close_document_editor(
        &self,
        path: &Path,
        release_ref: bool,
        cancel: &CancellationToken,
    ) -> Result<(), LspError> {
        let _operation = self.lock_documents(cancel).await?;
        let uri = self.document_uri(path)?;
        let should_close = if release_ref {
            self.release_editor_ref(&uri)
        } else {
            self.opened()
                .get(&uri)
                .is_some_and(|doc| doc.editor_refs == 0)
        };
        if should_close {
            self.close_tracked_document(&uri, self.sync_capabilities().open_close)?;
        }
        Ok(())
    }

    /// Synchronously releases one editor reference (e.g. on socket drop).
    /// Returns `true` when the document is still tracked and has reached zero editor references.
    pub fn release_editor_ref(&self, uri: &Url) -> bool {
        let mut opened = self.opened_mut();
        let Some(doc) = opened.get_mut(uri) else {
            return false;
        };
        doc.editor_refs = doc.editor_refs.saturating_sub(1);
        doc.editor_refs == 0
    }

    /// Synchronizes the saved file and notifies the server if it accepts save notifications.
    pub async fn save_document(
        &self,
        path: &Path,
        cancel: &CancellationToken,
    ) -> Result<(), LspError> {
        self.save_document_text(path, None, cancel).await
    }

    /// Synchronizes a saved file, using explicit editor text when supplied, and sends `didSave`.
    pub async fn save_document_text(
        &self,
        path: &Path,
        text: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<(), LspError> {
        let _operation = self.lock_documents(cancel).await?;
        let uri = self.document_uri(path)?;
        let caps = self.sync_capabilities();
        let Some(text) = text else {
            return self.save_tracked_document(path, &uri, caps, cancel).await;
        };
        let previous_version = self.document_version(&uri);
        let stamp = tokio::fs::metadata(self.inner.root.join(path))
            .await
            .ok()
            .and_then(|meta| read_disk_stamp(&meta));
        let doc = self.commit_document(path, &uri, text.to_owned(), caps, stamp, false, 0, None)?;
        self.send_did_save(&uri, previous_version, &doc, caps)
    }

    async fn save_tracked_document(
        &self,
        path: &Path,
        uri: &Url,
        caps: SyncCapabilities,
        cancel: &CancellationToken,
    ) -> Result<(), LspError> {
        let previous_version = self.document_version(uri);
        let doc = self.sync_document(path, uri, caps, true, cancel).await?;
        self.send_did_save(uri, previous_version, &doc, caps)
    }

    fn send_did_save(
        &self,
        uri: &Url,
        previous_version: Option<i32>,
        doc: &OpenDocument,
        caps: SyncCapabilities,
    ) -> Result<(), LspError> {
        if caps.save != SaveKind::Disabled {
            if previous_version == Some(doc.version) {
                self.inner
                    .connection
                    .diagnostics
                    .set_document_version(uri, doc.version);
            }
            let mut params = document_identifier(uri);
            if caps.save == SaveKind::WithText {
                params["text"] = json!(doc.text.as_ref());
            }
            self.notify("textDocument/didSave", params)?;
        }
        Ok(())
    }

    fn sync_capabilities(&self) -> SyncCapabilities {
        SyncCapabilities::read(self.server_capabilities().get("textDocumentSync"))
    }

    pub(in crate::client) async fn lock_documents(
        &self,
        cancel: &CancellationToken,
    ) -> Result<MutexGuard<'_, ()>, LspError> {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(LspError::Cancelled),
            () = self.inner.connection.closed.cancelled() => Err(self.inner.connection.closed_error()),
            guard = self.inner.documents.operations.lock() => Ok(guard),
        }
    }

    async fn read_disk<T>(
        &self,
        cancel: &CancellationToken,
        fut: impl std::future::Future<Output = std::io::Result<T>>,
    ) -> Result<T, LspError> {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(LspError::Cancelled),
            () = self.inner.connection.closed.cancelled() => Err(self.inner.connection.closed_error()),
            res = fut => res.map_err(|e| LspError::io("read document", e)),
        }
    }

    async fn sync_document(
        &self,
        path: &Path,
        uri: &Url,
        caps: SyncCapabilities,
        force_disk_refresh: bool,
        cancel: &CancellationToken,
    ) -> Result<OpenDocument, LspError> {
        let full_path = self.inner.root.join(path);
        let previous = self.opened().get(uri).cloned();
        if let Some(doc) = &previous
            && !force_disk_refresh
            && doc.unsaved
        {
            self.store_document(uri, doc.clone());
            return Ok(doc.clone());
        }
        let metadata = self
            .read_disk(cancel, tokio::fs::metadata(&full_path))
            .await?;
        let stamp = read_disk_stamp(&metadata);
        if let Some(doc) = &previous
            && !force_disk_refresh
            && stamp.is_some()
            && doc.stamp == stamp
        {
            self.store_document(uri, doc.clone());
            return Ok(doc.clone());
        }
        let text = self
            .read_disk(cancel, tokio::fs::read_to_string(&full_path))
            .await?;
        self.commit_document(path, uri, text, caps, stamp, false, 0, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_document(
        &self,
        path: &Path,
        uri: &Url,
        text: String,
        caps: SyncCapabilities,
        stamp: Option<DiskStamp>,
        unsaved: bool,
        ref_delta: usize,
        incremental: Option<&[TextDocumentChange]>,
    ) -> Result<OpenDocument, LspError> {
        let full_path = self.inner.root.join(path);
        let previous = self.opened().get(uri).cloned();
        let digest: [u8; 32] = Sha256::digest(text.as_bytes()).into();
        if let Some(mut doc) = previous.as_ref().filter(|d| d.digest == digest).cloned() {
            doc.unsaved = unsaved;
            if stamp.is_some() {
                doc.stamp = stamp;
            }
            doc.editor_refs = doc.editor_refs.saturating_add(ref_delta);
            self.store_document(uri, doc.clone());
            return Ok(doc);
        }
        let version = self.send_document_update(
            &full_path,
            uri,
            &text,
            caps,
            previous.as_ref(),
            incremental,
        )?;
        let end = if caps.change == ChangeKind::Incremental {
            EndPosition::of(&text)
        } else {
            Default::default()
        };
        let editor_refs = previous
            .as_ref()
            .map_or(0, |d| d.editor_refs)
            .saturating_add(ref_delta);
        let doc = OpenDocument {
            version,
            stamp,
            digest,
            end,
            text: Arc::from(text),
            unsaved,
            editor_refs,
        };
        self.store_document(uri, doc.clone());
        Ok(doc)
    }

    fn send_document_update(
        &self,
        path: &Path,
        uri: &Url,
        text: &str,
        caps: SyncCapabilities,
        previous: Option<&OpenDocument>,
        incremental: Option<&[TextDocumentChange]>,
    ) -> Result<i32, LspError> {
        let diagnostics = &self.inner.connection.diagnostics;
        let version = self
            .inner
            .documents
            .last_version
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |prev| {
                prev.checked_add(1)
            })
            .map(|prev| prev + 1)
            .map_err(|_| LspError::Protocol("document versions exhausted".to_owned()))?;
        if previous.is_none() || caps.change == ChangeKind::None {
            if previous.is_none()
                && let Some(oldest) = self.least_recently_used()
            {
                self.close_tracked_document(&oldest, caps.open_close)?;
            } else if previous.is_some() && caps.open_close {
                self.close_tracked_document(uri, true)?;
            }
            diagnostics.set_document_version(uri, version);
            if caps.open_close {
                self.notify(
                    "textDocument/didOpen",
                    json!({ "textDocument": {
                        "uri": uri.as_str(),
                        "languageId": self.inner.config.language_id(path),
                        "version": version,
                        "text": text,
                    } }),
                )?;
            }
            return Ok(version);
        }
        let content_changes = match incremental {
            Some(changes) if !changes.is_empty() => changes
                .iter()
                .map(|c| match c.range {
                    Some(range) => json!({ "range": range, "text": c.text }),
                    None => json!({ "text": c.text }),
                })
                .collect(),
            _ => {
                let mut change = json!({ "text": text });
                if caps.change == ChangeKind::Incremental {
                    let end = previous.expect("checked above").end;
                    change["range"] = json!({
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": end.line, "character": end.character },
                    });
                }
                vec![change]
            }
        };
        diagnostics.set_document_version(uri, version);
        self.notify(
            "textDocument/didChange",
            json!({
                "textDocument": { "uri": uri.as_str(), "version": version },
                "contentChanges": content_changes,
            }),
        )?;
        Ok(version)
    }

    fn least_recently_used(&self) -> Option<Url> {
        let opened = self.opened();
        if opened.len() >= DEFAULT_OPEN_DOCUMENT_LIMIT {
            return opened
                .iter()
                .find(|(_, doc)| doc.editor_refs == 0 && !doc.unsaved)
                .or_else(|| opened.first())
                .map(|(uri, _)| uri.clone());
        }
        None
    }

    fn store_document(&self, uri: &Url, document: OpenDocument) {
        let mut opened = self.opened_mut();
        opened.shift_remove(uri);
        opened.insert(uri.clone(), document);
    }

    fn close_tracked_document(&self, uri: &Url, notify: bool) -> Result<(), LspError> {
        if notify {
            self.notify("textDocument/didClose", document_identifier(uri))?;
        }
        self.opened_mut().shift_remove(uri);
        self.inner.connection.diagnostics.close_document(uri);
        Ok(())
    }
}

fn document_identifier(uri: &Url) -> Value {
    json!({ "textDocument": { "uri": uri.as_str() } })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChangeKind {
    None,
    Full,
    Incremental,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveKind {
    Disabled,
    WithoutText,
    WithText,
}

#[derive(Clone, Copy)]
struct SyncCapabilities {
    open_close: bool,
    change: ChangeKind,
    save: SaveKind,
}

impl SyncCapabilities {
    fn read(capability: Option<&Value>) -> Self {
        let kind_of = |v: u64| match v {
            1 => ChangeKind::Full,
            2 => ChangeKind::Incremental,
            _ => ChangeKind::None,
        };
        let Some(cap) = capability.filter(|v| !v.is_null()) else {
            return Self {
                open_close: true,
                change: ChangeKind::Full,
                save: SaveKind::WithoutText,
            };
        };
        if let Some(kind) = cap.as_u64() {
            let change = kind_of(kind);
            let open_close = change != ChangeKind::None;
            return Self {
                change,
                open_close,
                save: if open_close {
                    SaveKind::WithoutText
                } else {
                    SaveKind::Disabled
                },
            };
        }
        let save = match &cap["save"] {
            Value::Bool(true) => SaveKind::WithoutText,
            opts if opts.is_object() => {
                if opts["includeText"] == true {
                    SaveKind::WithText
                } else {
                    SaveKind::WithoutText
                }
            }
            _ => SaveKind::Disabled,
        };
        Self {
            open_close: cap["openClose"] == true,
            change: kind_of(cap["change"].as_u64().unwrap_or_default()),
            save,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_range_uses_lsp_line_endings_and_utf16() {
        let end = EndPosition::of("first\r\nstill\rlast\n汉😀");
        assert_eq!((end.line, end.character), (3, 3));
        let end = EndPosition::of("final\r\n");
        assert_eq!((end.line, end.character), (1, 0));
    }

    #[test]
    fn synchronization_distinguishes_legacy_and_explicit_options() {
        let legacy = SyncCapabilities::read(None);
        assert!(legacy.open_close);
        assert!(legacy.change == ChangeKind::Full);
        assert!(legacy.save == SaveKind::WithoutText);

        let incremental = SyncCapabilities::read(Some(&json!(2)));
        assert!(incremental.open_close);
        assert!(incremental.change == ChangeKind::Incremental);

        let explicit = SyncCapabilities::read(Some(&json!({"save": {"includeText": true}})));
        assert!(!explicit.open_close);
        assert!(explicit.change == ChangeKind::None);
        assert!(explicit.save == SaveKind::WithText);
    }

    #[test]
    fn incremental_utf16_changes_handle_crlf_and_surrogate_pairs() {
        use crate::normalize::{Position, Range};

        let mut buffer = "alpha\r\na😀b\nend".to_owned();
        let changes = vec![
            TextDocumentChange {
                range: Some(Range {
                    start: Position {
                        line: 1,
                        character: 1,
                    },
                    end: Position {
                        line: 1,
                        character: 3,
                    },
                }),
                text: "🚀".to_owned(),
            },
            TextDocumentChange {
                range: Some(Range {
                    start: Position {
                        line: 2,
                        character: 0,
                    },
                    end: Position {
                        line: 2,
                        character: 3,
                    },
                }),
                text: "tail".to_owned(),
            },
        ];
        apply_text_changes(&mut buffer, &changes);
        assert_eq!(buffer, "alpha\r\na🚀b\ntail");

        apply_text_changes(
            &mut buffer,
            &[TextDocumentChange {
                range: None,
                text: "replaced".to_owned(),
            }],
        );
        assert_eq!(buffer, "replaced");
    }
}
