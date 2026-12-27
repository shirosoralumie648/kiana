//! One run per batch in this process. A second run would take the items the
//! first one is still working on for lost ones and mark them for reconciliation.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

static RUNNING: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Holds a batch while it runs; dropping it lets the next run start.
#[derive(Debug)]
pub struct BatchClaim(PathBuf);

impl BatchClaim {
    pub(super) fn take(directory: PathBuf) -> Option<Self> {
        RUNNING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(directory.clone())
            .then(|| Self(directory))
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
            .remove(&self.0);
    }
}
