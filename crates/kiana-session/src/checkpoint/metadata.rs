//! Checkpoint manifest publication and commit identifier validation.

use super::*;

pub(super) fn read_metadata(path: &Path) -> Result<Option<CheckpointMetadata>, CheckpointError> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| CheckpointError::Metadata(error.to_string())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(CheckpointError::Io(error)),
    }
}

pub(super) fn write_metadata(
    path: &Path,
    metadata: &CheckpointMetadata,
) -> Result<(), CheckpointError> {
    write_metadata_with_sync(path, metadata, |file| file.sync_all())
}

pub(super) fn write_metadata_with_sync(
    path: &Path,
    metadata: &CheckpointMetadata,
    sync_file: impl FnOnce(&fs::File) -> std::io::Result<()>,
) -> Result<(), CheckpointError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let value = serde_json::to_value(metadata)
        .map_err(|error| CheckpointError::Metadata(error.to_string()))?;
    let bytes = kiana_json::js_object::stringify_pretty(&value, 2);
    kiana_core::atomic_file::write_atomic_with(
        path,
        bytes.as_bytes(),
        kiana_core::atomic_file::WritePolicy::Mode(
            kiana_core::atomic_file::AtomicWriteMode::ProjectShared,
        ),
        sync_file,
    )?;
    Ok(())
}

pub(super) fn validate_commit(commit: &str) -> Result<String, CheckpointError> {
    if commit.is_empty()
        || commit.starts_with('-')
        || commit.len() > 64
        || !commit.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(CheckpointError::InvalidCommit(commit.to_string()));
    }
    Ok(commit.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_metadata() -> CheckpointMetadata {
        CheckpointMetadata {
            version: 1,
            workdir: "/tmp/work".to_string(),
            workdir_key: "key".to_string(),
            ref_name: "refs/kiana/checkpoints/key".to_string(),
            commit: "0123456789abcdef".to_string(),
            tree: "fedcba9876543210".to_string(),
            created_at_ms: 1,
            last_touch_ms: 2,
            snapshots: 3,
            parent_dev: None,
            parent_ino: None,
        }
    }

    #[test]
    fn write_metadata_keeps_existing_file_when_fsync_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("metadata.json");
        fs::write(&path, b"old metadata").unwrap();
        let error = write_metadata_with_sync(&path, &sample_metadata(), |_| {
            Err(std::io::Error::other("injected fsync failure"))
        })
        .unwrap_err();
        assert!(
            error.to_string().contains("injected fsync failure"),
            "{error}"
        );
        assert_eq!(fs::read(&path).unwrap(), b"old metadata");
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
    }
}
