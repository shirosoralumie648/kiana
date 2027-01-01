//! Local, opt-in handoff write hashes, separate from the session journal,
//! RPC entries, tool output, artifact previews and automatic PM receipts.
//! The workspace writer lease serializes updates; desk readers never repair.
use super::*;
use crate::subagent::write_proof::{LIMIT, WriteProof};

const VERSION: u32 = 1;
const FILE: &str = "handoff-writes.v1.json";
const MAX_BYTES: u64 = 192 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct History {
    version: u32,
    session: String,
    proofs: Vec<WriteProof>,
}

fn invalid() -> io::Error {
    io::Error::other("Unavailable local write history")
}

fn owned(home: &Path) -> io::Result<()> {
    let metadata = home.symlink_metadata()?;
    if !metadata.is_dir() {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Workspace buckets may allow traversal but never other writers.
        let id = private_reader(&home.join("session-id"), 256)?;
        if metadata.uid() != id.metadata()?.uid() || metadata.mode() & 0o022 != 0 {
            return Err(invalid());
        }
    }
    // No equivalent to owner and private mode checks for this cache yet.
    if !cfg!(unix) {
        return Err(invalid());
    }
    Ok(())
}

fn read(home: &Path) -> io::Result<Option<History>> {
    owned(home)?;
    let bytes = match private_bytes(&home.join(FILE), MAX_BYTES) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let history: History = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if history.version != VERSION || history.proofs.len() > LIMIT {
        return Err(invalid());
    }
    Ok(Some(history))
}

fn home(root: &Path, cwd: &Path, owner: &str) -> io::Result<PathBuf> {
    let home = crate::workspace_home::directory(root, cwd)?;
    let id = private_bytes(&home.join("session-id"), 256)?;
    if std::str::from_utf8(&id)
        .map_err(io::Error::other)?
        .trim_end()
        != owner
    {
        return Err(invalid());
    }
    drop(private_reader(&home.join("session.jsonl"), u64::MAX)?);
    Ok(home)
}

pub(super) fn load(root: &Path, cwd: &Path, owner: &str) -> Vec<WriteProof> {
    home(root, cwd, owner)
        .and_then(|path| read(&path))
        .ok()
        .flatten()
        .filter(|history| history.session == owner)
        .map(|history| history.proofs)
        .unwrap_or_default()
}

pub(super) fn append(
    root: &Path,
    manager: &SessionManager,
    notes: Vec<WriteProof>,
) -> io::Result<()> {
    if notes.is_empty() {
        return Ok(());
    }
    if session_root(manager).as_deref() != Some(root) || notes.len() > LIMIT {
        return Err(invalid());
    }
    let owner = manager.get_session_id();
    let home = home(root, Path::new(manager.get_cwd()), owner)?;
    // Migration from no history is empty. Never backfill an older Run.
    let mut history = read(&home)?.unwrap_or_else(|| History {
        version: VERSION,
        session: owner.to_owned(),
        proofs: Vec::new(),
    });
    if history.session != owner {
        return Err(invalid());
    }
    history.proofs.extend(notes);
    let excess = history.proofs.len().saturating_sub(LIMIT);
    history.proofs.drain(..excess);
    let bytes = private_json(&history)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    write_atomic(&home.join(FILE), &bytes, AtomicWriteMode::Private)
}

/// A new journal in a reused workspace must never inherit the old cache.
/// Only remove our recognized, privately owned version, under the lease.
pub(crate) fn retire(home: &Path) -> io::Result<()> {
    if read(home)?.is_some() {
        fs::remove_file(home.join(FILE))?;
    }
    Ok(())
}
