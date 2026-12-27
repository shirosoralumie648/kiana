//! Session memory maintenance and the host boundary for authenticated memory sync.

use kiana_memory::sync_engine::{
    MemorySyncEngine, SyncAccess, SyncError, SyncRuntimeMode, SyncScope,
};
pub use kiana_memory::sync_layers::MemoryLayer;
use kiana_memory::sync_layers::MemorySharingPolicy;
use kiana_memory::{MemoryScope, MemoryService, ScopePaths, now_millis, redact};
use kiana_policy::PermissionMode;

use super::AgentSession;

pub const MEMORY_LAYERS: [MemoryLayer; 4] = [
    MemoryLayer::UserGlobal,
    MemoryLayer::ProjectShared,
    MemoryLayer::DeviceLocal,
    MemoryLayer::EphemeralSession,
];

#[derive(Debug, thiserror::Error)]
pub enum DreamError {
    #[error("Memory is disabled. Set memory.enabled to true in settings to use /dream.")]
    Disabled,
    #[error("Memory is read-only for this session. /dream requires write access.")]
    ReadOnly,
    #[error("This session has no available memory stores. Check /memory status.")]
    NoStore,
    #[error("Memory maintenance task failed: {0}")]
    Task(#[from] tokio::task::JoinError),
}

#[derive(Debug, Clone, PartialEq)]
pub enum DreamLayerState {
    Consolidated {
        pruned: usize,
        merged: usize,
        conflicts: usize,
    },
    Failed(String),
    Unavailable,
    DeviceOnly,
    SessionOnly,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DreamLayerResult {
    pub layer: MemoryLayer,
    pub state: DreamLayerState,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DreamCounts {
    pub pruned: usize,
    pub merged: usize,
    /// Committed cross-layer promotions. Dream operates within the original layer.
    pub promoted: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DreamSummary {
    pub counts: DreamCounts,
    pub layers: [DreamLayerResult; 4],
}

/// Outbound eligibility for one running session, using the host's explicit sharing policy.
/// The host supplies the store and transport when it runs a sync cycle.
pub struct MemorySyncBoundary {
    outbound_enabled: bool,
    user_scope: bool,
    project_id: Option<String>,
    policy: MemorySharingPolicy,
}

impl MemorySyncBoundary {
    /// The project must match this session's verified repository fingerprint.
    pub fn outbound_scope(&self, layer: MemoryLayer) -> Option<SyncScope> {
        if !self.outbound_enabled {
            return None;
        }
        match layer {
            MemoryLayer::UserGlobal if self.user_scope => self
                .policy
                .can_sync_outbound(layer, None)
                .then_some(SyncScope::Account),
            MemoryLayer::ProjectShared => self
                .project_id
                .as_ref()
                .filter(|id| self.policy.can_sync_outbound(layer, Some(id)))
                .map(|id| SyncScope::Project(id.clone())),
            MemoryLayer::UserGlobal | MemoryLayer::DeviceLocal | MemoryLayer::EphemeralSession => {
                None
            }
        }
    }

    /// Create a scoped engine for an authenticated host. The engine still checks the
    /// transport's account, the store binding, and each inbound and outbound envelope.
    pub fn open_engine(
        &self,
        layer: MemoryLayer,
        user_id: &str,
        device_id: &str,
        access: SyncAccess,
    ) -> Result<Option<MemorySyncEngine>, SyncError> {
        self.outbound_scope(layer)
            .map(|scope| {
                MemorySyncEngine::new_authenticated(
                    scope,
                    self.policy.clone(),
                    user_id,
                    device_id,
                    SyncRuntimeMode::Online,
                    access,
                )
            })
            .transpose()
    }
}

impl AgentSession {
    /// Consolidate this session's configured persistent stores after a direct user request.
    /// Refresh recall snapshots when a layer was processed, even if the other layer fails.
    pub async fn run_dream(&self) -> Result<DreamSummary, DreamError> {
        let resolution = self.core.memory_resolution_now();
        if !resolution.enabled || !resolution.config.reads_enabled() {
            return Err(DreamError::Disabled);
        }
        if !resolution.config.writes_enabled()
            || self.permission_mode() == Some(PermissionMode::ReadOnly)
        {
            return Err(DreamError::ReadOnly);
        }
        let memory = self.core.active_memory().ok_or(DreamError::NoStore)?;
        let project_allowed =
            resolution.options.root.is_some() || self.core.settings_manager.is_project_trusted();
        let service = |scope| memory.scope(scope).ok().map(|scope| scope.service.clone());
        let stores = [
            service(MemoryScope::User),
            if project_allowed {
                service(MemoryScope::Project)
            } else {
                None
            },
        ];
        if stores.iter().all(Option::is_none) {
            return Err(DreamError::NoStore);
        }
        let summary = tokio::task::spawn_blocking(move || consolidate(stores)).await?;
        self.refresh_memory();
        Ok(summary)
    }

    /// Select the shared layers permitted by local memory settings, trust and runtime mode.
    /// The host supplies the user's sharing consent separately from enabling local memory.
    pub fn memory_sync_boundary(
        &self,
        policy: MemorySharingPolicy,
        mode: SyncRuntimeMode,
    ) -> MemorySyncBoundary {
        let resolution = self.core.memory_resolution_now();
        let memory = self.core.active_memory();
        let outbound_enabled = mode == SyncRuntimeMode::Online
            && resolution.enabled
            && resolution.config.writes_enabled()
            && self.permission_mode() != Some(PermissionMode::ReadOnly)
            && !kiana_core::config::is_offline_mode_enabled();
        let user_scope = memory
            .as_ref()
            .is_some_and(|memory| memory.scope(MemoryScope::User).is_ok());
        let project_id = (outbound_enabled
            && self.core.settings_manager.is_project_trusted()
            && memory
                .as_ref()
                .is_some_and(|memory| memory.scope(MemoryScope::Project).is_ok()))
        .then(|| {
            ScopePaths::project_at(&self.core.cwd)
                .repo_fingerprint()
                .map(str::to_owned)
        })
        .flatten();
        MemorySyncBoundary {
            outbound_enabled,
            user_scope,
            project_id,
            policy,
        }
    }
}

fn consolidate([user, project]: [Option<MemoryService>; 2]) -> DreamSummary {
    let now = now_millis();
    let run = |service: Option<MemoryService>| match service {
        Some(service) => match service.dream_consolidate_approved(now) {
            Ok(report) => DreamLayerState::Consolidated {
                pruned: report.pruned_expired_ids.len(),
                merged: report.merged_duplicates.len(),
                conflicts: report.unresolved_conflicts.len(),
            },
            Err(error) => DreamLayerState::Failed(redact(&error.to_string())),
        },
        None => DreamLayerState::Unavailable,
    };
    let states = [
        run(user),
        run(project),
        DreamLayerState::DeviceOnly,
        DreamLayerState::SessionOnly,
    ];
    let mut counts = DreamCounts::default();
    for state in &states {
        if let DreamLayerState::Consolidated { pruned, merged, .. } = state {
            counts.pruned += pruned;
            counts.merged += merged;
        }
    }
    let mut states = states.into_iter();
    let layers = MEMORY_LAYERS.map(|layer| DreamLayerResult {
        layer,
        state: states.next().expect("all memory layers have a result"),
    });
    DreamSummary { counts, layers }
}
