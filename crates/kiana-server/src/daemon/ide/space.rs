//! State for an IDE space, including its workspace path and trust state.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use hyper::StatusCode;
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_session::cockpit_projection::{ContextControls, FileTouchIndex};
use kiana_session::subagent::result::sha256_hex;
use kiana_tools::lsp::LspServerManager;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::daemon::workspace_watch::WorkspaceWatch;
use crate::event_feed::EventFeed;

use super::{Ide, IdeError, git, paths, replace, review};

type LspManagerRegistry = HashMap<PathBuf, Vec<Weak<LspServerManager>>>;

static LSP_MANAGERS: OnceLock<Mutex<LspManagerRegistry>> = OnceLock::new();

pub(super) struct Space {
    pub(super) id: String,
    pub(super) root: PathBuf,
    pub(super) trust: ProjectTrustStore,
    name: String,
    pub(super) git_undo: Mutex<git::UndoStack>,
    pub(super) review_history: Mutex<review::History>,
    pub(super) replacement_history: Mutex<replace::ReplaceHistory>,
    pub(super) context: ContextControls,
    pub(super) symbols: Mutex<kiana_tools::lsp::relations::SymbolIndex>,
    // Keep the workspace watcher ledger alive only while a space owns it.
    _watch_ledger: Arc<kiana_session::provenance::WorkspaceProvenanceTracker>,
    pub(super) touches: Mutex<FileTouchIndex>,
    watch: OnceLock<WorkspaceWatch>,
}

impl Ide {
    pub(in crate::daemon) fn with_watch(
        mut self,
        feed: EventFeed,
        shutdown: CancellationToken,
    ) -> io::Result<Self> {
        self.watch = Some((feed, shutdown));
        self.watch_space(&self.default)?;
        Ok(self)
    }

    pub(super) fn watch_space(&self, space: &Space) -> io::Result<()> {
        if let Some((feed, shutdown)) = &self.watch
            && space.watch.get().is_none()
        {
            let watch = WorkspaceWatch::start(
                space.root.clone(),
                space.id.clone(),
                feed.clone(),
                shutdown,
            )?;
            let _ = space.watch.set(watch);
        }
        Ok(())
    }
}

impl Space {
    #[cfg(test)]
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let trust = ProjectTrustStore::new(&kiana_core::config::get_agent_dir().to_string_lossy());
        Self::open_with_trust(path, trust)
    }

    pub(super) fn open_with_trust(path: &Path, trust: ProjectTrustStore) -> io::Result<Self> {
        let root = path.canonicalize()?;
        if root.iter().any(paths::is_git_metadata) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Git metadata cannot be opened as a Space",
            ));
        }
        if !root.metadata()?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "A Space root must be a directory",
            ));
        }
        let name = root
            .file_name()
            .unwrap_or(root.as_os_str())
            .to_string_lossy()
            .into_owned();
        let id = format!(
            "sp_{}",
            &sha256_hex(root.as_os_str().as_encoded_bytes())[..32]
        );
        Ok(Self {
            _watch_ledger: kiana_session::provenance::global_tracker(&root),
            id,
            root,
            trust,
            name,
            git_undo: Mutex::default(),
            review_history: Mutex::default(),
            replacement_history: Mutex::default(),
            context: ContextControls::default(),
            touches: Mutex::default(),
            symbols: Mutex::default(),
            watch: OnceLock::new(),
        })
    }

    pub(super) fn register_lsp_manager(root: &Path, manager: &Arc<LspServerManager>) {
        let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let mut registry = crate::lock_unpoisoned(LSP_MANAGERS.get_or_init(Mutex::default));
        registry.retain(|_, managers| {
            managers.retain(|entry| entry.strong_count() > 0);
            !managers.is_empty()
        });
        let entries = registry.entry(canonical).or_default();
        if !entries
            .iter()
            .filter_map(Weak::upgrade)
            .any(|existing| Arc::ptr_eq(&existing, manager))
        {
            entries.push(Arc::downgrade(manager));
        }
    }

    pub(super) fn lsp_statuses(&self) -> Map<String, Value> {
        let managers: Vec<Arc<LspServerManager>> = {
            let mut registry = crate::lock_unpoisoned(LSP_MANAGERS.get_or_init(Mutex::default));
            if let Some(entries) = registry.get_mut(&self.root) {
                entries.retain(|entry| entry.strong_count() > 0);
                entries.iter().filter_map(Weak::upgrade).collect()
            } else {
                Vec::new()
            }
        };
        if managers.is_empty() {
            return Map::new();
        }
        let trusted = self.trusted();
        let mut merged: BTreeMap<String, &'static str> = BTreeMap::new();
        for manager in managers {
            // Non-blocking, non-spawning snapshot: never launches servers eagerly.
            for (label, status) in manager.status_labels_snapshot() {
                let effective = if trusted { status } else { "unavailable" };
                merged
                    .entry(label)
                    .and_modify(|current| {
                        if lsp_status_rank(effective) > lsp_status_rank(current) {
                            *current = effective;
                        }
                    })
                    .or_insert(effective);
            }
        }
        merged
            .into_iter()
            .map(|(label, status)| (label, Value::String(status.to_owned())))
            .collect()
    }

    pub(super) fn info(&self) -> Value {
        let (branch, worktree) = git::metadata(&self.root);
        let root = self.root.to_string_lossy();
        json!({
            "space_id": self.id,
            "root_path": root,
            "name": self.name,
            "git_branch": branch,
            "is_worktree": worktree,
            "trusted": self.trusted(),
            "active_work_uid": null,
            "lsp_statuses": Value::Object(self.lsp_statuses()),
        })
    }

    pub(super) fn trusted(&self) -> bool {
        self.trust
            .get(&self.root.to_string_lossy())
            .ok()
            .flatten()
            .unwrap_or(false)
    }

    pub(super) fn set_trusted(&self, trusted: bool) -> Result<(), IdeError> {
        self.trust
            .set(&self.root.to_string_lossy(), Some(trusted))
            .map_err(|_| {
                IdeError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "E_TRUST_WRITE",
                    "Failed to persist workspace trust decision",
                )
            })
    }
}

