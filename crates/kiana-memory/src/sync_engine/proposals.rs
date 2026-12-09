use std::collections::BTreeMap;

use super::{MemorySyncEngine, SyncAccess, SyncError, SyncRuntimeMode, SyncScope};
use crate::service::MemoryService;
use crate::store::valid_sync_payload;
use crate::sync_layers::{MemorySyncEnvelope, build_outbound_batch};

/// 经共享规则筛选的访客提议。基线指纹固定为提议时来访端看到的正文。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingProposal {
    pub id: u64,
    pub scope: SyncScope,
    pub envelope: MemorySyncEnvelope,
    user_id: Option<String>,
    base_digest: Option<String>,
}

/// 仅驻内存的审批队列，由宿主持有并交给同一已认证账号的主设备裁决。
#[derive(Default)]
pub struct ProposalQueue {
    next_id: u64,
    pending: BTreeMap<u64, PendingProposal>,
}

impl ProposalQueue {
    pub fn pending(&self) -> impl Iterator<Item = &PendingProposal> {
        self.pending.values()
    }

    fn for_scope(
        &self,
        id: u64,
        scope: &SyncScope,
        user_id: Option<&str>,
    ) -> Result<&PendingProposal, SyncError> {
        self.pending
            .get(&id)
            .filter(|proposal| proposal.scope == *scope && proposal.user_id.as_deref() == user_id)
            .ok_or(SyncError::ProposalNotFound)
    }
}

impl MemorySyncEngine {
    /// 访客只能提交正文草案。此方法只写入调用方持有的队列。
    pub fn propose(
        &self,
        queue: &mut ProposalQueue,
        candidate: &MemorySyncEnvelope,
    ) -> Result<u64, SyncError> {
        if self.offline()
            || !self.allowed()
            || (self.access != SyncAccess::ProposeOnly
                && self.mode != SyncRuntimeMode::EphemeralReadOnly)
        {
            return Err(SyncError::AccessDenied);
        }
        if candidate.tombstone
            || !self.permits_envelope(candidate)
            || !valid_sync_payload(candidate)
        {
            return Err(SyncError::InvalidEnvelope);
        }
        let envelope = build_outbound_batch(
            std::slice::from_ref(candidate),
            &self.policy,
            &self.device_id,
        )
        .pop()
        .ok_or(SyncError::InvalidEnvelope)?;
        let base = self.remote.get(&envelope.entry_id);
        if base.is_some_and(|entry| entry.tombstone) {
            return Err(SyncError::ProposalChanged);
        }
        let id = queue
            .next_id
            .checked_add(1)
            .ok_or(SyncError::RevisionExhausted)?;
        queue.next_id = id;
        queue.pending.insert(
            id,
            PendingProposal {
                id,
                scope: self.scope.clone(),
                envelope,
                user_id: self.user_id.clone(),
                base_digest: base.map(|entry| entry.content_sha256.clone()),
            },
        );
        Ok(id)
    }

    /// 主设备批准固定内容。作用域和本地基线仍须匹配，失败时保留提议。
    pub fn approve_proposal(
        &self,
        queue: &mut ProposalQueue,
        id: u64,
        service: &MemoryService,
    ) -> Result<(), SyncError> {
        if self.offline() || !self.may_write() || !self.allowed() {
            return Err(SyncError::AccessDenied);
        }
        self.check_service(service)?;
        let proposal = queue.for_scope(id, &self.scope, self.user_id.as_deref())?;
        let current = service
            .store()
            .sync_snapshot(&self.scope, &self.device_id)?
            .into_iter()
            .find(|entry| entry.entry_id == proposal.envelope.entry_id);
        if current.as_ref().is_some_and(|entry| entry.tombstone)
            || current.as_ref().map(|entry| &entry.content_sha256) != proposal.base_digest.as_ref()
        {
            return Err(SyncError::ProposalChanged);
        }
        if !service.apply_sync_envelope(current.as_ref(), &proposal.envelope)? {
            return Err(SyncError::ProposalChanged);
        }
        queue.pending.remove(&id);
        Ok(())
    }

    pub fn reject_proposal(&self, queue: &mut ProposalQueue, id: u64) -> Result<(), SyncError> {
        if self.offline() || !self.may_write() || !self.allowed() {
            return Err(SyncError::AccessDenied);
        }
        queue.for_scope(id, &self.scope, self.user_id.as_deref())?;
        queue.pending.remove(&id);
        Ok(())
    }
}
