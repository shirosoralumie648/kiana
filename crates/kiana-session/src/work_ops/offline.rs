//! Read-only projections share a private copy. Recovery must never touch the source.
use super::*;

pub(crate) struct Snapshot {
    copy: tempfile::TempDir,
    _lock: Option<File>,
}

impl Snapshot {
    pub(crate) fn locked(&self) -> bool {
        self._lock.is_some()
    }

    pub(crate) fn store(&self) -> DurableWorkStore {
        DurableWorkStore::new(self.copy.path())
    }
}

pub(crate) fn snapshot(
    store: &DurableWorkStore,
    session_id: &str,
) -> Result<Snapshot, WorkOpsError> {
    let source = store.offline_session_path(session_id);
    match fs::symlink_metadata(&source) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(unavailable("Invalid session directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(WorkOpsError::NotFound(session_id.to_owned()));
        }
        Err(error) => return Err(unavailable(error)),
    }
    // 恢复可能截断尾部，只允许它修改临时副本。
    let lock = match open_regular(&source.join(crate::durable_store::OWNER_LOCK_FILE)) {
        Ok(file) => {
            match file.try_lock_shared() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => return Err(WorkOpsError::Live),
                Err(error) => return Err(unavailable(error)),
            }
            Some(file)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(unavailable(error)),
    };
    #[cfg(not(unix))]
    match source
        .join(crate::durable_store::OWNER_FILE)
        .symlink_metadata()
    {
        Ok(_) => return Err(WorkOpsError::Live),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(unavailable(error)),
    }
    let copy = tempfile::tempdir().map_err(unavailable)?;
    let destination = DurableWorkStore::new(copy.path()).offline_session_path(session_id);
    fs::create_dir(&destination).map_err(unavailable)?;
    for entry in fs::read_dir(&source).map_err(unavailable)? {
        let entry = entry.map_err(unavailable)?;
        let name = entry.file_name();
        let Some(filename) = name.to_str() else {
            continue;
        };
        let sidecar = filename
            .strip_prefix("doc-")
            .or_else(|| filename.strip_prefix("task-"));
        if filename != "main.jsonl"
            && !sidecar
                .and_then(|name| name.strip_suffix(".jsonl"))
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
        {
            continue;
        }
        let mut input = open_regular(&entry.path()).map_err(unavailable)?;
        let mut output = File::create(destination.join(name)).map_err(unavailable)?;
        io::copy(&mut input, &mut output).map_err(unavailable)?;
    }
    if lock.is_none() {
        match source
            .join(crate::durable_store::OWNER_LOCK_FILE)
            .symlink_metadata()
        {
            Ok(_) => return Err(WorkOpsError::Live),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(unavailable(error)),
        }
    }
    Ok(Snapshot { copy, _lock: lock })
}