fn lsp_status_rank(status: &str) -> u8 {
    match status {
        "ready" => 6,
        "indexing" => 5,
        "starting" => 4,
        "backoff" => 3,
        "stopped" => 2,
        "failed" => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use kiana_tools::lsp::{LspConfig, LspServerConfig};

    use super::super::tests::TempDir;
    use super::*;

    #[test]
    fn space_info_exposes_live_lsp_statuses_without_spawning_when_untrusted() {
        let workspace = TempDir::new();
        let agent_dir = TempDir::new();
        let trust = ProjectTrustStore::new(&agent_dir.path().to_string_lossy());
        let space = Space::open_with_trust(workspace.path(), trust).unwrap();

        // No manager attached yet -> empty object.
        assert_eq!(space.info()["lsp_statuses"], json!({}));

        // Configure one enabled Rust server and one disabled Python server.
        let mut rust_cfg = LspServerConfig::new("nonexistent-rust-analyzer");
        rust_cfg.file_extensions = vec![".rs".to_owned()];
        let mut py_cfg = LspServerConfig::new("pyright-langserver");
        py_cfg.file_extensions = vec![".py".to_owned()];
        py_cfg.disabled = true;

        let mut config = LspConfig::default();
        config.servers.insert("rust-analyzer".to_owned(), rust_cfg);
        config.servers.insert("pyright".to_owned(), py_cfg);
        let manager = Arc::new(LspServerManager::new(config, workspace.path()));
        Space::register_lsp_manager(workspace.path(), &manager);

        // Untrusted space must not spawn servers and marks servers unavailable.
        assert!(!space.trusted());
        assert_eq!(
            space.info()["lsp_statuses"],
            json!({
                "pyright": "unavailable",
                "rust-analyzer": "unavailable",
            })
        );
        assert!(manager.all_statuses_snapshot().is_empty());

        // Once trusted, reports real lazy pool states (`stopped` / `unavailable`) without eager spawn.
        space.set_trusted(true).unwrap();
        assert_eq!(
            space.info()["lsp_statuses"],
            json!({
                "pyright": "unavailable",
                "rust-analyzer": "stopped",
            })
        );
        assert!(manager.all_statuses_snapshot().is_empty());
    }
}
