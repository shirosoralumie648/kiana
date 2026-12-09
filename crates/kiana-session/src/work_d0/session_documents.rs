//! Access to transactional documents for a single durable session slot.

use std::any::Any;
use std::path::PathBuf;

use kiana_core::storage::{DocTarget, JsonObject, SessionChange};

use crate::durable_store::DurableSessionStore;

/// A single slot using the session store's existing transaction and ownership rules.
pub struct DurableSessionDocuments {
    store: DurableSessionStore,
    slot: String,
}

impl DurableSessionDocuments {
    pub fn new(root: impl Into<PathBuf>, slot: impl Into<String>) -> Self {
        Self {
            store: DurableSessionStore::new(root),
            slot: slot.into(),
        }
    }

    pub async fn snapshot(&self, target: &DocTarget) -> Result<Option<JsonObject>, String> {
        self.store.snapshot(&self.slot, target).await
    }

    pub async fn commit(&self, change: &dyn SessionChange) -> Result<Box<dyn Any + Send>, String> {
        self.store.commit(&self.slot, change).await
    }
}
