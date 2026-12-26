//! `FileExecutionStore` 状态文件的原子写入。

use std::fs;
use std::io;

use kiana_core::atomic_file::{AtomicWriteMode, WritePolicy, write_atomic_with};

use super::{ExecutionState, ExecutionStoreError, FileExecutionStore};

impl FileExecutionStore {
    pub(super) fn save_locked(&self, state: &ExecutionState) -> Result<(), ExecutionStoreError> {
        self.save_locked_with_sync(state, |file| file.sync_all())
    }

    pub(super) fn save_locked_with_sync(
        &self,
        state: &ExecutionState,
        sync_file: impl FnOnce(&fs::File) -> io::Result<()>,
    ) -> Result<(), ExecutionStoreError> {
        fs::create_dir_all(&self.dir)?;
        let path = self.state_path(&state.session_id);
        let value = serde_json::to_value(state)
            .map_err(|error| ExecutionStoreError::Corrupt(error.to_string()))?;
        let bytes = kiana_json::js_object::stringify_pretty(&value, 2);
        write_atomic_with(
            &path,
            bytes.as_bytes(),
            WritePolicy::Mode(AtomicWriteMode::ProjectShared),
            sync_file,
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_locked_keeps_existing_state_when_fsync_fails() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileExecutionStore::new(dir.path().to_path_buf());
        let state = ExecutionState::new("session-1");
        store.save_locked(&state).unwrap();
        let path = store.state_path("session-1");
        let before = fs::read(&path).unwrap();
        let mut changed = state.clone();
        changed.terminal_seq = 7;
        let error = store
            .save_locked_with_sync(&changed, |_| {
                Err(std::io::Error::other("injected fsync failure"))
            })
            .unwrap_err();
        assert!(
            error.to_string().contains("injected fsync failure"),
            "{error}"
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
    }
}
