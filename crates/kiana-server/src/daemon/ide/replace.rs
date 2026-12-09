//! Plans guarded workspace replacements and retains the snapshots needed for undo.

mod atomic;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use hyper::StatusCode;
use kiana_tools::edit_diff::generate_unified_patch;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::event_feed::EventFeed;

use super::files::{self, DiskFile, MAX_PREVIEW};
use super::paths::{Directory, resolve, wire_path};
use super::{IdeError, Space, search};

const MAX_FILES: usize = 256;
const MAX_EDIT_BYTES: usize = 16 * 1024 * 1024;
const MAX_HISTORY_BYTES: usize = 32 * 1024 * 1024;
const MAX_HISTORY: usize = 10;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReplaceRequest {
    q: String,
    replacement: String,
    files: Option<Vec<String>>,
    expected_etags: BTreeMap<String, String>,
    dry_run: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UndoRequest {
    undo_token: String,
}

#[derive(Default)]
pub(super) struct ReplaceHistory {
    entries: VecDeque<Snapshot>,
    bytes: usize,
}

struct Snapshot {
    token: String,
    files: Vec<RestoreFile>,
    bytes: usize,
}

struct RestoreFile {
    relative: PathBuf,
    target: PathBuf,
    content: String,
    expected: String,
}

struct PlannedEdit {
    change: atomic::Edit,
    replacements: usize,
}

#[derive(Serialize)]
struct ReplaceResult {
    dry_run: bool,
    replacements: usize,
    files: Vec<FileResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    undo_token: Option<String>,
}

#[derive(Serialize)]
struct FileResult {
    path: String,
    replacements: usize,
    patch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
}

pub(super) fn replace(
    space: &Space,
    request: ReplaceRequest,
    feed: &EventFeed,
) -> Result<Value, IdeError> {
    let edits = plan(&space.root, &request)?;
    let result = edits
        .iter()
        .map(|edit| {
            let path = wire_path(&edit.change.relative);
            FileResult {
                patch: generate_unified_patch(&path, &edit.change.before, &edit.change.after),
                etag: (!request.dry_run).then(|| files::etag(edit.change.after.as_bytes())),
                path,
                replacements: edit.replacements,
            }
        })
        .collect::<Vec<_>>();
    let replacements = edits.iter().map(|edit| edit.replacements).sum();
    let undo_token = if request.dry_run || edits.is_empty() {
        None
    } else {
        let edits = edits
            .into_iter()
            .map(|edit| edit.change)
            .collect::<Vec<_>>();
        atomic::apply(&space.root, &edits)?;
        let token = uuid::Uuid::new_v4().to_string();
        let files = edits
            .into_iter()
            .map(|edit| {
                let etag = files::etag(edit.after.as_bytes());
                files::publish(feed, space, "write", &edit.relative, None, Some(&etag));
                RestoreFile {
                    relative: edit.relative,
                    target: edit.target,
                    content: edit.before,
                    expected: etag,
                }
            })
            .collect();
        space
            .replacement_history
            .lock()
            .expect("replace history")
            .push(token.clone(), files);
        Some(token)
    };
    Ok(json!(ReplaceResult {
        dry_run: request.dry_run,
        replacements,
        files: result,
        undo_token
    }))
}

pub(super) fn undo(
    space: &Space,
    request: UndoRequest,
    feed: &EventFeed,
) -> Result<Value, IdeError> {
    let mut history = space.replacement_history.lock().expect("replace history");
    let index = history
        .entries
        .iter()
        .position(|entry| entry.token == request.undo_token)
        .ok_or_else(|| IdeError::not_found("Unknown or expired replace undo token"))?;
    let snapshot = &history.entries[index];
    let changes = snapshot
        .files
        .iter()
        .map(|file| {
            let target = resolve(&space.root, &file.relative, false)?;
            if target != file.target {
                return Err(IdeError::outside());
            }
            let (_directory, anchored) = Directory::entry(&target)?;
            let disk = DiskFile::read(&anchored)?;
            check_etag(&file.expected, &disk)?;
            Ok(atomic::Edit {
                relative: file.relative.clone(),
                target,
                before: disk.content,
                after: file.content.clone(),
            })
        })
        .collect::<Result<Vec<_>, IdeError>>()?;
    atomic::apply(&space.root, &changes)?;
    let restored = changes
        .into_iter()
        .map(|edit| {
            let etag = files::etag(edit.after.as_bytes());
            files::publish(feed, space, "write", &edit.relative, None, Some(&etag));
            json!({ "path": wire_path(&edit.relative), "etag": etag })
        })
        .collect::<Vec<_>>();
    let entry = history.entries.remove(index).expect("matched snapshot");
    history.bytes -= entry.bytes;
    Ok(json!({ "ok": true, "files": restored }))
}

fn plan(root: &Path, request: &ReplaceRequest) -> Result<Vec<PlannedEdit>, IdeError> {
    if request.q.is_empty() || request.q.len() > 4096 || request.q.contains('\0') {
        return Err(IdeError::invalid(
            "A non-empty replace query without NUL is required",
        ));
    }
    if request.replacement.len() > MAX_PREVIEW || request.expected_etags.len() > MAX_FILES {
        return Err(transaction_limit());
    }
    let selected = match &request.files {
        Some(paths) => {
            if paths.len() > MAX_FILES {
                return Err(transaction_limit());
            }
            let selected = paths
                .iter()
                .map(|path| files::file_path(path))
                .collect::<Result<BTreeSet<_>, _>>()?;
            if selected.len() != paths.len() {
                return Err(IdeError::invalid("Replace paths must be unique"));
            }
            selected
        }
        None => search::matching_files(root, &request.q, MAX_FILES)?,
    };
    let expected = expected_revisions(&request.expected_etags)?;
    let expected_paths = expected.keys().cloned().collect::<BTreeSet<_>>();
    let mut targets = BTreeSet::new();
    let mut bytes = 0usize;
    let mut edits = Vec::new();
    for relative in selected.union(&expected_paths) {
        let expected = expected.get(relative).copied();
        let target = resolve(root, relative, false)?;
        let (_directory, anchored) = Directory::entry(&target)?;
        let disk = DiskFile::read(&anchored)?;
        if let Some(expected) = expected {
            check_etag(expected, &disk)?;
        }
        if !selected.contains(relative) {
            continue;
        }
        if !targets.insert(target.clone()) {
            return Err(IdeError::invalid("Replace paths alias the same file"));
        }
        let replacements = disk.content.matches(&request.q).count();
        if replacements == 0 && !disk.truncated || request.q == request.replacement {
            continue;
        }
        if disk.truncated {
            return Err(transaction_limit());
        }
        if disk.encoding != "utf-8" || disk.content.contains('\0') {
            return Err(IdeError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "E_FILE_ENCODING",
                "Replace requires UTF-8 text files",
            ));
        }
        if expected.is_none() && !request.dry_run {
            return Err(files::conflict(&disk));
        }
        let size =
            replacement_size(&disk.content, request, replacements).ok_or_else(transaction_limit)?;
        bytes += disk.content.len() + size;
        if bytes > MAX_EDIT_BYTES || size > MAX_PREVIEW {
            return Err(transaction_limit());
        }
        edits.push(PlannedEdit {
            change: atomic::Edit {
                relative: relative.clone(),
                target,
                after: disk.content.replace(&request.q, &request.replacement),
                before: disk.content,
            },
            replacements,
        });
    }
    Ok(edits)
}

