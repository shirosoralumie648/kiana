//! Applies, stages, discards, and tracks undo for selected Git hunks.

mod disk;
mod patch;

use std::collections::VecDeque;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::event_feed::EventFeed;

use super::super::{Space, files};
use super::index::{IndexLock, entries, index_command, restore_entries};
use super::{IdeError, Repository, git_conflict, git_failed, git_input, wire_path, workspace_file};
use disk::DiskState;
pub(in crate::daemon::transport::ide) use disk::patch_sides;
use patch::SelectedHunk;

const UNDO_STEPS: usize = 10;

#[derive(Default)]
pub(in crate::daemon::transport::ide) struct UndoStack(VecDeque<Undo>);

struct Undo {
    id: String,
    path: String,
    operation: Operation,
}

enum Operation {
    Disk { before: DiskState, after: DiskState },
    Index { before: Vec<u8>, after: Vec<u8> },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::daemon::transport::ide) struct HunkRequest {
    path: String,
    hunk_id: String,
    action: Action,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Action {
    Accept,
    Revert,
    Stage,
    Unstage,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::daemon::transport::ide) struct UndoRequest {
    undo_id: String,
}

pub(in crate::daemon::transport::ide) fn hunk(
    space: &Space,
    request: HunkRequest,
    feed: &EventFeed,
) -> Result<Value, IdeError> {
    let (relative, target) = workspace_file(&space.root, &request.path, true)?;
    let path = wire_path(&relative);
    let repository = Repository::discover(&space.root)?.ok_or_else(git_failed)?;
    let index = IndexLock::acquire(&repository)?;
    let selected = SelectedHunk::read(&space.root, &repository, &path, &request)?;
    let operation = if matches!(request.action, Action::Revert) {
        let before = DiskState::read(&target)?;
        let after = before.reverse(&selected)?;
        after.install(&target, &before)?;
        publish(feed, space, &relative, &after);
        Operation::Disk { before, after }
    } else {
        let repo_path = wire_path(&repository.prefix.join(&relative));
        let patch = selected.index_patch(&repo_path, disk::executable(&target));
        change_index(&repository, index, &repo_path, &patch, request.action)?
    };
    let id = uuid::Uuid::new_v4().to_string();
    let mut stack = space.git_undo.lock().expect("Git undo stack");
    if stack.0.len() == UNDO_STEPS {
        stack.0.pop_front();
    }
    stack.0.push_back(Undo {
        id: id.clone(),
        path,
        operation,
    });
    Ok(json!({ "ok": true, "undo_id": id }))
}

fn change_index(
    repository: &Repository,
    mut lock: IndexLock,
    path: &str,
    patch: &str,
    action: Action,
) -> Result<Operation, IdeError> {
    let index = lock.current()?;
    let before = entries(repository, &index, path)?;
    let mut command = index_command(repository, &index);
    command.args(["apply", "--cached", "--whitespace=nowarn"]);
    if matches!(action, Action::Unstage) {
        command.arg("--reverse");
    }
    git_input(command.arg("-"), patch.as_bytes())
        .map_err(|_| git_conflict("The hunk no longer applies to the Git index"))?;
    let after = entries(repository, &index, path)?;
    if before == after {
        return Err(git_conflict("The hunk produced no index change"));
    }
    lock.prepare(&index)?;
    lock.install()?;
    Ok(Operation::Index { before, after })
}

pub(in crate::daemon::transport::ide) fn undo(
    space: &Space,
    request: UndoRequest,
    feed: &EventFeed,
) -> Result<Value, IdeError> {
    let mut stack = space.git_undo.lock().expect("Git undo stack");
    let position = stack
        .0
        .iter()
        .position(|undo| undo.id == request.undo_id)
        .ok_or_else(|| IdeError::not_found("Unknown or expired Git undo ID"))?;
    let undo = &stack.0[position];
    let (relative, target) = workspace_file(&space.root, &undo.path, true)?;
    match &undo.operation {
        Operation::Disk { before, after } => {
            before.install(&target, after)?;
            publish(feed, space, &relative, before);
        }
        Operation::Index { before, after } => {
            let repository = Repository::discover(&space.root)?.ok_or_else(git_failed)?;
            let mut lock = IndexLock::acquire(&repository)?;
            let index = lock.current()?;
            let path = wire_path(&repository.prefix.join(relative));
            if entries(&repository, &index, &path)? != *after {
                return Err(git_conflict(
                    "The staged file changed after the hunk action",
                ));
            }
            restore_entries(&repository, &index, &path, before)?;
            lock.prepare(&index)?;
            lock.install()?;
        }
    }
    stack.0.remove(position);
    Ok(json!({ "ok": true }))
}

fn publish(feed: &EventFeed, space: &Space, relative: &std::path::Path, state: &DiskState) {
    let etag = state.bytes().map(files::etag);
    let operation = if etag.is_some() { "write" } else { "delete" };
    files::publish(feed, space, operation, relative, None, etag.as_deref());
}
