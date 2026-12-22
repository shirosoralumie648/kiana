//! Applies previously captured review choices with an anchored, guarded write.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::event_feed::EventFeed;

use super::super::{IdeError, Space, files, git, paths};
use super::{History, State, hunks, preview};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::daemon::transport::ide) enum Request {
    Revert {
        turn: String,
        path: String,
        hunk: Option<String>,
    },
    Stage {
        turn: String,
        path: String,
    },
    Undo {
        undo: String,
    },
}

#[derive(Clone)]
pub(super) struct Undo {
    id: String,
    turn: String,
    path: String,
    previous_disk: Option<State>,
    written_disk: Option<State>,
    previous_review: Option<State>,
}

pub(super) fn apply(space: &Space, request: Request, feed: &EventFeed) -> Result<Value, IdeError> {
    let mut history = crate::lock_unpoisoned(&space.review_history);
    let (turn_id, path, stage, hunk) = match request {
        Request::Revert { turn, path, hunk } => (turn, path, false, hunk),
        Request::Stage { turn, path } => (turn, path, true, None),
        Request::Undo { undo } => return restore_undo(space, &mut history, &undo, feed),
    };
    let turn = history.turn(&turn_id)?;
    if turn.before.incomplete || turn.after.as_ref().is_none_or(|after| after.incomplete) {
        return Err(IdeError::invalid("Review scan was incomplete"));
    }
    let (before, captured) = turn.sides(&path)?;
    let previous_review = turn.partial.get(&path);
    let after = previous_review.or(captured);
    let relative = files::file_path(&path)?;
    let (directory, entry) = paths::Directory::entry(&space.root.join(&relative))?;
    if stage {
        if turn.before.preexisting.contains_key(&path) || previous_review.is_some() {
            return Err(IdeError::invalid(
                "This file has changes beyond the untouched review",
            ));
        }
        verify(&entry, after)?;
        git::stage_review_file(&space.root, &relative, || verify(&entry, after))?;
        return Ok(json!({ "ok": true }));
    }
    let (expected, desired, remaining) = if let Some(hunk) = hunk {
        let before = before.ok_or_else(stale)?;
        let after = after.ok_or_else(stale)?;
        let current = read(&entry)?;
        let (desired, remaining) = hunks::reverse(&path, before, after, &current, &hunk)?;
        (Some(current), Some(desired), Some(remaining))
    } else {
        (after.cloned(), before.cloned(), None)
    };
    let etag = install(&directory, &entry, expected.as_ref(), desired.as_ref())?;
    publish(space, feed, &relative, etag.as_deref());
    let id = uuid::Uuid::new_v4().to_string();
    let previous_review = previous_review.cloned();
    history.undo = Some(Undo {
        id: id.clone(),
        turn: turn_id.clone(),
        path: path.clone(),
        previous_disk: expected,
        written_disk: desired,
        previous_review,
    });
    let turn = history.turn_mut(&turn_id)?;
    if let Some(remaining) = remaining {
        turn.partial.insert(path.clone(), remaining);
        let (before, _) = turn.sides(&path)?;
        return Ok(
            json!({ "undo": id, "remaining": preview(&path, before, turn.partial.get(&path)) }),
        );
    }
    Ok(json!({ "undo": id }))
}

fn restore_undo(
    space: &Space,
    history: &mut History,
    id: &str,
    feed: &EventFeed,
) -> Result<Value, IdeError> {
    let item = history
        .undo
        .as_ref()
        .filter(|u| u.id == id)
        .ok_or_else(super::expired)?
        .clone();
    let turn = history.turn_mut(&item.turn)?;
    let relative = files::file_path(&item.path)?;
    let (directory, entry) = paths::Directory::entry(&space.root.join(&relative))?;
    let etag = install(
        &directory,
        &entry,
        item.written_disk.as_ref(),
        item.previous_disk.as_ref(),
    )?;
    publish(space, feed, &relative, etag.as_deref());
    if let Some(previous) = item.previous_review {
        turn.partial.insert(item.path, previous);
    } else {
        turn.partial.remove(&item.path);
    }
    history.undo = None;
    Ok(json!({ "ok": true }))
}

fn publish(space: &Space, feed: &EventFeed, relative: &Path, etag: Option<&str>) {
    let operation = if etag.is_some() { "write" } else { "delete" };
    files::publish(feed, space, operation, relative, None, etag);
}

fn read(entry: &Path) -> Result<State, IdeError> {
    let file = files::open_regular(entry)?;
    let permissions = file.metadata()?.permissions();
    let mut bytes = Vec::new();
    file.take(files::MAX_PREVIEW as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > files::MAX_PREVIEW {
        return Err(stale());
    }
    Ok(State {
        etag: files::etag(&bytes),
        bytes: Some(bytes),
        permissions,
    })
}

fn verify(entry: &Path, expected: Option<&State>) -> Result<(), IdeError> {
    match entry.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => {
            let expected = expected
                .filter(|state| state.bytes.is_some())
                .ok_or_else(stale)?;
            if metadata.permissions() != expected.permissions
                || files::DiskFile::read(entry)?.etag != expected.etag
            {
                return Err(stale());
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound && expected.is_none() => Ok(()),
        _ => Err(stale()),
    }
}

fn install(
    directory: &paths::Directory,
    entry: &Path,
    expected: Option<&State>,
    desired: Option<&State>,
) -> Result<Option<String>, IdeError> {
    verify(entry, expected)?;
    let Some(desired) = desired else {
        fs::remove_file(entry)?;
        return Ok(None);
    };
    let bytes = desired.bytes.as_deref().ok_or_else(stale)?;
    if let Some(expected) = expected {
        if expected.permissions != desired.permissions {
            return Err(IdeError::invalid(
                "This review action would change file permissions",
            ));
        }
        files::replace_file(directory, entry, bytes, &expected.etag)?;
    } else {
        create(directory, entry, bytes, Some(&desired.permissions))?;
    }
    Ok(Some(desired.etag.clone()))
}

pub(super) fn create(
    directory: &paths::Directory,
    entry: &Path,
    bytes: &[u8],
    permissions: Option<&fs::Permissions>,
) -> io::Result<()> {
    let temporary = directory
        .path()
        .join(format!(".kiana-save-{}", uuid::Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let result = (|| {
        file.write_all(bytes)?;
        if let Some(permissions) = permissions {
            file.set_permissions(permissions.clone())?;
        }
        file.sync_all()?;
        drop(file);
        fs::hard_link(&temporary, entry)?;
        Ok(())
    })();
    let _ = fs::remove_file(temporary);
    result
}

pub(super) fn stale() -> IdeError {
    IdeError::new(
        hyper::StatusCode::CONFLICT,
        "E_REVIEW_CHANGED",
        "File changed after the review snapshot",
    )
}
