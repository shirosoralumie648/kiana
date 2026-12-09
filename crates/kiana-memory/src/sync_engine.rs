//! 单个授权作用域的同步循环。宿主提供已认证的账号传输和执行调度。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::MemoryError;
use crate::service::MemoryService;
use crate::store::{decode_sync_entry, valid_sync_payload};
use crate::sync_layers::{
    MemoryLayer, MemorySharingPolicy, MemorySyncEnvelope, SyncMergeOutcome, build_outbound_batch,
    is_portable_device_id, is_repo_fingerprint, merge_inbound_envelope, wire_u64,
};

mod cloud;
mod proposals;
mod transport;

pub use proposals::{PendingProposal, ProposalQueue};
pub use transport::{InMemorySyncRelay, MemorySyncTransport, PushOutcome, SyncUpdate, SyncWrite};

/// 传输绑定一个已认证账号。不同项目有各自的同步游标和条目空间。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SyncScope {
    Account,
    Project(String),
}

impl SyncScope {
    pub(crate) fn layer_and_project(&self) -> (MemoryLayer, Option<&str>) {
        match self {
            Self::Account => (MemoryLayer::UserGlobal, None),
            Self::Project(id) => (MemoryLayer::ProjectShared, Some(id)),
        }
    }

    pub(crate) fn matches(&self, envelope: &MemorySyncEnvelope) -> bool {
        self.layer_and_project() == (envelope.layer, envelope.project_id.as_deref())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncRuntimeMode {
    Online,
    Offline,
    EphemeralReadOnly,
}

/// 宿主根据已认证的设备身份授予访问权限。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncAccess {
    ReadWrite,
    ProposeOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictResolution {
    KeepLocal,
    KeepRemote,
    /// 以时间戳为先，同毫秒按内容指纹确定胜方。
    MergePreferNewer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncConflictKind {
    Divergent,
    StoreChanged,
    RelayCas,
}

/// 审计只记录已通过共享检查的标识与修订，不包含正文。
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SyncConflict {
    pub entry_id: String,
    #[serde(with = "wire_u64")]
    pub local_revision: u64,
    #[serde(with = "wire_u64")]
    pub remote_revision: u64,
    pub kind: SyncConflictKind,
    pub resolution: Option<ConflictResolution>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct SyncCycleReport {
    pub fetched: usize,
    pub applied: usize,
    pub pushed: usize,
    pub rejected: usize,
    pub conflicts: Vec<SyncConflict>,
    #[serde(with = "wire_u64")]
    pub cursor: u64,
}

impl SyncCycleReport {
    pub fn to_json(&self) -> String {
        let value = serde_json::to_value(self).expect("sync cycle report has JSON fields");
        kiana_json::js_object::stringify(&value)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Store(#[from] MemoryError),
    #[error("sync operation is not permitted for this device and scope")]
    AccessDenied,
    #[error("invalid sync envelope or revision")]
    InvalidEnvelope,
    #[error("sync transport failed")]
    Transport,
    #[error("sync revision exhausted")]
    RevisionExhausted,
    #[error("pending proposal does not exist in this scope")]
    ProposalNotFound,
    #[error("pending proposal no longer matches the local memory")]
    ProposalChanged,
}

/// 一个作用域的后台同步状态。正文、墓碑和已接受的基线由 `MemoryStore` 持久保存。
/// 新实例从远端全量头部重建内存视图，后续按作用域游标增量拉取。
pub struct MemorySyncEngine {
    scope: SyncScope,
    policy: MemorySharingPolicy,
    user_id: Option<String>,
    device_id: String,
    mode: SyncRuntimeMode,
    access: SyncAccess,
    cursor: u64,
    remote: BTreeMap<String, MemorySyncEnvelope>,
    agreed: BTreeMap<String, SyncBaseline>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct SyncBaseline {
    #[serde(with = "wire_u64")]
    pub(crate) revision: u64,
    pub(crate) digest: Option<String>,
}

impl MemorySyncEngine {
    pub fn new(
        scope: SyncScope,
        policy: MemorySharingPolicy,
        device_id: impl Into<String>,
        mode: SyncRuntimeMode,
        access: SyncAccess,
    ) -> Self {
        Self {
            scope,
            policy,
            user_id: None,
            device_id: device_id.into(),
            mode,
            access,
            cursor: 0,
            remote: BTreeMap::new(),
            agreed: BTreeMap::new(),
        }
    }

    /// Binds a sync engine to a host-authenticated user and an authenticated transport.
    pub fn new_authenticated(
        scope: SyncScope,
        policy: MemorySharingPolicy,
        user_id: &str,
        device_id: impl Into<String>,
        mode: SyncRuntimeMode,
        access: SyncAccess,
    ) -> Result<Self, SyncError> {
        if !is_portable_device_id(user_id) {
            return Err(SyncError::AccessDenied);
        }
        let mut engine = Self::new(scope, policy, device_id, mode, access);
        engine.user_id = Some(user_id.to_owned());
        Ok(engine)
    }

    /// 返回最近拉取的已授权正文视图，删除后不再显示正文。
    pub fn read_only_view(&self) -> impl Iterator<Item = &MemorySyncEnvelope> {
        self.remote.values().filter(|envelope| !envelope.tombstone)
    }

    /// 仅返回本作用域中可以直接外发的信封。
    pub fn plan_outbound(&self, candidates: &[MemorySyncEnvelope]) -> Vec<MemorySyncEnvelope> {
        if self.offline() || !self.may_write() || !self.allowed() {
            return Vec::new();
        }
        build_outbound_batch(candidates, &self.policy, &self.device_id)
            .into_iter()
            .filter(|entry| self.permits_envelope(entry))
            .collect()
    }

    /// 拉取、合并并通过记忆服务提交 CAS 写入。访客和临时会话使用 `None`。
    /// 存储或传输失败时，已完成的条目继续有效，下一轮会重新读取本地内容。
    pub fn sync_once(
        &mut self,
        transport: &mut dyn MemorySyncTransport,
        service: Option<&MemoryService>,
        resolution: ConflictResolution,
    ) -> Result<SyncCycleReport, SyncError> {
        let mut report = SyncCycleReport {
            cursor: self.cursor,
            ..SyncCycleReport::default()
        };
        if self.offline() || !self.allowed() {
            return Ok(report);
        }
        if transport.authenticated_user_id() != self.user_id.as_deref() {
            return Err(SyncError::AccessDenied);
        }
        let service = if self.may_write() {
            let service = service.ok_or(SyncError::AccessDenied)?;
            self.check_service(service)?;
            let store = service.store();
            for (id, baseline) in store.load_sync_baselines(&self.scope, &self.device_id)? {
                if self
                    .agreed
                    .get(&id)
                    .is_none_or(|known| known.revision < baseline.revision)
                {
                    self.agreed.insert(id, baseline);
                }
            }
            Some(service)
        } else {
            None
        };
        self.pull(transport, &mut report)?;
        if let Some(service) = service {
            let store = service.store();
            let mut writes = self.reconcile(service, resolution, &mut report)?;
            if report.applied != 0 && !writes.is_empty() {
                // 入站遗忘可能级联删除同一批中原打算发送的正文。
                let current = store.sync_snapshot(&self.scope, &self.device_id)?;
                writes.retain(|write| {
                    current.iter().any(|entry| {
                        entry.entry_id == write.envelope.entry_id
                            && same_content(entry, &write.envelope)
                    })
                });
            }
            for write in writes {
                if self.offline() {
                    break;
                }
                self.push(transport, write, &mut report)?;
            }
            store.save_sync_baselines(&self.scope, &self.device_id, &self.agreed)?;
        }
        Ok(report)
    }

    fn offline(&self) -> bool {
        self.mode == SyncRuntimeMode::Offline
            || std::env::var_os("KIANA_DISABLE_MEMORY").as_deref() == Some("1".as_ref())
            || std::env::var("KIANA_OFFLINE").is_ok_and(|value| {
                ["1", "true", "yes"]
                    .iter()
                    .any(|flag| value.trim().eq_ignore_ascii_case(flag))
            })
    }

    fn may_write(&self) -> bool {
        self.mode != SyncRuntimeMode::EphemeralReadOnly && self.access == SyncAccess::ReadWrite
    }

    fn allowed(&self) -> bool {
        let (layer, project) = self.scope.layer_and_project();
        self.policy.can_sync_outbound(layer, project)
            && project.is_none_or(is_repo_fingerprint)
            && is_portable_device_id(&self.device_id)
    }

    fn check_service(&self, service: &MemoryService) -> Result<(), SyncError> {
        let store = service.store();
        let paths = store.paths();
        if !store.config().writes_enabled() || paths.user_id() != self.user_id.as_deref() {
            return Err(SyncError::AccessDenied);
        }
        if let SyncScope::Project(expected) = &self.scope
            && let Some(workspace) = paths.workspace()
            && crate::ScopePaths::project_at(workspace).repo_fingerprint()
                != Some(expected.as_str())
        {
            return Err(SyncError::AccessDenied);
        }
        store.verify_sync_scope(&self.scope)?;
        Ok(())
    }

    fn permits_envelope(&self, entry: &MemorySyncEnvelope) -> bool {
        // Never allow the local or transient layers onto the transport, including tombstones.
        if matches!(
            entry.layer,
            MemoryLayer::DeviceLocal | MemoryLayer::EphemeralSession
        ) || !self.scope.matches(entry)
        {
            return false;
        }
        if self.user_id.is_none() || entry.tombstone {
            return true;
        }
        decode_sync_entry(entry).is_ok_and(|memory| match entry.layer {
            MemoryLayer::UserGlobal => {
                memory.repo_fingerprint.is_none() && memory.references.is_empty()
            }
            MemoryLayer::ProjectShared => {
                memory.repo_fingerprint == entry.project_id
                    && !memory.references.is_empty()
                    && memory
                        .references
                        .iter()
                        .all(cloud::has_portable_reference_text)
            }
            _ => false,
        })
    }

    fn pull(
        &mut self,
        transport: &mut dyn MemorySyncTransport,
        report: &mut SyncCycleReport,
    ) -> Result<(), SyncError> {
        for SyncUpdate { sequence, envelope } in
            transport.fetch_envelopes(&self.scope, self.cursor)?
        {
            report.fetched += 1;
            if sequence <= self.cursor {
                continue;
            }
            self.cursor = sequence;
            if !self.permits_envelope(&envelope)
                || !matches!(
                    merge_inbound_envelope(None, &envelope),
                    SyncMergeOutcome::Applied(_)
                )
                || !valid_sync_payload(&envelope)
            {
                report.rejected += 1;
                continue;
            }
            if let Some(prior) = self.remote.get(&envelope.entry_id)
                && (envelope.revision <= prior.revision || (prior.tombstone && !envelope.tombstone))
            {
                report.rejected += usize::from(
                    envelope.revision != prior.revision || !same_content(prior, &envelope),
                );
                continue;
            }
            self.remote.insert(envelope.entry_id.clone(), envelope);
        }
        report.cursor = self.cursor;
        Ok(())
    }

    fn reconcile(
        &mut self,
        service: &MemoryService,
        resolution: ConflictResolution,
        report: &mut SyncCycleReport,
    ) -> Result<Vec<SyncWrite>, SyncError> {
        let local: BTreeMap<_, _> = service
            .store()
            .sync_snapshot(&self.scope, &self.device_id)?
            .into_iter()
            .map(|entry| (entry.entry_id.clone(), entry))
            .collect();
        let ids: BTreeSet<_> = local.keys().chain(self.remote.keys()).cloned().collect();
        let mut writes = Vec::new();
        for id in ids {
            let local = local.get(&id);
            let remote = self.remote.get(&id);
            match (local, remote) {
                (Some(local), Some(remote)) if same_content(local, remote) => {
                    record_agreement(&mut self.agreed, remote);
                }
                (_, Some(remote)) if remote.tombstone => {
                    Self::apply_remote(&mut self.agreed, service, local, remote, report)?;
                }
                (Some(local), remote) => {
                    let Some(mut outbound) = self.plan_outbound(std::slice::from_ref(local)).pop()
                    else {
                        report.rejected += 1;
                        continue;
                    };
                    if let Some(remote) = remote {
                        if !local.tombstone && self.select_remote(local, remote, resolution, report)
                        {
                            Self::apply_remote(
                                &mut self.agreed,
                                service,
                                Some(local),
                                remote,
                                report,
                            )?;
                            continue;
                        }
                        if outbound.tombstone {
                            outbound.content_sha256.clone_from(&remote.content_sha256);
                        }
                    }
                    let expected_revision = remote.map_or(0, |entry| entry.revision);
                    outbound.revision = expected_revision
                        .checked_add(1)
                        .ok_or(SyncError::RevisionExhausted)?;
                    writes.push(SyncWrite {
                        expected_revision,
                        envelope: outbound,
                    });
                }
                (None, Some(remote)) => {
                    Self::apply_remote(&mut self.agreed, service, None, remote, report)?;
                }
                (None, None) => {}
            }
        }
        Ok(writes)
    }

    fn select_remote(
        &self,
        local: &MemorySyncEnvelope,
        remote: &MemorySyncEnvelope,
        resolution: ConflictResolution,
        report: &mut SyncCycleReport,
    ) -> bool {
        if let Some(base) = self
            .agreed
            .get(&local.entry_id)
            .and_then(|base| base.digest.as_ref())
        {
            if *base == local.content_sha256 {
                return true;
            }
            if *base == remote.content_sha256 {
                return false;
            }
        }
        report.conflicts.push(SyncConflict {
            entry_id: local.entry_id.clone(),
            local_revision: local.revision,
            remote_revision: remote.revision,
            kind: SyncConflictKind::Divergent,
            resolution: Some(resolution),
        });
        match resolution {
            ConflictResolution::KeepLocal => false,
            ConflictResolution::KeepRemote => true,
            ConflictResolution::MergePreferNewer => {
                (remote.updated_at_ms, &remote.content_sha256)
                    > (local.updated_at_ms, &local.content_sha256)
            }
        }
    }

    fn apply_remote(
        agreed: &mut BTreeMap<String, SyncBaseline>,
        service: &MemoryService,
        local: Option<&MemorySyncEnvelope>,
        remote: &MemorySyncEnvelope,
        report: &mut SyncCycleReport,
    ) -> Result<(), SyncError> {
        if service.apply_sync_envelope(local, remote)? {
            report.applied += 1;
            record_agreement(agreed, remote);
        } else {
            report.conflicts.push(SyncConflict {
                entry_id: remote.entry_id.clone(),
                local_revision: local.map_or(0, |entry| entry.revision),
                remote_revision: remote.revision,
                kind: SyncConflictKind::StoreChanged,
                resolution: None,
            });
        }
        Ok(())
    }

    fn push(
        &mut self,
        transport: &mut dyn MemorySyncTransport,
        write: SyncWrite,
        report: &mut SyncCycleReport,
    ) -> Result<(), SyncError> {
        if !self.permits_envelope(&write.envelope) {
            return Err(SyncError::InvalidEnvelope);
        }
        let envelope = write.envelope.clone();
        match transport.push_envelope(write)? {
            PushOutcome::Applied => {
                report.pushed += 1;
                record_agreement(&mut self.agreed, &envelope);
                self.remote.insert(envelope.entry_id.clone(), envelope);
            }
            PushOutcome::Conflict { actual_revision } => report.conflicts.push(SyncConflict {
                entry_id: envelope.entry_id,
                local_revision: envelope.revision,
                remote_revision: actual_revision,
                kind: SyncConflictKind::RelayCas,
                resolution: None,
            }),
        }
        Ok(())
    }
}

fn same_content(left: &MemorySyncEnvelope, right: &MemorySyncEnvelope) -> bool {
    left.tombstone == right.tombstone
        && (left.tombstone || left.content_sha256 == right.content_sha256)
}

fn record_agreement(agreed: &mut BTreeMap<String, SyncBaseline>, envelope: &MemorySyncEnvelope) {
    if agreed
        .get(&envelope.entry_id)
        .is_none_or(|base| base.revision < envelope.revision)
    {
        agreed.insert(
            envelope.entry_id.clone(),
            SyncBaseline {
                revision: envelope.revision,
                digest: (!envelope.tombstone).then(|| envelope.content_sha256.clone()),
            },
        );
    }
}
