//! Each local Personal PM owns a separate journal per execution workspace.
//! The host and terminal share a writer lease for the same workspace.
//! Preserve the original Host storage location for installed workspaces.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_session_core::session_manager::{NewSessionOptions, SessionManager, create_session_id};
use kiana_session_core::session_writer_lease::SessionWriterLease;

use crate::subagent::result::sha256_hex;

/// A custom session directory remains an independent profile.
pub fn root(agent_dir: &Path, custom: Option<&Path>) -> PathBuf {
    custom
        .map(|path| path.join(".kiana-work"))
        .unwrap_or_else(|| agent_dir.join("http-daemon"))
}

/// Resolve a location without writing anything, including for read-only tools.
pub fn directory(root: &Path, cwd: &Path) -> io::Result<PathBuf> {
    let cwd = cwd
        .to_str()
        .ok_or_else(|| io::Error::other("workspace path must be UTF-8"))?;
    Ok(root.join(sha256_hex(cwd.as_bytes())))
}

/// Holds the writer lease through recovery and opening the session.
pub struct WorkspaceHome {
    pub path: PathBuf,
    pub session_id: String,
    _lease: SessionWriterLease,
}

impl WorkspaceHome {
    pub fn prepare(root: &Path, cwd: &Path) -> io::Result<Self> {
        if crate::provenance::is_ephemeral_env() {
            return Err(io::Error::other(
                "Ephemeral sessions cannot open a persistent PM Home.",
            ));
        }
        let dir = directory(root, cwd)?;
        crate::personal_home::prepare(root)?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir)?;
        let lease =
            SessionWriterLease::acquire(&dir.join("session.jsonl")).map_err(io::Error::other)?;
        let session_id = load_session_id(&dir)?;
        let path = prepare_session_file(
            &dir,
            cwd.to_str().expect("validated workspace"),
            &session_id,
        )?;
        #[cfg(unix)]
        File::open(&dir)?.sync_all()?;
        Ok(Self {
            path,
            session_id,
            _lease: lease,
        })
    }

    pub fn open(&self, cwd: &str) -> io::Result<SessionManager> {
        let path = self
            .path
            .to_str()
            .ok_or_else(|| io::Error::other("PM Home path must be UTF-8"))?;
        let mut manager = SessionManager::open(path, None, Some(cwd)).map_err(io::Error::other)?;
        if manager.get_session_id() != self.session_id {
            return Err(io::Error::other("Workspace session identity mismatch."));
        }
        manager
            .acquire_existing_writer_lease()
            .map_err(io::Error::other)?;
        Ok(manager)
    }
}

fn prepare_session_file(dir: &Path, cwd: &str, session_id: &str) -> io::Result<PathBuf> {
    let path = dir.join("session.jsonl");
    let mut create = File::options();
    create.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        create.mode(0o600);
    }
    match create.open(&path).map(drop) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(io::Error::other(
            "Workspace session must be a regular file.",
        ));
    }
    let mut file = File::options().read(true).write(true).open(&path)?;
    repair_journal_tail(&mut file)?;
    if file.metadata()?.len() == 0 {
        if cfg!(unix) && crate::personal_home::portfolio::writes::retire(dir).is_err() {
            kiana_core::tracing::warn!(target:"kiana::portfolio","Could not retire old local write history");
        }
        let seed = SessionManager::in_memory(
            cwd,
            Some(NewSessionOptions {
                id: Some(session_id.to_owned()),
                ..NewSessionOptions::default()
            }),
            None,
        )
        .map_err(io::Error::other)?;
        let header = seed
            .get_header()
            .ok_or_else(|| io::Error::other("missing generated session header"))?;
        let line = kiana_json::js_object::stringify(
            &serde_json::to_value(header).map_err(io::Error::other)?,
        );
        file.seek(SeekFrom::Start(0))?;
        file.write_all(line.as_bytes())?;
        file.write_all(b"\n")?;
    }
    file.sync_all()?;
    Ok(path)
}

fn load_session_id(dir: &Path) -> io::Result<String> {
    let path = dir.join("session-id");
    match fs::read_to_string(&path) {
        Ok(id) if !id.trim().is_empty() => return Ok(id.trim_end().to_owned()),
        Ok(_) => return Err(io::Error::other("Workspace session identity is empty.")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let id = create_session_id();
    write_atomic(
        &path,
        format!("{id}\n").as_bytes(),
        AtomicWriteMode::Private,
    )?;
    Ok(id)
}

/// A killed writer may leave an unfinished line. Discard it before appending
/// again so it cannot hide the next complete event from the replay reader.
pub fn repair_journal_tail(file: &mut File) -> io::Result<()> {
    let length = file.metadata()?.len();
    let mut end = length;
    let mut buffer = [0; 4096];
    while end > 0 {
        let start = end.saturating_sub(buffer.len() as u64);
        let bytes = &mut buffer[..(end - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(bytes)?;
        if let Some(index) = bytes.iter().rposition(|&byte| byte == b'\n') {
            end = start + index as u64 + 1;
            break;
        }
        end = start;
    }
    if end < length {
        file.set_len(end)?;
    }
    Ok(())
}
