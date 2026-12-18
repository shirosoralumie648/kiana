//! Native JSONL storage using the existing version-1 main and sidecar format.

mod delta;
mod disk;
mod format;
mod recovery;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::BoxError;
use super::file_durability;
use super::memory::{Batch, MemoryStorage};

const MAIN_FILE: &str = "main.jsonl";
const LOCK_FILE: &str = ".jsonl-writer.lock";
const RECLAIM_SUFFIX: &str = ".reclaim";

/// Native JSONL opens and commits run off the async executor.
pub struct JsonlStorage {
    pub(super) memory: MemoryStorage,
    directory: PathBuf,
    options: JsonlStorageOptions,
    lock: Mutex<Option<file_durability::WriterLease>>,
}

#[derive(Debug, Clone, Copy)]
pub struct JsonlStorageOptions {
    /// Flush new log data before acknowledging a commit.
    pub fsync: bool,
}

impl Default for JsonlStorageOptions {
    fn default() -> Self {
        Self { fsync: true }
    }
}

/// Open or create a document store and recover its last confirmed commit.
pub async fn open_node_jsonl_storage(
    directory: impl AsRef<Path>,
    options: JsonlStorageOptions,
) -> Result<JsonlStorage, BoxError> {
    let directory = directory.as_ref().to_owned();
    tokio::task::spawn_blocking(move || JsonlStorage::open(directory, options)).await?
}

impl JsonlStorage {
    fn open(directory: PathBuf, options: JsonlStorageOptions) -> Result<Self, BoxError> {
        file_durability::create_dir_all(&directory)
            .map_err(|error| disk::file_error("directory creation", error))?;
        let directory = directory
            .canonicalize()
            .map_err(|error| disk::file_error("directory resolution", error))?;
        let lock = file_durability::open_lock(&directory.join(LOCK_FILE))
            .map_err(|error| disk::file_error("directory lock open", error))?;
        file_durability::sync_directory(&directory)
            .map_err(|error| disk::file_error("parent directory sync", error))?;
        let lock = file_durability::lock_file_blocking(lock)
            .map_err(|error| disk::file_error("directory lock", error))?;
        let state = recovery::recover(&directory, options)?;
        Ok(Self {
            memory: MemoryStorage::from_state(state),
            directory,
            options,
            lock: Mutex::new(Some(lock)),
        })
    }

    pub(super) async fn publish(
        self: Arc<Self>,
        batch: Batch,
        gate: tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<(), BoxError> {
        // Once started, a publication owns the gate and writer lock until both
        // the disk marker and the corresponding memory snapshot are settled.
        tokio::task::spawn_blocking(move || {
            let _gate = gate;
            let encoded = format::encode(&batch);
            if let Err(error) = self.append(&encoded) {
                self.memory
                    .unavailable("JSONL storage is poisoned and must be reopened".to_owned());
                self.release_lock();
                return Err(error);
            }
            self.memory.apply(batch);
            self.reclaim(&encoded);
            Ok(())
        })
        .await?
    }

    pub(super) fn release_lock(&self) {
        self.lock.lock().expect("JSONL writer lock").take();
    }

    fn append(&self, commit: &format::EncodedCommit) -> Result<(), BoxError> {
        let mut created = false;
        for sidecar in &commit.sidecars {
            created |= disk::append(
                &self.directory.join(&sidecar.name),
                &sidecar.line,
                self.options.fsync,
            )?;
        }
        if created {
            disk::sync_directory(&self.directory)?;
        }
        let main = self.directory.join(MAIN_FILE);
        if disk::append(&main, &commit.marker, self.options.fsync)? {
            disk::sync_directory(&self.directory)?;
        }
        Ok(())
    }

    fn reclaim(&self, commit: &format::EncodedCommit) {
        for sidecar in commit.sidecars.iter().filter(|sidecar| sidecar.reclaim) {
            let _ = disk::replace(
                &self.directory,
                &sidecar.name,
                &sidecar.line,
                self.options.fsync,
            );
        }
    }
}
