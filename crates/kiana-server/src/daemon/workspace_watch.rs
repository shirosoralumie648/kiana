//! Watches workspace directories and publishes changed paths to IDE clients.

use std::collections::BTreeSet;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use tokio::sync::mpsc;
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::event_feed::{EventChannel, EventFeed};

pub(super) const FILES_CHANGED: &str = "workspace.files.changed";
const DEBOUNCE: Duration = Duration::from_millis(120);
const MAX_PENDING_EVENTS: usize = 1024;
const MAX_BATCH_PATHS: usize = 256;

#[derive(Serialize)]
struct WorkspaceFilesChanged {
    space_id: String,
    paths: BTreeSet<String>,
    rescan: bool,
}

pub(in crate::daemon) struct WorkspaceWatch {
    _cancel: DropGuard,
}

impl WorkspaceWatch {
    pub(in crate::daemon) fn start(
        root: PathBuf,
        space_id: String,
        feed: EventFeed,
        shutdown: &CancellationToken,
    ) -> io::Result<Self> {
        let (events, receiver) = mpsc::channel(MAX_PENDING_EVENTS);
        let overflow = Arc::new(AtomicBool::new(false));
        let overflow_in_callback = Arc::clone(&overflow);
        let backend = RecommendedWatcher::new(
            move |event: notify::Result<Event>| {
                if event
                    .as_ref()
                    .is_ok_and(|event| event.kind.is_access() && !event.need_rescan())
                {
                    return;
                }
                if let Err(mpsc::error::TrySendError::Full(_)) = events.try_send(event) {
                    overflow_in_callback.store(true, Ordering::Release);
                }
            },
            Config::default().with_follow_symlinks(false),
        )
        .map_err(io::Error::other)?;
        let mut watcher = WorkspaceDirectories {
            root,
            backend,
            watched: BTreeSet::new(),
        };
        let root = watcher.root.clone();
        watcher.register(&root).map_err(io::Error::other)?;
        let cancel = shutdown.child_token();
        tokio::spawn(publish_changes(
            watcher,
            receiver,
            overflow,
            space_id,
            feed,
            cancel.clone(),
        ));
        Ok(Self {
            _cancel: cancel.drop_guard(),
        })
    }
}

struct WorkspaceDirectories {
    root: PathBuf,
    backend: RecommendedWatcher,
    watched: BTreeSet<PathBuf>,
}

impl WorkspaceDirectories {
    fn register(&mut self, directory: &Path) -> notify::Result<()> {
        self.backend.watch(directory, RecursiveMode::NonRecursive)?;
        self.watched.insert(directory.to_owned());
        Ok(())
    }

    fn register_descendants(&mut self, directory: &Path, cancel: &CancellationToken) -> bool {
        let mut complete = true;
        let mut directories = vec![directory.to_owned()];
        while let Some(directory) = directories.pop() {
            if cancel.is_cancelled() {
                return false;
            }
            let Ok(entries) = directory.read_dir() else {
                complete = false;
                continue;
            };
            for entry in entries {
                if cancel.is_cancelled() {
                    return false;
                }
                let Ok(entry) = entry else {
                    complete = false;
                    continue;
                };
                if ignored(&entry.file_name()) {
                    continue;
                }
                let Ok(kind) = entry.file_type() else {
                    complete = false;
                    continue;
                };
                if !kind.is_dir() {
                    continue;
                }
                let path = entry.path();
                match path.canonicalize() {
                    Ok(canonical) if canonical == path => {
                        if self.watched.contains(&path) || self.register(&path).is_ok() {
                            directories.push(path);
                        } else {
                            complete = false;
                        }
                    }
                    Ok(_) => {}
                    Err(_) => complete = false,
                }
            }
        }
        complete
    }

    fn update_directory(&mut self, path: &Path, cancel: &CancellationToken) -> bool {
        let directory = match path.symlink_metadata() {
            Ok(metadata) if metadata.is_dir() => match path.canonicalize() {
                Ok(canonical) => canonical == path,
                Err(_) => return false,
            },
            Ok(_) => false,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(_) => return false,
        };
        if directory {
            if !self.watched.contains(path) {
                return self.register(path).is_ok() && self.register_descendants(path, cancel);
            }
        } else if self.watched.contains(path) {
            return self.unregister_tree(path);
        }
        true
    }

    fn unregister_tree(&mut self, directory: &Path) -> bool {
        let mut complete = true;
        self.watched.retain(|path| {
            if path.starts_with(directory) {
                if let Err(error) = self.backend.unwatch(path) {
                    // A backend may remove the watch automatically when deleting a directory.
                    complete &= matches!(error.kind, notify::ErrorKind::WatchNotFound);
                }
                false
            } else {
                true
            }
        });
        complete
    }

