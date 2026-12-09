use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::{BoxError, JsonObject, JsonValue, MAX_SAFE_INTEGER};

/// A current-state document owned by a session.
#[derive(Debug, Clone, Copy)]
pub struct DocumentSemantics;

impl DocumentSemantics {
    pub const SESSION: Self = Self;
}

type Initializer = dyn Fn(Option<&JsonValue>) -> JsonObject + Send + Sync;
type Migration = dyn Fn(JsonObject, i64) -> JsonObject + Send + Sync;

pub struct DocDefinition {
    kind: String,
    version: i64,
    initial: Box<Initializer>,
    migrate: Option<Box<Migration>>,
}

impl DocDefinition {
    pub fn new(kind: impl Into<String>, version: i64, _semantics: DocumentSemantics) -> Self {
        Self {
            kind: kind.into(),
            version,
            initial: Box::new(|_| JsonObject::new()),
            migrate: None,
        }
    }

    pub fn family(kind: impl Into<String>, version: i64, semantics: DocumentSemantics) -> Self {
        Self::new(kind, version, semantics)
    }

    pub fn with_initial(
        mut self,
        initial: impl Fn(Option<&JsonValue>) -> JsonObject + Send + Sync + 'static,
    ) -> Self {
        self.initial = Box::new(initial);
        self
    }

    pub fn with_migrate(
        mut self,
        migrate: impl Fn(JsonObject, i64) -> JsonObject + Send + Sync + 'static,
    ) -> Self {
        self.migrate = Some(Box::new(migrate));
        self
    }

    fn validate(&self) {
        assert!(
            (1..=MAX_SAFE_INTEGER).contains(&self.version),
            "Document {} version must be a positive integer",
            self.kind
        );
    }
}

impl fmt::Debug for DocDefinition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DocDefinition")
            .field("kind", &self.kind)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub struct DocToken(Arc<DocDefinition>);

#[derive(Clone, Debug)]
pub struct DocFamilyToken(Arc<DocDefinition>);

pub fn define_doc(definition: DocDefinition) -> DocToken {
    definition.validate();
    DocToken(Arc::new(definition))
}

pub fn define_doc_family(definition: DocDefinition) -> DocFamilyToken {
    definition.validate();
    DocFamilyToken(Arc::new(definition))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct DocumentAddress {
    pub(super) kind: String,
    pub(super) key: Option<String>,
}

#[derive(Clone, Debug)]
pub struct DocTarget {
    definition: Arc<DocDefinition>,
    key: Option<String>,
    seed: Option<JsonValue>,
}

impl DocTarget {
    pub fn session(token: &DocToken) -> Self {
        Self {
            definition: token.0.clone(),
            key: None,
            seed: None,
        }
    }

    pub fn session_family(token: &DocFamilyToken, key: impl Into<String>, seed: JsonValue) -> Self {
        Self {
            definition: token.0.clone(),
            key: Some(key.into()),
            seed: Some(seed),
        }
    }

    pub(super) fn address(&self) -> DocumentAddress {
        DocumentAddress {
            kind: self.definition.kind.clone(),
            key: self.key.clone(),
        }
    }

    pub(super) fn version(&self) -> i64 {
        self.definition.version
    }

    pub(super) fn initial_value(&self) -> JsonObject {
        (self.definition.initial)(self.seed.as_ref())
    }

    pub(super) fn materialize(&self, stored: &StoredDocument) -> Result<JsonObject, BoxError> {
        let definition = &self.definition;
        if stored.version == definition.version {
            return Ok(stored.value.clone());
        }
        if stored.version > definition.version {
            return Err(format!(
                "Document {} ({}) has newer version {} than {}",
                stored.id, definition.kind, stored.version, definition.version
            )
            .into());
        }
        let migrate = definition.migrate.as_ref().ok_or_else(|| {
            format!(
                "Document {} ({}) requires migration from version {}",
                stored.id, definition.kind, stored.version
            )
        })?;
        Ok(migrate(stored.value.clone(), stored.version))
    }
}

pub(super) struct StoredDocument {
    pub(super) id: i64,
    pub(super) version: i64,
    pub(super) value: JsonObject,
}

/// The shared working copy of a document within one transaction.
#[derive(Clone, Debug)]
pub struct DocDraft {
    value: Arc<Mutex<JsonObject>>,
    open: Arc<AtomicBool>,
}

impl DocDraft {
    pub(super) fn new(value: JsonObject, open: Arc<AtomicBool>) -> Self {
        Self {
            value: Arc::new(Mutex::new(value)),
            open,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, JsonObject> {
        self.value.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(super) fn take(&self) -> JsonObject {
        std::mem::take(&mut *self.lock())
    }

    /// Return a detached copy. Settled drafts read as empty.
    pub fn value(&self) -> JsonObject {
        let value = self.lock();
        if self.open.load(Ordering::Acquire) {
            value.clone()
        } else {
            JsonObject::new()
        }
    }

    /// Hold exclusive access for the lifetime of the edit.
    pub fn value_mut(&mut self) -> std::sync::MutexGuard<'_, JsonObject> {
        let value = self.lock();
        assert!(
            self.open.load(Ordering::Acquire),
            "Cannot use a settled overlay"
        );
        value
    }

    pub fn insert(&mut self, key: String, value: JsonValue) -> Option<JsonValue> {
        self.value_mut().insert(key, value)
    }
}