fn replacement_size(content: &str, request: &ReplaceRequest, count: usize) -> Option<usize> {
    content
        .len()
        .checked_sub(request.q.len().checked_mul(count)?)?
        .checked_add(request.replacement.len().checked_mul(count)?)
}

fn expected_revisions(
    expected: &BTreeMap<String, String>,
) -> Result<BTreeMap<PathBuf, &str>, IdeError> {
    let mut by_path = BTreeMap::new();
    for (path, etag) in expected {
        let path = files::file_path(path)?;
        if etag.is_empty() || by_path.insert(path, etag.as_str()).is_some() {
            return Err(IdeError::invalid(
                "Expected ETags must be non-empty and paths unique",
            ));
        }
    }
    Ok(by_path)
}

fn check_etag(expected: &str, disk: &DiskFile) -> Result<(), IdeError> {
    if expected == disk.etag {
        return Ok(());
    }
    Err(files::conflict(disk))
}

fn transaction_limit() -> IdeError {
    IdeError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "E_REPLACE_LIMIT",
        "Workspace replace exceeds the transaction limit",
    )
}

impl ReplaceHistory {
    fn push(&mut self, token: String, files: Vec<RestoreFile>) {
        let bytes = files.iter().map(|file| file.content.len()).sum::<usize>();
        while self.entries.len() >= MAX_HISTORY || self.bytes + bytes > MAX_HISTORY_BYTES {
            let removed = self
                .entries
                .pop_front()
                .expect("single replace fits the history budget");
            self.bytes -= removed.bytes;
        }
        self.bytes += bytes;
        self.entries.push_back(Snapshot {
            token,
            files,
            bytes,
        });
    }
}

#[cfg(test)]
mod tests;