    fn collect(
        &mut self,
        event: notify::Result<Event>,
        batch: &mut WorkspaceFilesChanged,
        cancel: &CancellationToken,
    ) {
        let Ok(event) = event else {
            batch.rescan = true;
            return;
        };
        batch.rescan |= event.need_rescan();
        for path in event.paths {
            let Ok(relative) = path.strip_prefix(&self.root) else {
                continue;
            };
            if relative.as_os_str().is_empty() {
                // A root metadata event is not an editor path.
                batch.rescan |= event.kind.is_remove();
                continue;
            }
            if !relative
                .components()
                .all(|component| matches!(component, Component::Normal(name) if !ignored(name)))
            {
                continue;
            }
            if event.kind.is_create()
                || event.kind.is_modify()
                || event.kind.is_remove()
                || event.kind.is_other()
            {
                batch.rescan |= !self.update_directory(&path, cancel);
            }
            if batch.paths.len() >= MAX_BATCH_PATHS {
                batch.rescan = true;
                continue;
            }
            if relative.to_str().is_some() {
                let path = relative
                    .iter()
                    .map(|name| name.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                batch.paths.insert(path);
            } else {
                batch.rescan = true;
            }
        }
    }
}

fn ignored(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    [".git", "target", "targets", "node_modules"]
        .iter()
        .any(|skip| name.eq_ignore_ascii_case(skip))
}

async fn publish_changes(
    watcher: WorkspaceDirectories,
    mut events: mpsc::Receiver<notify::Result<Event>>,
    overflow: Arc<AtomicBool>,
    space_id: String,
    feed: EventFeed,
    cancel: CancellationToken,
) {
    let initial = tokio::task::spawn_blocking({
        let cancel = cancel.clone();
        move || {
            let mut watcher = watcher;
            let root = watcher.root.clone();
            let complete = watcher.register_descendants(&root, &cancel);
            (watcher, complete)
        }
    });
    let Ok((mut watcher, complete)) = initial.await else {
        return;
    };
    if cancel.is_cancelled() {
        return;
    }
    if !complete {
        let _ = feed.publish(
            EventChannel::Durable,
            FILES_CHANGED,
            &WorkspaceFilesChanged {
                space_id: space_id.clone(),
                paths: BTreeSet::new(),
                rescan: true,
            },
        );
    }
    loop {
        let first = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            Some(event) = events.recv() => event,
            else => return,
        };
        let mut pending = vec![first];
        let mut lost = false;
        let deadline = tokio::time::sleep(DEBOUNCE);
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                () = &mut deadline => break,
                event = events.recv() => match event {
                    Some(event) if pending.len() < MAX_PENDING_EVENTS => pending.push(event),
                    Some(_) => lost = true,
                    None => return,
                },
            }
        }
        let mut batch = WorkspaceFilesChanged {
            space_id: space_id.clone(),
            paths: BTreeSet::new(),
            rescan: lost | overflow.swap(false, Ordering::AcqRel),
        };
        let collected = tokio::task::spawn_blocking({
            let cancel = cancel.clone();
            move || {
                for event in pending {
                    if cancel.is_cancelled() {
                        break;
                    }
                    watcher.collect(event, &mut batch, &cancel);
                }
                if batch.rescan && !cancel.is_cancelled() {
                    let root = watcher.root.clone();
                    watcher.register_descendants(&root, &cancel);
                }
                if !cancel.is_cancelled() && !batch.paths.is_empty() {
                    record_external_provenance(&watcher.root, &batch.space_id, &batch.paths);
                }
                (watcher, batch)
            }
        });
        let Ok((next, batch)) = collected.await else {
            return;
        };
        watcher = next;
        if cancel.is_cancelled() {
            return;
        }
        if batch.rescan || !batch.paths.is_empty() {
            let _ = feed.publish(EventChannel::Durable, FILES_CHANGED, &batch);
        }
    }
}

/// Feeds filesystem-watcher observed changes into workspace provenance tracking.
///
/// Marks changes [`kiana_session::provenance::AttributionSource::ExternalEditor`] when no
/// shared-workspace mutator is active, or
/// [`kiana_session::provenance::AttributionSource::UnknownConcurrent`] (with `agent_id: None`)
/// when concurrent with active shared-workspace mutation.
pub(crate) fn record_external_provenance(root: &Path, space_id: &str, paths: &BTreeSet<String>) {
    let tracker = kiana_session::provenance::global_tracker(root);
    for relative in paths {
        let _ = tracker.record_external_change(relative, Some(space_id));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;

    use kiana_session::provenance::{AttributionSource, FileChangeKind, global_tracker};

    use super::record_external_provenance;

    #[test]
    fn watched_changes_tag_external_editor_when_idle_and_unknown_concurrent_during_mutation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        let file = root.join("app.rs");
        fs::write(&file, "fn main() {}\n").expect("write");

        let paths = BTreeSet::from(["app.rs".to_owned()]);
        // A real Space holds the watcher ledger alive between notifications.
        let tracker = global_tracker(&root);
        record_external_provenance(&root, "sp_test", &paths);

        let (_, records) = tracker.snapshot_records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].path, "app.rs");
        assert_eq!(records[0].kind, FileChangeKind::Create);
        assert_eq!(records[0].source, AttributionSource::ExternalEditor);
        assert_eq!(records[0].space_id.as_deref(), Some("sp_test"));
        assert!(records[0].agent_id.is_none());

        // Byte-identical notification echo must not create a duplicate record.
        record_external_provenance(&root, "sp_test", &paths);
        assert_eq!(tracker.snapshot_records().1.len(), 1);

        // External write while a shared-workspace mutator is active -> UnknownConcurrent.
        let _guard = tracker.begin_shared_mutation("session:active");
        fs::write(&file, "fn main() { println!(\"race\"); }\n").expect("race write");
        record_external_provenance(&root, "sp_test", &paths);

        let (_, records) = tracker.snapshot_records();
        assert_eq!(records.len(), 2);
        assert_eq!(records[1].kind, FileChangeKind::Modify);
        assert_eq!(records[1].source, AttributionSource::UnknownConcurrent);
        assert!(records[1].agent_id.is_none());
        drop(_guard);
        let previous = std::sync::Arc::downgrade(&tracker);
        drop(tracker);
        assert!(previous.upgrade().is_none());
        assert!(global_tracker(&root).snapshot_records().1.is_empty());
    }
}
