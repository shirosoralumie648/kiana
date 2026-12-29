//! Turn-local file review. Source attribution and disk comparison are independent.

mod checkpoint_undo;
mod hunks;
mod snapshot;
mod write;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::event_feed::EventFeed;
use kiana_session::checkpoint::RestoreUndoFile;

use super::{Ide, IdeError, Space};
use snapshot::{Snapshot, State};

const RETAINED_TURNS: usize = 5;

#[derive(Default)]
pub(super) struct History {
    turns: VecDeque<Turn>,
    undo: Option<write::Undo>,
}

struct Turn {
    id: String,
    before: Snapshot,
    after: Option<Snapshot>,
    partial: BTreeMap<String, State>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Token {
    turn: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct File {
    turn: String,
    path: String,
}

pub(super) fn start(space: &Space) -> Result<Value, IdeError> {
    let before = snapshot::scan(&space.root, None)?;
    let id = uuid::Uuid::new_v4().to_string();
    let mut history = crate::lock_unpoisoned(&space.review_history);
    if history.turns.len() >= RETAINED_TURNS {
        history.turns.pop_front();
    }
    history.turns.push_back(Turn {
        id: id.clone(),
        before,
        after: None,
        partial: BTreeMap::new(),
    });
    Ok(json!({ "turn": id }))
}

pub(super) fn finish(space: &Space, request: Token) -> Result<Value, IdeError> {
    let mut history = crate::lock_unpoisoned(&space.review_history);
    let turn = history.turn_mut(&request.turn)?;
    if turn.after.is_none() {
        let mut after = snapshot::scan(&space.root, Some(&turn.before))?;
        turn.before.files.retain(|path, state| {
            if equal(Some(state), after.files.get(path))
                && turn.before.git_status.get(path) == after.git_status.get(path)
            {
                after.files.remove(path);
                false
            } else {
                true
            }
        });
        turn.after = Some(after);
    }
    let after = turn.after.as_ref().expect("completed snapshot");
    let paths: BTreeSet<_> = turn
        .before
        .files
        .keys()
        .chain(after.files.keys())
        .chain(turn.before.unsupported.iter())
        .chain(after.unsupported.iter())
        .chain(turn.before.preexisting.keys())
        .chain(after.preexisting.keys())
        .collect();
    let mut files: Vec<_> = paths
        .into_iter()
        .filter_map(|path| {
            if !turn.before.known(path) || !after.known(path) {
                return None;
            }
            let before = turn.before.files.get(path);
            let current = after.files.get(path);
            let unsupported_before = turn.before.unsupported.contains(path);
            let unsupported_after = after.unsupported.contains(path);
            let git_changed = turn.before.git
                && after.git
                && turn.before.git_status.get(path) != after.git_status.get(path);
            if !unsupported_before && !unsupported_after && !git_changed && equal(before, current) {
                return None;
            }
            if unsupported_before || unsupported_after {
                return (unsupported_before != unsupported_after).then(|| json!({
                    "path": path, "status": "modified", "kind": "unsupported", "restorable": false,
                    "preexisting": turn.before.preexisting.contains_key(path),
                }));
            }
            let index_only = git_changed && equal(before, current);
            if index_only {
                return Some(json!({
                    "path": path, "status": "source_control_only", "kind": "unsupported",
                    "restorable": false, "preexisting": turn.before.preexisting.contains_key(path),
                }));
            }
            let status = match (before, current) {
                (None, Some(_)) => "added",
                (Some(_), None) => "deleted",
                _ => "modified",
            };
            let restorable = !turn.before.incomplete
                && !after.incomplete
                && before.into_iter().chain(current).all(|s| s.bytes.is_some());
            Some(json!({
                "path": path, "status": status, "kind": current.or(before)?.kind(),
                "etag": current.map(|s| &s.etag), "restorable": restorable,
                "preexisting": turn.before.preexisting.contains_key(path),
            }))
        })
        .collect();
    pair_renames(&mut files, &turn.before, after);
    Ok(json!({
        "files": files,
        "preexisting": turn.before.preexisting,
        "git": turn.before.git && after.git,
        "incomplete": turn.before.incomplete || after.incomplete,
    }))
}

// Only unique, byte-identical additions and deletions get a possible rename hint.
fn pair_renames(files: &mut [Value], before: &Snapshot, after: &Snapshot) {
    let mut deleted = BTreeMap::<&str, Vec<usize>>::new();
    let mut added = BTreeMap::<&str, Vec<usize>>::new();
    for (index, file) in files.iter().enumerate() {
        let Some(path) = file["path"].as_str() else {
            continue;
        };
        match file["status"].as_str() {
            Some("deleted") => deleted
                .entry(&before.files[path].etag)
                .or_default()
                .push(index),
            Some("added") => added
                .entry(&after.files[path].etag)
                .or_default()
                .push(index),
            _ => {}
        }
    }
    for (etag, indices) in deleted {
        if let ([old], Some([new])) = (indices.as_slice(), added.get(etag).map(Vec::as_slice)) {
            let old_path = files[*old]["path"].clone();
            files[*old]["paired_path"] = files[*new]["path"].clone();
            files[*new]["paired_path"] = old_path;
        }
    }
}

pub(super) fn file(space: &Space, request: File) -> Result<Value, IdeError> {
    let history = crate::lock_unpoisoned(&space.review_history);
    let turn = history.turn(&request.turn)?;
    let (before, after) = turn.sides(&request.path)?;
    Ok(preview(
        &request.path,
        before,
        turn.partial.get(&request.path).or(after),
    ))
}

fn preview(path: &str, before: Option<&State>, after: Option<&State>) -> Value {
    let (before_text, after_text) = (text(before), text(after));
    let hunks = hunks::changes(path, before_text, after_text);
    json!({
        "before": before_text, "after": after_text, "hunks": hunks,
        "beforeHex": before_text.is_none().then(|| hex_preview(before)).flatten(),
        "afterHex": after_text.is_none().then(|| hex_preview(after)).flatten(),
    })
}

fn hex_preview(state: Option<&State>) -> Option<String> {
    use std::fmt::Write as _;
    const MAX_BYTES: usize = 4096;
    let bytes = state?.bytes.as_deref()?;
    let mut preview = String::new();
    for (row, chunk) in bytes[..bytes.len().min(MAX_BYTES)].chunks(16).enumerate() {
        let offset = row * 16;
        let _ = writeln!(preview, "{offset:08x}  {}", hex::encode(chunk));
    }
    if bytes.len() > MAX_BYTES {
        let _ = writeln!(preview, "… {} bytes", bytes.len());
    }
    Some(preview)
}

fn text(state: Option<&State>) -> Option<&str> {
    let Some(state) = state else {
        return Some("");
    };
    let bytes = state.bytes.as_deref()?;
    (!bytes.contains(&0))
        .then(|| std::str::from_utf8(bytes).ok())
        .flatten()
}

fn equal(before: Option<&State>, after: Option<&State>) -> bool {
    match (before, after) {
        (Some(before), Some(after)) => {
            before.etag == after.etag && before.permissions == after.permissions
        }
        (None, None) => true,
        _ => false,
    }
}

impl History {
    fn turn(&self, id: &str) -> Result<&Turn, IdeError> {
        self.turns
            .iter()
            .find(|turn| turn.id == id)
            .ok_or_else(expired)
    }

    fn turn_mut(&mut self, id: &str) -> Result<&mut Turn, IdeError> {
        self.turns
            .iter_mut()
            .find(|turn| turn.id == id)
            .ok_or_else(expired)
    }
}

impl Turn {
    fn sides(&self, path: &str) -> Result<(Option<&State>, Option<&State>), IdeError> {
        let after = self.after.as_ref().ok_or_else(expired)?;
        if !self.before.known(path) || !after.known(path) {
            return Err(IdeError::not_found("Review path was not verified"));
        }
        if self.before.unsupported.contains(path) || after.unsupported.contains(path) {
            return Err(IdeError::invalid(
                "This review path has an unsupported file type",
            ));
        }
        let (before, after) = (self.before.files.get(path), after.files.get(path));
        if equal(before, after) {
            return Err(IdeError::not_found("No recorded change for this file"));
        }
        Ok((before, after))
    }
}

fn expired() -> IdeError {
    IdeError::not_found("Unknown, expired, or unfinished review turn")
}

pub(super) fn restore(
    space: &Space,
    request: write::Request,
    feed: &EventFeed,
) -> Result<Value, IdeError> {
    write::apply(space, request, feed)
}

impl Ide {
    pub(in crate::daemon) fn undo_checkpoint_files(
        &self,
        space_id: &str,
        entries: &mut Vec<RestoreUndoFile>,
        feed: &EventFeed,
    ) -> Result<(), IdeError> {
        let space = self.space(space_id)?;
        if space.id != self.default.id && !space.trusted() {
            return Err(IdeError::outside());
        }
        let _guard = self.mutation.write().expect("workspace mutations");
        checkpoint_undo::apply(&space, entries, feed)
    }
}

#[cfg(test)]
mod tests;
