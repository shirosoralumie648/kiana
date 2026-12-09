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
struct WorkspaceFilesChanged<'a> {
    space_id: &'a str,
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
        watcher.register_descendants(&root);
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

    fn register_descendants(&mut self, directory: &Path) {
        let mut directories = vec![directory.to_owned()];
        while let Some(directory) = directories.pop() {
            let Ok(entries) = directory.read_dir() else {
                continue;
            };
            for entry in entries.flatten() {
                if ignored(&entry.file_name()) || !entry.file_type().is_ok_and(|kind| kind.is_dir())
                {
                    continue;
                }
                let path = entry.path();
                if path.canonicalize().is_ok_and(|canonical| canonical == path)
                    && (self.watched.contains(&path) || self.register(&path).is_ok())
                {
                    directories.push(path);
                }
            }
        }
    }

    fn update_directory(&mut self, path: &Path) {
        let is_directory = path
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_dir())
            && path.canonicalize().is_ok_and(|canonical| canonical == path);
        if is_directory {
            if !self.watched.contains(path) && self.register(path).is_ok() {
                self.register_descendants(path);
            }
        } else if self.watched.contains(path) {
            self.unregister_tree(path);
        }
    }

    fn unregister_tree(&mut self, directory: &Path) {
        self.watched.retain(|path| {
            if path.starts_with(directory) {
                let _ = self.backend.unwatch(path);
                false
            } else {
                true
            }
        });
    }

    fn collect(&mut self, event: notify::Result<Event>, batch: &mut WorkspaceFilesChanged<'_>) {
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
                self.update_directory(&path);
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
    [".git", "target", "targets", "node_modules", "data"]
        .iter()
        .any(|skip| name.eq_ignore_ascii_case(skip))
}

async fn publish_changes(
    mut watcher: WorkspaceDirectories,
    mut events: mpsc::Receiver<notify::Result<Event>>,
    overflow: Arc<AtomicBool>,
    space_id: String,
    feed: EventFeed,
    cancel: CancellationToken,
) {
    loop {
        let first = tokio::select! {
            biased;
            () = cancel.cancelled() => return,
            Some(event) = events.recv() => event,
            else => return,
        };
        let mut batch = WorkspaceFilesChanged {
            space_id: &space_id,
            paths: BTreeSet::new(),
            rescan: false,
        };
        let deadline = tokio::time::sleep(DEBOUNCE);
        tokio::pin!(deadline);
        watcher.collect(first, &mut batch);
        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return,
                () = &mut deadline => break,
                event = events.recv() => match event {
                    Some(event) => watcher.collect(event, &mut batch),
                    None => return,
                },
            }
        }
        if overflow.swap(false, Ordering::AcqRel) {
            batch.rescan = true;
        }
        if batch.rescan {
            let root = watcher.root.clone();
            watcher.register_descendants(&root);
        }
        if batch.rescan || !batch.paths.is_empty() {
            let _ = feed.publish(EventChannel::Durable, FILES_CHANGED, &batch);
        }
    }
}
