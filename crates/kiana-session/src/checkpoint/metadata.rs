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
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let value = serde_json::to_value(metadata)
        .map_err(|error| CheckpointError::Metadata(error.to_string()))?;
    let bytes = kiana_json::js_object::stringify_pretty(&value, 2);
    let temp = temp_path(path);
    fs::write(&temp, bytes)?;
    fs::rename(&temp, path)?;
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
