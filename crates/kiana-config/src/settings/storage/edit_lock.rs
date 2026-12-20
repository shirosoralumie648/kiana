//! Wait for contending settings writers without repeating the caller's edit.
use super::SettingsStorageError;
use crate::auth::lock::{LockGuard, LockOptions, try_lock_sync};
use std::path::Path;

/// A concurrent CLI edit can hold the file lock while validating the
/// merged settings and syncing its replacement. Wait for that writer,
/// then re-read the file exactly once. Never replay the edit callback.
pub(super) fn acquire_settings_lock(path: &Path) -> Result<LockGuard, SettingsStorageError> {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(2);
    let options = LockOptions::sync_default();
    loop {
        match try_lock_sync(path, &options) {
            Ok(lock) => return Ok(lock),
            Err(error) if error.is_locked() && Instant::now() < deadline => {
                std::thread::sleep(
                    Duration::from_millis(20)
                        .min(deadline.saturating_duration_since(Instant::now())),
                );
            }
            Err(error) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::with_lock_atomic_file;
    use super::*;
    use std::fs;

    #[test]
    fn settings_edits_wait_for_a_slow_writer_then_read_the_published_value() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let lock = acquire_settings_lock(&path).unwrap();
        let pending = path.clone();
        let worker = std::thread::spawn(move || {
            with_lock_atomic_file::<_, SettingsStorageError>(&pending, false, |_, bytes| Ok(bytes))
        });
        std::thread::sleep(std::time::Duration::from_millis(350));
        fs::write(&path, b"{}").unwrap();
        drop(lock);
        assert_eq!(worker.join().unwrap().unwrap().unwrap(), b"{}");
    }
}
