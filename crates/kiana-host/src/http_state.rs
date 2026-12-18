//! Persistent HTTP space state, session journal repair, and workspace session lookup.

use std::fs::{self, File};
use std::io;
#[cfg(test)]
use std::io::Write;
use std::path::{Path, PathBuf};

use kiana_server::event_feed::EventFeed;
#[cfg(test)]
use kiana_session::subagent::result::sha256_hex;
use kiana_session::workspace_home::{self, WorkspaceHome, repair_journal_tail};
use kiana_session_core::session_manager::{NewSessionOptions, SessionManager, create_session_id};
use kiana_session_core::session_writer_lease::SessionWriterLease;

pub(crate) enum SessionSource {
    File(PathBuf),
    Memory(Box<SessionManager>),
}

pub(super) struct State {
    #[cfg(test)]
    pub(super) session_id: String,
    pub(super) session: SessionSource,
    pub(super) feed: EventFeed,
    // Only one HTTP host may allocate sequences for this journal at a time.
    _journal_lease: Option<SessionWriterLease>,
}

pub(crate) fn is_ephemeral_active() -> bool {
    std::env::var("KIANA_EPHEMERAL")
        .ok()
        .is_some_and(|value| is_ephemeral_flag(&value))
}

fn is_ephemeral_flag(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed == "1" || trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("yes")
}

impl State {
    pub(super) fn open(agent_dir: &Path, cwd: &Path) -> io::Result<Self> {
        Self::open_with_ephemeral(agent_dir, cwd, is_ephemeral_active())
    }

    pub(super) fn open_with_ephemeral(
        agent_dir: &Path,
        cwd: &Path,
        ephemeral: bool,
    ) -> io::Result<Self> {
        if ephemeral {
            return Self::open_ephemeral(cwd);
        }
        let root = workspace_home::root(agent_dir, None);
        let dir = workspace_home::directory(&root, cwd)?;
        fs::create_dir_all(&dir)?;
        let journal = dir.join("events.jsonl");
        let lease = SessionWriterLease::acquire(&journal).map_err(io::Error::other)?;
        let home = WorkspaceHome::prepare(&root, cwd)?;
        match crate::sys::create_session_file(&journal) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let mut file = File::options().read(true).write(true).open(&journal)?;
        repair_journal_tail(&mut file)?;
        file.sync_all()?;
        #[cfg(unix)]
        File::open(&dir)?.sync_all()?;
        Ok(Self {
            #[cfg(test)]
            session_id: home.session_id,
            session: SessionSource::File(home.path),
            feed: EventFeed::with_log(journal),
            _journal_lease: Some(lease),
        })
    }

    fn open_ephemeral(cwd: &Path) -> io::Result<Self> {
        let cwd_str = cwd
            .to_str()
            .ok_or_else(|| io::Error::other("workspace path must be UTF-8"))?;
        let session_id = create_session_id();
        let manager = SessionManager::in_memory(
            cwd_str,
            Some(NewSessionOptions {
                id: Some(session_id.clone()),
                ..NewSessionOptions::default()
            }),
            None,
        )
        .map_err(io::Error::other)?;
        Ok(Self {
            #[cfg(test)]
            session_id,
            session: SessionSource::Memory(Box::new(manager)),
            feed: EventFeed::new(),
            _journal_lease: None,
        })
    }
}

pub(super) fn prepare_space_session(agent_dir: &Path, cwd: &Path) -> io::Result<PathBuf> {
    prepare_space_session_with_ephemeral(agent_dir, cwd, is_ephemeral_active())
}

pub(super) fn prepare_space_session_with_ephemeral(
    agent_dir: &Path,
    cwd: &Path,
    ephemeral: bool,
) -> io::Result<PathBuf> {
    if ephemeral {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "ephemeral mode forbids creating on-disk HTTP space session files",
        ));
    }
    Ok(WorkspaceHome::prepare(&workspace_home::root(agent_dir, None), cwd)?.path)
}

#[cfg(test)]
#[path = "http_state/tests.rs"]
mod tests;
