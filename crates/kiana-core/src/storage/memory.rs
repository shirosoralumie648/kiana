use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use super::document::{DocumentAddress, StoredDocument};
use super::{BoxError, MAX_SAFE_INTEGER};

/// A document store shared by any session handles constructed with the same instance.
pub struct MemoryStorage {
    pub(super) gate: Arc<tokio::sync::Mutex<()>>,
    inner: RwLock<State>,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) documents: HashMap<DocumentAddress, Arc<StoredDocument>>,
    pub(super) seq: i64,
    pub(super) last_id: i64,
    unavailable: Option<String>,
}

impl Default for MemoryStorage {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryStorage {
    pub fn new() -> Self {
        Self::from_state(State::default())
    }

    pub(super) fn from_state(state: State) -> Self {
        Self {
            gate: Arc::new(tokio::sync::Mutex::new(())),
            inner: RwLock::new(state),
        }
    }

    pub(super) fn read(&self) -> Result<std::sync::RwLockReadGuard<'_, State>, BoxError> {
        let state = self.inner.read().expect("document store read lock");
        if let Some(message) = &state.unavailable {
            return Err(message.clone().into());
        }
        Ok(state)
    }

    pub(super) fn get(
        &self,
        address: &DocumentAddress,
    ) -> Result<Option<Arc<StoredDocument>>, BoxError> {
        Ok(self.read()?.documents.get(address).cloned())
    }

    pub(super) fn apply(&self, batch: Batch) {
        let mut state = self.inner.write().expect("document store write lock");
        for document in batch.documents {
            state
                .documents
                .insert(document.address, Arc::new(document.value));
        }
        state.seq = batch.seq;
        state.last_id = batch.last_id;
    }

    pub(super) fn close(&self) {
        self.unavailable("Storage is closed".to_owned());
    }

    pub(super) fn unavailable(&self, message: String) {
        let mut state = self.inner.write().expect("document store write lock");
        state.unavailable.get_or_insert(message);
    }
}

pub(super) struct Write {
    pub(super) address: DocumentAddress,
    pub(super) value: StoredDocument,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) previous: Option<Arc<StoredDocument>>,
}

pub(super) struct Batch {
    pub(super) seq: i64,
    pub(super) last_id: i64,
    pub(super) documents: Vec<Write>,
}

impl Batch {
    pub(super) fn new(state: &State) -> Self {
        Self {
            seq: state.seq + 1,
            last_id: state.last_id,
            documents: Vec::new(),
        }
    }

    pub(super) fn next_id(&mut self) -> Result<i64, BoxError> {
        if self.last_id == MAX_SAFE_INTEGER {
            return Err("ID space is exhausted".into());
        }
        self.last_id += 1;
        Ok(self.last_id)
    }
}
