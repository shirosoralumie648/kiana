//! One run or review per batch, including across processes.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use kiana_core::file_lock::FileLock;

static RUNNING: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Holds a batch while it runs or is reviewed.
#[derive(Debug)]
pub struct BatchClaim {
    directory: PathBuf,
    _lock: FileLock,
}

impl BatchClaim {
    pub(super) fn take(directory: PathBuf) -> Option<Self> {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        if running.contains(&directory) {
            return None;
        }
        let lock = match FileLock::try_acquire_exclusive(directory.join("batch.lock")) {
            Ok(Some(lock)) => lock,
            Ok(None) => return None,
            Err(error) => {
                kiana_core::tracing::warn!(%error, "cannot acquire batch lock");
                return None;
            }
        };
        running.insert(directory.clone());
        Some(Self {
            directory,
            _lock: lock,
        })
    }

    pub(super) fn held(directory: &Path) -> bool {
        RUNNING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(directory)
    }
}

impl Drop for BatchClaim {
    fn drop(&mut self) {
        RUNNING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.directory);
    }
}
