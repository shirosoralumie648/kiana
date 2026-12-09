use std::collections::BTreeMap;

use super::{SyncError, SyncScope};
use crate::sync_layers::{
    MemoryLayer, MemorySyncEnvelope, SyncMergeOutcome, is_portable_device_id, is_repo_fingerprint,
    merge_inbound_envelope,
};

/// 一个已认证账号的传输。游标属于作用域，条目修订用于 CAS。
pub trait MemorySyncTransport {
    /// Account identity established by this transport's authenticated connection.
    fn authenticated_user_id(&self) -> Option<&str> {
        None
    }

    /// 按 `sequence` 严格递增返回游标之后的已提交条目头。可以合并同一条目的中间修订，
    /// 但不得跳过游标范围内其他条目的最新头。必须返回墓碑。
    fn fetch_envelopes(
        &mut self,
        scope: &SyncScope,
        since_revision: u64,
    ) -> Result<Vec<SyncUpdate>, SyncError>;

    /// 原子比较并写入直接后继。修订 0 代表条目不存在。已提交墓碑永久禁止写入同 ID 正文。
    fn push_envelope(&mut self, write: SyncWrite) -> Result<PushOutcome, SyncError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncUpdate {
    pub sequence: u64,
    pub envelope: MemorySyncEnvelope,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncWrite {
    pub expected_revision: u64,
    pub envelope: MemorySyncEnvelope,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushOutcome {
    Applied,
    Conflict { actual_revision: u64 },
}

/// 单账号内存中继。每个作用域保留最新条目头和单调游标，提供确定性 CAS。
#[derive(Default)]
pub struct InMemorySyncRelay {
    user_id: Option<String>,
    scopes: BTreeMap<SyncScope, RelayScope>,
}

impl InMemorySyncRelay {
    pub fn for_user(user_id: &str) -> Result<Self, SyncError> {
        if !is_portable_device_id(user_id) {
            return Err(SyncError::AccessDenied);
        }
        Ok(Self {
            user_id: Some(user_id.to_owned()),
            ..Self::default()
        })
    }
}

#[derive(Default)]
struct RelayScope {
    sequence: u64,
    heads: BTreeMap<String, SyncUpdate>,
}

impl MemorySyncTransport for InMemorySyncRelay {
    fn authenticated_user_id(&self) -> Option<&str> {
        self.user_id.as_deref()
    }

    fn fetch_envelopes(
        &mut self,
        scope: &SyncScope,
        since_revision: u64,
    ) -> Result<Vec<SyncUpdate>, SyncError> {
        if let SyncScope::Project(id) = scope
            && !is_repo_fingerprint(id)
        {
            return Err(SyncError::InvalidEnvelope);
        }
        let mut updates = Vec::new();
        if let Some(state) = self.scopes.get(scope) {
            updates.extend(
                state
                    .heads
                    .values()
                    .filter(|head| head.sequence > since_revision)
                    .cloned(),
            );
            updates.sort_by_key(|update| update.sequence);
        }
        Ok(updates)
    }

    fn push_envelope(&mut self, write: SyncWrite) -> Result<PushOutcome, SyncError> {
        let SyncWrite {
            expected_revision,
            envelope,
        } = write;
        if expected_revision.checked_add(1) != Some(envelope.revision)
            || !matches!(
                merge_inbound_envelope(None, &envelope),
                SyncMergeOutcome::Applied(_)
            )
        {
            return Err(SyncError::InvalidEnvelope);
        }
        let scope = match (envelope.layer, &envelope.project_id) {
            (MemoryLayer::UserGlobal, None) => SyncScope::Account,
            (MemoryLayer::ProjectShared, Some(id)) => SyncScope::Project(id.clone()),
            _ => return Err(SyncError::InvalidEnvelope),
        };
        let state = self.scopes.entry(scope).or_default();
        let head = state.heads.get(&envelope.entry_id);
        let actual_revision = head.map_or(0, |head| head.envelope.revision);
        if expected_revision != actual_revision
            || head.is_some_and(|head| head.envelope.tombstone && !envelope.tombstone)
        {
            return Ok(PushOutcome::Conflict { actual_revision });
        }
        state.sequence = state
            .sequence
            .checked_add(1)
            .ok_or(SyncError::RevisionExhausted)?;
        state.heads.insert(
            envelope.entry_id.clone(),
            SyncUpdate {
                sequence: state.sequence,
                envelope,
            },
        );
        Ok(PushOutcome::Applied)
    }
}
