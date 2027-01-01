//! Scope selection for read baselines shared by file tool definitions.

use std::collections::HashMap;
use std::future::Future;
use std::ops::Deref;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use kiana_core::file_read_cache::FileReadSnapshot;
use kiana_ext_api::types::ExtensionToolContextApi;

use super::{ReadScope, RestoreOutcome};

const DEFAULT_SCOPE: &str = "default";

tokio::task_local! {
    static READ_SCOPE: String;
}

/// Run tools in an explicit scope when the dispatcher supplies an identity distinct from the
/// session exposed through the extension context.
pub async fn with_read_scope<F: Future>(scope_id: impl Into<String>, execution: F) -> F::Output {
    READ_SCOPE.scope(scope_id.into(), execution).await
}

#[derive(Debug, Default)]
struct Scopes {
    named: HashMap<String, Arc<ReadScope>>,
    session: Option<String>,
}

/// Registry of independent session baselines. Calls without a session use the default scope.
#[derive(Debug, Default)]
pub struct ReadStateRegistry {
    default: Arc<ReadScope>,
    scopes: Mutex<Scopes>,
    remote: bool,
}

static GLOBAL_READ_STATE: LazyLock<Arc<ReadStateRegistry>> =
    LazyLock::new(|| Arc::new(ReadStateRegistry::new()));

impl ReadStateRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Track remote file baselines without querying the client's filesystem.
    pub fn new_remote() -> Self {
        Self {
            default: Arc::new(ReadScope::new(true)),
            remote: true,
            ..Self::default()
        }
    }

    pub fn global() -> Arc<Self> {
        Arc::clone(&GLOBAL_READ_STATE)
    }

    fn lock(&self) -> MutexGuard<'_, Scopes> {
        self.scopes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Inspect a baseline without creating a scope or changing the compaction owner.
    pub(crate) fn existing_scope(&self, scope_id: &str) -> Option<Arc<ReadScope>> {
        if normalize(scope_id) == DEFAULT_SCOPE {
            return Some(Arc::clone(&self.default));
        }
        self.lock().named.get(scope_id).cloned()
    }

    /// Access a scope, creating an empty baseline on first use.
    pub fn scope(&self, scope_id: &str) -> Arc<ReadScope> {
        if normalize(scope_id) == DEFAULT_SCOPE {
            return Arc::clone(&self.default);
        }
        Arc::clone(
            self.lock()
                .named
                .entry(scope_id.to_owned())
                .or_insert_with(|| Arc::new(ReadScope::new(self.remote))),
        )
    }

    /// Resolve the scope from the dispatcher or the current execution context.
    pub(crate) fn for_context(&self, ctx: &dyn ExtensionToolContextApi) -> Arc<ReadScope> {
        if let Ok(scope) = READ_SCOPE.try_with(|scope| self.scope(scope)) {
            return scope;
        }
        let id = ctx.session_manager().get_session_id();
        if normalize(id) == DEFAULT_SCOPE {
            return Arc::clone(&self.default);
        }
        let mut scopes = self.lock();
        // Compaction on a session-owned registry uses its context's baseline. The global
        // compatibility instance never treats any named scope as the default.
        if !std::ptr::eq(self, GLOBAL_READ_STATE.as_ref()) {
            scopes.session = Some(id.to_owned());
        }
        Arc::clone(
            scopes
                .named
                .entry(id.to_owned())
                .or_insert_with(|| Arc::new(ReadScope::new(self.remote))),
        )
    }

    /// Access the baseline scope for an explicit session id without an execution context.
    pub fn session_scope(&self, session_id: &str) -> Arc<ReadScope> {
        if normalize(session_id) == DEFAULT_SCOPE {
            return Arc::clone(&self.default);
        }
        let mut scopes = self.lock();
        if !std::ptr::eq(self, GLOBAL_READ_STATE.as_ref()) {
            scopes.session = Some(session_id.to_owned());
        }
        Arc::clone(
            scopes
                .named
                .entry(session_id.to_owned())
                .or_insert_with(|| Arc::new(ReadScope::new(self.remote))),
        )
    }

    /// Copy a parent's read records into a detached child baseline.
    pub fn fork_scope(&self, parent: &str, child: &str) {
        let parent = normalize(parent);
        let child = normalize(child);
        if parent == child {
            return;
        }
        let mut scopes = self.lock();
        let inherited = if parent == DEFAULT_SCOPE {
            self.default.fork()
        } else {
            scopes
                .named
                .get(parent)
                .map_or_else(|| ReadScope::new(self.remote), |scope| scope.fork())
        };
        if child == DEFAULT_SCOPE {
            self.default.replace(inherited);
        } else {
            scopes.named.insert(child.to_owned(), Arc::new(inherited));
        }
    }

    /// Remove the selected scope's baselines and selections.
    pub fn clear_scope(&self, scope_id: &str) {
        if normalize(scope_id) == DEFAULT_SCOPE {
            self.default.clear();
        } else {
            self.lock().named.remove(scope_id);
        }
    }

    fn compaction_scope(&self) -> Arc<ReadScope> {
        let mut scopes = self.lock();
        match scopes.session.clone() {
            Some(id) => Arc::clone(
                scopes
                    .named
                    .entry(id)
                    .or_insert_with(|| Arc::new(ReadScope::new(self.remote))),
            ),
            None => Arc::clone(&self.default),
        }
    }

    /// Export baselines for the session that owns this registry.
    pub fn snapshots(&self, limit: usize) -> Vec<FileReadSnapshot> {
        self.compaction_scope().snapshots(limit)
    }

    /// Restore a verified baseline into the session that owns this registry.
    pub fn restore_snapshot(&self, snapshot: &FileReadSnapshot) -> RestoreOutcome {
        self.compaction_scope().restore_snapshot(snapshot)
    }

    /// Restore validated snapshots, withholding excerpts whose Work ownership is unknown.
    pub fn restore_snapshots(
        &self,
        mut snapshots: Vec<FileReadSnapshot>,
        scoped: bool,
    ) -> Vec<FileReadSnapshot> {
        for snapshot in &mut snapshots {
            let outcome = self.restore_snapshot(snapshot);
            if scoped || outcome != RestoreOutcome::Restored {
                snapshot.content_excerpt.clear();
            }
            if scoped {
                // The write gate was restored above; Work cannot attribute these ranges.
                snapshot.ranges.clear();
            }
        }
        snapshots
    }

    /// Remove all scopes, retaining the session identity for compaction restore.
    pub fn clear(&self) {
        self.lock().named.clear();
        self.default.clear();
    }
}

impl Deref for ReadStateRegistry {
    type Target = ReadScope;

    fn deref(&self) -> &Self::Target {
        &self.default
    }
}

fn normalize(scope_id: &str) -> &str {
    if scope_id.is_empty() {
        DEFAULT_SCOPE
    } else {
        scope_id
    }
}
