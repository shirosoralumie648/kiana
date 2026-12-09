//! Aggregates and publishes language-server diagnostic snapshots and updates.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use kiana_tools::lsp::{DiagnosticsRecvError, LspDocument, PublishDiagnostics};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, broadcast, mpsc};
use tokio_util::sync::{CancellationToken, DropGuard};

use super::workspace::Workspace;

const BUFFER_SIZE: usize = 64;
const DIAGNOSTIC_TIMEOUT: Duration = Duration::from_secs(3);
const QUIET_WINDOW: Duration = Duration::from_millis(70);
const RETRY_DELAYS_MS: [u64; 4] = [0, 250, 600, 1200];

#[derive(Clone)]
struct Update {
    path: PathBuf,
    document: LspDocument,
    params: PublishDiagnostics,
    version: Option<i32>,
}

impl Update {
    fn cached(path: PathBuf, document: LspDocument, version: Option<i32>) -> Self {
        let params = PublishDiagnostics {
            uri: document.uri().into(),
            version: None,
            diagnostics: document.current_diagnostics(),
        };
        Self {
            path,
            document,
            params,
            version,
        }
    }

    fn frame(self) -> Value {
        json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": self.params})
    }
}

pub(super) struct DiagnosticUpdates {
    sender: broadcast::Sender<Update>,
    active: Arc<Semaphore>,
}

impl DiagnosticUpdates {
    pub(super) fn new() -> Self {
        Self {
            sender: broadcast::channel(BUFFER_SIZE).0,
            active: Arc::new(Semaphore::new(BUFFER_SIZE)),
        }
    }

    pub(super) fn after_sync(
        &self,
        path: PathBuf,
        document: LspDocument,
        cancel: &CancellationToken,
    ) {
        if self.sender.receiver_count() == 0 {
            return;
        }
        let version = document.document_version();
        let cached = Update::cached(path.clone(), document.clone(), version);
        if !cached.params.diagnostics.is_empty() {
            let _ = self.sender.send(cached);
        }
        let Ok(permit) = self.active.clone().try_acquire_owned() else {
            return;
        };
        let sender = self.sender.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let _permit = permit;
            tokio::select! {
                () = cancel.cancelled() => {}
                _ = tokio::time::timeout(
                    Duration::from_secs(5), publish_stable(sender, path, document, version, &cancel),
                ) => {}
            }
        });
    }
}

async fn publish_stable(
    sender: broadcast::Sender<Update>,
    path: PathBuf,
    document: LspDocument,
    version: Option<i32>,
    cancel: &CancellationToken,
) {
    // Pull-based servers can return an empty report during indexing without pushing a refresh.
    for delay in RETRY_DELAYS_MS {
        tokio::time::sleep(Duration::from_millis(delay)).await;
        if sender.receiver_count() == 0
            || version.is_none()
            || document.document_version() != version
        {
            return;
        }
        if let Ok(report) = document
            .wait_for_diagnostics_stable(QUIET_WINDOW, DIAGNOSTIC_TIMEOUT, cancel)
            .await
            && report.version == version
            && document.document_version() == version
        {
            let update = Update::cached(path.clone(), document.clone(), version);
            let has_diagnostics = !update.params.diagnostics.is_empty();
            let _ = sender.send(update);
            if has_diagnostics {
                return;
            }
        }
    }
}

pub(super) struct SocketDiagnostics {
    watched: HashMap<PathBuf, DropGuard>,
    opened: HashMap<PathBuf, LspDocument>,
    live: mpsc::Sender<Update>,
    pushed: mpsc::Receiver<Update>,
    snapshots: Option<broadcast::Receiver<Update>>,
}

impl SocketDiagnostics {
    pub(super) fn new(workspace: Option<&Workspace>) -> Self {
        let (live, pushed) = mpsc::channel(BUFFER_SIZE);
        Self {
            watched: HashMap::new(),
            opened: HashMap::new(),
            live,
            pushed,
            snapshots: workspace.map(|workspace| workspace.diagnostics.sender.subscribe()),
        }
    }

    pub(super) fn is_opened(&self, path: &Path) -> bool {
        self.opened.contains_key(path)
    }

    pub(super) fn mark_opened(&mut self, path: PathBuf, document: LspDocument) {
        self.opened.insert(path, document);
    }

    pub(super) fn mark_closed(&mut self, path: &Path) -> bool {
        self.opened.remove(path).is_some()
    }

    pub(super) fn watch(&mut self, path: PathBuf, document: &LspDocument) {
        let cancel = CancellationToken::new();
        self.watched
            .insert(path.clone(), cancel.clone().drop_guard());
        let document = document.clone();
        let mut subscription = document.subscribe_diagnostics();
        let live = self.live.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = cancel.cancelled() => {}
                () = async {
                    loop {
                        let update = match subscription.recv().await {
                            Ok(mut params) => {
                                let version = params.version.take().or_else(|| document.document_version());
                                Update { path: path.clone(), document: document.clone(), params, version }
                            }
                            Err(DiagnosticsRecvError::Lagged(_)) => Update::cached(
                                path.clone(), document.clone(), document.document_version(),
                            ),
                            Err(DiagnosticsRecvError::Closed) => break,
                        };
                        if live.send(update).await.is_err() {
                            break;
                        }
                    }
                } => {}
            }
        });
    }

    pub(super) fn unwatch(&mut self, path: &Path) {
        self.watched.remove(path);
    }

    pub(super) async fn next(&mut self) -> Value {
        loop {
            let update = tokio::select! {
                Some(update) = self.pushed.recv() => update,
                update = read_snapshot(&mut self.snapshots) => update,
            };
            if self.watched.contains_key(&update.path)
                && update.version.is_some()
                && update.document.document_version() == update.version
            {
                return update.frame();
            }
        }
    }
}

impl Drop for SocketDiagnostics {
    fn drop(&mut self) {
        for (_, document) in self.opened.drain() {
            if document.release_editor_ref()
                && let Ok(handle) = tokio::runtime::Handle::try_current()
            {
                handle.spawn(async move {
                    let _ = document
                        .did_close_editor(false, &CancellationToken::new())
                        .await;
                });
            }
        }
    }
}

async fn read_snapshot(receiver: &mut Option<broadcast::Receiver<Update>>) -> Update {
    if let Some(receiver) = receiver {
        loop {
            match receiver.recv().await {
                Ok(update) => return update,
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    }
    std::future::pending().await
}
