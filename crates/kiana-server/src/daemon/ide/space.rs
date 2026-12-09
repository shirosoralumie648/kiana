//! State for an IDE space, including its workspace path and trust state.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use hyper::StatusCode;
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_session::cockpit_projection::{ContextControls, FileTouchIndex};
use kiana_session::subagent::result::sha256_hex;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::daemon::workspace_watch::WorkspaceWatch;
use crate::event_feed::EventFeed;

use super::{Ide, IdeError, git, paths, replace};

pub(super) struct Space {
    pub(super) id: String,
    pub(super) root: PathBuf,
    pub(super) trust: ProjectTrustStore,
    name: String,
    pub(super) git_undo: Mutex<git::UndoStack>,
    pub(super) replacement_history: Mutex<replace::ReplaceHistory>,
    pub(super) context: ContextControls,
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
            id,
            root,
            trust,
            name,
            git_undo: Mutex::default(),
            replacement_history: Mutex::default(),
            context: ContextControls::default(),
            touches: Mutex::default(),
            watch: OnceLock::new(),
        })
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
            "lsp_statuses": {},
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
