use std::path::Path;
use std::sync::Arc;

use crate::config::{MemoryConfig, MemoryPreset};
use crate::error::{MemoryError, MemoryResult};
use crate::store::MemoryStore;

use super::{MemoryService, MemoryWriteGate, WriteRequest, WriteSource};

impl MemoryService {
    pub(crate) fn ensure_enabled(&self) -> MemoryResult<()> {
        if self.store.config().reads_enabled() {
            return Ok(());
        }
        Err(MemoryError::PermissionDenied {
            reason: "memory is disabled".into(),
        })
    }

    pub(crate) fn ensure_writes(&self) -> MemoryResult<()> {
        self.ensure_enabled()?;
        if self.store.config().writes_enabled() {
            return Ok(());
        }
        Err(MemoryError::PermissionDenied {
            reason: "memory is read-only in this workspace or profile".into(),
        })
    }

    pub(super) fn authorize_write(&self, request: &WriteRequest) -> MemoryResult<()> {
        self.ensure_writes()?;
        if matches!(
            (self.store.config().preset, request.source),
            (
                MemoryPreset::Manual | MemoryPreset::Strict,
                WriteSource::Tool | WriteSource::Extraction
            )
        ) {
            return Err(MemoryError::PermissionDenied {
                reason: "this memory preset requires an explicit user action or approval".into(),
            });
        }
        self.gate.authorize(request)
    }
}

/// Resolve a project service with the host's actual trust decision and authorization gate.
pub fn open_project_service_for_workspace(
    cwd: impl AsRef<Path>,
    preset: MemoryPreset,
    workspace_trusted: bool,
    gate: Arc<dyn MemoryWriteGate>,
) -> MemoryResult<MemoryService> {
    let config = MemoryConfig::for_workspace(preset, workspace_trusted);
    Ok(MemoryService::new(
        MemoryStore::open_project(cwd, config)?,
        gate,
    ))
}
