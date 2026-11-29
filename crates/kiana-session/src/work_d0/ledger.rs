//! Work v3 的单一写入口。状态、修订和 journal 同批提交，消费方只能读取已提交事件。

use std::any::Any;
use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use kiana_chord::context::BACKGROUND_CONTEXT;
use kiana_durable::session::{SessionImpl, create_session};
use kiana_durable::storage::MemoryStorage;
use kiana_durable::{
    BoxError, DocDefinition, DocTarget, DocToken, DocumentSemantics, JsonObject, Session,
    SessionChange, Tx, define_doc,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::durable_store::DurableSessionStore;
use crate::subagent::work::RunId;

pub use super::types::{CommitError, CommitReceipt};
use super::types::{
    ConversationId, Digest, JournalSeq, WorkRevision, WorkUid, canonical_json_string,
};

pub const WORK_LEDGER_V3_SCHEMA_VERSION: u32 = 3;
pub const WORK_LEDGER_V3_DOC_KIND: &str = "kiana.work_ledger_v3";

static LEDGER_DOC: LazyLock<DocToken> = LazyLock::new(|| {
    define_doc(DocDefinition::new(
        WORK_LEDGER_V3_DOC_KIND,
        1,
        DocumentSemantics::SESSION,
    ))
});
static LEGACY_DOC: LazyLock<DocToken> = LazyLock::new(|| {
    define_doc(
        DocDefinition::new("kiana.work_records", 1, DocumentSemantics::SESSION)
            .with_initial(|_| JsonObject::from_iter([("version".to_owned(), Value::Null)])),
    )
});

pub(super) fn ledger_target() -> DocTarget {
    DocTarget::session(&LEDGER_DOC)
}

pub(super) fn legacy_target() -> DocTarget {
    DocTarget::session(&LEGACY_DOC)
}

pub(super) fn legacy_absent(draft: &JsonObject) -> bool {
    draft.len() == 1 && draft.get("version") == Some(&Value::Null)
}

pub(super) fn legacy_cutover_marker() -> JsonObject {
    // 旧写入器要求 records 键存在。标记与新账本在同一个批次生效。
    JsonObject::from_iter([(
        "version".to_owned(),
        Value::from(WORK_LEDGER_V3_SCHEMA_VERSION),
    )])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkLifecycleV3 {
    Open,
    Running,
    AwaitingApproval,
    Submitted,
    Accepted,
    UserAcceptedUnverified,
    NeedsManualReconciliation,
    Rejected,
    Closed,
    Archived,
}

impl WorkLifecycleV3 {
    pub(super) fn requires_active_run(self) -> bool {
        matches!(self, Self::Running | Self::AwaitingApproval)
    }

    fn permits_update_to(self, next: Self) -> bool {
        use WorkLifecycleV3::*;
        // 独立验收写入由 S5 接线；普通生命周期变更不可直接产生 Accepted。
        matches!(
            (self, next),
            (Running, AwaitingApproval)
                | (AwaitingApproval, Running)
                | (Submitted, NeedsManualReconciliation)
                | (Submitted, Rejected | UserAcceptedUnverified)
                | (
                    Open | Submitted
                        | Accepted
                        | UserAcceptedUnverified
                        | NeedsManualReconciliation
                        | Rejected,
                    Closed
                )
                | (Closed, Archived)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunTerminalOutcome {
    Success,
    Failed,
    Suspended,
    Cancelled,
    TimedOut,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunTerminalProjection {
    pub run_id: RunId,
    pub outcome: RunTerminalOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkLedgerV3 {
    pub work_uid: WorkUid,
    pub owner: ConversationId,
    pub detached: bool,
    pub revision: WorkRevision,
    pub lifecycle: WorkLifecycleV3,
    pub active_run: Option<RunId>,
    pub run_terminal: Option<RunTerminalProjection>,
    pub journal_cursor: JournalSeq,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerRequest {
    pub work_uid: WorkUid,
    pub caller: ConversationId,
    pub expected: WorkRevision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LedgerChange {
    CreateWork {
        request: LedgerRequest,
        owner: ConversationId,
        detached: bool,
    },
    BeginTopLevelRun {
        request: LedgerRequest,
        run_id: RunId,
    },
    FinishTopLevelRun {
        request: LedgerRequest,
        terminal: RunTerminalProjection,
    },
    UpdateLifecycle {
        request: LedgerRequest,
        lifecycle: WorkLifecycleV3,
    },
    RecordAuditEvent {
        request: LedgerRequest,
        event: String,
    },
}

impl LedgerChange {
    fn request(&self) -> &LedgerRequest {
        match self {
            Self::CreateWork { request, .. }
            | Self::BeginTopLevelRun { request, .. }
            | Self::FinishTopLevelRun { request, .. }
            | Self::UpdateLifecycle { request, .. }
            | Self::RecordAuditEvent { request, .. } => request,
        }
    }

    fn preflight(&self) -> Result<(), CommitError> {
        if let Self::CreateWork {
            owner, detached, ..
        } = self
        {
            authorize(self.request(), owner, *detached)?;
        }
        if self.request().work_uid.0.trim().is_empty() || self.request().caller.0.trim().is_empty()
        {
            return Err(CommitError::InvalidChange(
                "work UID and caller must be non-empty".to_owned(),
            ));
        }
        Ok(())
    }
}

pub trait WorkWriter {
    fn commit(
        &mut self,
        expected: WorkRevision,
        change: LedgerChange,
    ) -> Result<CommitReceipt, CommitError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum LedgerEvent {
    Change {
        change: LedgerChange,
    },
    AdoptV2 {
        migration_id: String,
        source_fingerprint: Digest,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalEntry {
    pub journal_seq: JournalSeq,
    pub event: LedgerEvent,
    pub states: Vec<WorkLedgerV3>,
}

/// 消费者持有自己的游标，并以序号作为幂等键提交外部投影。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JournalReplayCursor(pub JournalSeq);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerSnapshot {
    pub schema_version: u32,
    pub works: BTreeMap<WorkUid, WorkLedgerV3>,
    pub journal: Vec<JournalEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) adoption: Option<super::migration::AdoptionReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) legacy_archive: Option<String>,
}

impl Default for LedgerSnapshot {
    fn default() -> Self {
        Self {
            schema_version: WORK_LEDGER_V3_SCHEMA_VERSION,
            works: BTreeMap::new(),
            journal: Vec::new(),
            adoption: None,
            legacy_archive: None,
        }
    }
}

impl LedgerSnapshot {
    pub fn journal_watermark(&self) -> JournalSeq {
        self.journal
            .last()
            .map_or(JournalSeq::ZERO, |entry| entry.journal_seq)
    }

    /// 校验序号后读取已提交快照。回调失败时保留最后一次成功的游标。
    pub fn replay(
        &self,
        cursor: &mut JournalReplayCursor,
        mut apply: impl FnMut(&JournalEntry) -> Result<(), CommitError>,
    ) -> Result<usize, CommitError> {
        self.verify()?;
        let index = usize::try_from(cursor.0.0)
            .ok()
            .filter(|index| *index <= self.journal.len())
            .ok_or_else(|| {
                CommitError::InvalidChange("replay cursor is past the journal".into())
            })?;
        for entry in &self.journal[index..] {
            apply(entry)?;
            cursor.0 = entry.journal_seq;
        }
        Ok(self.journal.len() - index)
    }

    pub(super) fn decode(value: JsonObject) -> Result<Self, CommitError> {
        let wire = Value::from_iter(value);
        let version = wire
            .get("schemaVersion")
            .and_then(Value::as_u64)
            .and_then(|version| u32::try_from(version).ok())
            .ok_or_else(|| CommitError::Storage("invalid ledger schema version".into()))?;
        if version != WORK_LEDGER_V3_SCHEMA_VERSION {
            return Err(CommitError::UnsupportedSchema(version));
        }
        let snapshot: Self = serde_json::from_value(wire).map_err(storage_error)?;
        snapshot.verify()?;
        Ok(snapshot)
    }

    fn verify(&self) -> Result<(), CommitError> {
        let mut projected = BTreeMap::new();
        let mut watermark = JournalSeq::ZERO;
        for entry in &self.journal {
            if watermark.next() != Some(entry.journal_seq) {
                return Err(CommitError::Storage("non-contiguous ledger journal".into()));
            }
            watermark = entry.journal_seq;
            match &entry.event {
                LedgerEvent::Change { change } => {
                    let prior = projected.get(&change.request().work_uid);
                    let expected = reduce(prior, change.request().expected, change, watermark)
                        .map_err(storage_error)?;
                    if entry.states.as_slice() != [expected] {
                        return Err(CommitError::Storage("ledger journal state mismatch".into()));
                    }
                }
                LedgerEvent::AdoptV2 {
                    migration_id,
                    source_fingerprint,
                } => {
                    let receipt_matches = self.adoption.as_ref().is_some_and(|receipt| {
                        receipt.migration_id == *migration_id
                            && receipt.source_fingerprint == *source_fingerprint
                            && receipt.journal_seq == watermark
                            && receipt.migrated_works == entry.states.len()
                    });
                    let archive_matches = self.legacy_archive.as_ref().is_some_and(|archive| {
                        Digest::from_bytes(archive.as_bytes()) == *source_fingerprint
                    });
                    if watermark != JournalSeq(1)
                        || !receipt_matches
                        || !archive_matches
                        || entry.states.iter().any(|state| {
                            state.revision != WorkRevision(1)
                                || state.journal_cursor != watermark
                                || state.work_uid.as_str().trim().is_empty()
                                || state.owner.as_str().trim().is_empty()
                                || (state.detached && state.active_run.is_some())
                                || state.active_run.is_some()
                                    != state.lifecycle.requires_active_run()
                        })
                    {
                        return Err(CommitError::Storage("invalid ledger adoption entry".into()));
                    }
                    if entry
                        .states
                        .windows(2)
                        .any(|pair| pair[0].work_uid >= pair[1].work_uid)
                    {
                        return Err(CommitError::Storage(
                            "duplicate or unsorted adopted work UID".into(),
                        ));
                    }
                }
            }
            for state in &entry.states {
                projected.insert(state.work_uid.clone(), state.clone());
            }
        }
        let has_adoption = self
            .journal
            .first()
            .is_some_and(|entry| matches!(entry.event, LedgerEvent::AdoptV2 { .. }));
        if projected != self.works
            || has_adoption != self.adoption.is_some()
            || has_adoption != self.legacy_archive.is_some()
        {
            return Err(CommitError::Storage(
                "ledger state disagrees with journal".into(),
            ));
        }
        Ok(())
    }

    fn apply(
        &mut self,
        expected: WorkRevision,
        change: &LedgerChange,
    ) -> Result<CommitReceipt, CommitError> {
        let seq = self
            .journal_watermark()
            .next()
            .filter(|seq| seq.0 <= MAX_SAFE_JSON_INTEGER)
            .ok_or_else(|| CommitError::InvalidTransition("journal sequence exhausted".into()))?;
        let work_uid = &change.request().work_uid;
        let state = reduce(self.works.get(work_uid), expected, change, seq)?;
        if let LedgerChange::BeginTopLevelRun { run_id, .. } = change
            && self.journal.iter().any(|entry| {
                entry.states.iter().any(|state| {
                    state.work_uid == *work_uid
                        && (state.active_run.as_ref() == Some(run_id)
                            || state
                                .run_terminal
                                .as_ref()
                                .is_some_and(|terminal| terminal.run_id == *run_id))
                })
            })
        {
            return Err(CommitError::InvalidChange(
                "run ID has already been used".into(),
            ));
        }
        let entry = JournalEntry {
            journal_seq: seq,
            event: LedgerEvent::Change {
                change: change.clone(),
            },
            states: vec![state.clone()],
        };
        let event_wire = serde_json::to_value(&entry).map_err(storage_error)?;
        let receipt = CommitReceipt {
            work_uid: work_uid.clone(),
            revision: state.revision,
            journal_seq: seq,
            active_run: state.active_run.clone(),
            event_digest: Digest::from_bytes(canonical_json_string(&event_wire).as_bytes()),
        };
        self.works.insert(work_uid.clone(), state);
        self.journal.push(entry);
        Ok(receipt)
    }
}

// durable 和 kiana-json 以 JS 数值语义写入，水位超过精确整数范围时拒绝推进。
const MAX_SAFE_JSON_INTEGER: u64 = 9_007_199_254_740_991;

fn authorize(
    request: &LedgerRequest,
    owner: &ConversationId,
    detached: bool,
) -> Result<(), CommitError> {
    if detached {
        return Err(CommitError::DetachedWork {
            work: request.work_uid.clone(),
        });
    }
    if &request.caller != owner {
        return Err(CommitError::OwnerMismatch {
            work: request.work_uid.clone(),
            caller: request.caller.clone(),
            owner: owner.clone(),
        });
    }
    Ok(())
}

fn reduce(
    current: Option<&WorkLedgerV3>,
    expected: WorkRevision,
    change: &LedgerChange,
    seq: JournalSeq,
) -> Result<WorkLedgerV3, CommitError> {
    change.preflight()?;
    let request = change.request();
    if let Some(state) = current {
        authorize(request, &state.owner, state.detached)?;
    }
    let actual = current.map_or(WorkRevision::ZERO, |state| state.revision);
    if request.expected != expected {
        return Err(CommitError::InvalidChange(
            "request and commit revisions differ".into(),
        ));
    }
    if actual != expected {
        return Err(CommitError::RevisionConflict { expected, actual });
    }
    let revision = actual
        .next()
        .filter(|revision| revision.0 <= MAX_SAFE_JSON_INTEGER)
        .ok_or_else(|| CommitError::InvalidTransition("work revision exhausted".into()))?;
    if let LedgerChange::CreateWork { owner, .. } = change {
        if current.is_some() {
            return Err(CommitError::InvalidTransition("work already exists".into()));
        }
        return Ok(WorkLedgerV3 {
            work_uid: request.work_uid.clone(),
            owner: owner.clone(),
            detached: false,
            revision,
            lifecycle: WorkLifecycleV3::Open,
            active_run: None,
            run_terminal: None,
            journal_cursor: seq,
        });
    }

    let mut state = current
        .cloned()
        .ok_or_else(|| CommitError::InvalidTransition("work does not exist".into()))?;
    match change {
        LedgerChange::BeginTopLevelRun { run_id, .. } => {
            if let Some(active_run) = &state.active_run {
                return Err(CommitError::ActiveRunConflict {
                    work: state.work_uid,
                    active_run: active_run.0.clone(),
                });
            }
            if run_id.0.trim().is_empty() {
                return Err(CommitError::InvalidChange(
                    "run ID must be non-empty".into(),
                ));
            }
            if !matches!(
                state.lifecycle,
                WorkLifecycleV3::Open | WorkLifecycleV3::Submitted | WorkLifecycleV3::Rejected
            ) {
                return Err(CommitError::InvalidTransition(
                    "work cannot begin a new run".into(),
                ));
            }
            state.active_run = Some(run_id.clone());
            state.lifecycle = WorkLifecycleV3::Running;
        }
        LedgerChange::FinishTopLevelRun { terminal, .. } => {
            if state.active_run.as_ref() != Some(&terminal.run_id) {
                return Err(CommitError::InvalidTransition(
                    "run is not the active run".into(),
                ));
            }
            state.active_run = None;
            state.run_terminal = Some(terminal.clone());
            state.lifecycle = WorkLifecycleV3::Submitted;
        }
        LedgerChange::UpdateLifecycle { lifecycle, .. } => {
            if !state.lifecycle.permits_update_to(*lifecycle)
                || state.active_run.is_some() != lifecycle.requires_active_run()
            {
                return Err(CommitError::InvalidTransition(format!(
                    "cannot change work lifecycle from {:?} to {lifecycle:?}",
                    state.lifecycle
                )));
            }
            state.lifecycle = *lifecycle;
        }
        LedgerChange::RecordAuditEvent { event, .. } => {
            if event.trim().is_empty() {
                return Err(CommitError::InvalidChange(
                    "audit event must be non-empty".into(),
                ));
            }
        }
        LedgerChange::CreateWork { .. } => unreachable!(),
    }
    state.revision = revision;
    state.journal_cursor = seq;
    Ok(state)
}

enum Backend {
    Durable(DurableSessionStore),
    InProcess(SessionImpl),
}

/// 一个会话槽位的 v3 账本。所有句柄共享该槽位的 durable 变更线。
#[derive(Clone)]
pub struct DurableWorkLedgerV3 {
    backend: Arc<Backend>,
    slot: String,
}

impl DurableWorkLedgerV3 {
    pub fn new(root: impl Into<PathBuf>, slot: impl Into<String>) -> Self {
        Self {
            backend: Arc::new(Backend::Durable(DurableSessionStore::new(root))),
            slot: slot.into(),
        }
    }

    /// 使用内存 Storage 跑同一套 SessionChange 和 Tx 批次，克隆句柄共享已提交状态。
    pub fn in_process(slot: impl Into<String>) -> Self {
        Self {
            backend: Arc::new(Backend::InProcess(create_session(Arc::new(
                MemoryStorage::new(),
            )))),
            slot: slot.into(),
        }
    }

    pub fn slot(&self) -> &str {
        &self.slot
    }

    pub(super) fn storage_path(&self) -> Option<PathBuf> {
        match &*self.backend {
            Backend::Durable(store) => Some(store.session_path(&self.slot)),
            Backend::InProcess(_) => None,
        }
    }

    pub async fn snapshot(&self) -> Result<Option<LedgerSnapshot>, CommitError> {
        self.read_doc(&ledger_target())
            .await?
            .map(LedgerSnapshot::decode)
            .transpose()
    }

    /// LocalSet 调用方可直接等待同一写入边界。
    pub async fn commit_async(
        &self,
        expected: WorkRevision,
        change: LedgerChange,
    ) -> Result<CommitReceipt, CommitError> {
        change.preflight()?;
        if !matches!(change, LedgerChange::CreateWork { .. })
            && self.read_doc(&ledger_target()).await?.is_none()
        {
            return Err(CommitError::InvalidTransition("work does not exist".into()));
        }
        self.transact(&CommitLedger { expected, change })
            .await
            .map_err(commit_rejection)
    }

    pub(super) async fn read_doc(
        &self,
        target: &DocTarget,
    ) -> Result<Option<JsonObject>, CommitError> {
        match &*self.backend {
            Backend::Durable(store) => store
                .snapshot(&self.slot, target)
                .await
                .map_err(storage_error),
            Backend::InProcess(session) => session
                .snapshot(target, &**BACKGROUND_CONTEXT)
                .await
                .map_err(storage_error),
        }
    }

    pub(super) async fn transact<T: Send + 'static>(
        &self,
        change: &dyn SessionChange,
    ) -> Result<T, BoxError> {
        let result = match &*self.backend {
            Backend::Durable(store) => {
                let capture = CaptureRejection {
                    change,
                    rejection: Mutex::new(None),
                };
                store.commit(&self.slot, &capture).await.map_err(|error| {
                    capture
                        .rejection
                        .into_inner()
                        .expect("rejection lock")
                        .unwrap_or_else(|| Box::new(storage_error(error)))
                })?
            }
            Backend::InProcess(session) => {
                Session::commit(session, change, &**BACKGROUND_CONTEXT, Default::default()).await?
            }
        };
        result.downcast::<T>().map(|value| *value).map_err(|_| {
            Box::new(storage_error("unexpected ledger transaction result")) as BoxError
        })
    }
}

impl WorkWriter for DurableWorkLedgerV3 {
    /// 供同步宿主调用。Tokio 宿主使用 commit_async，避免阻塞同一条变更线。
    fn commit(
        &mut self,
        expected: WorkRevision,
        change: LedgerChange,
    ) -> Result<CommitReceipt, CommitError> {
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(CommitError::InvalidChange(
                "use commit_async inside a Tokio runtime".into(),
            ));
        }
        block_on(self.commit_async(expected, change))?
    }
}

pub(super) fn block_on<T>(future: impl Future<Output = T>) -> Result<T, CommitError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(storage_error)?;
    Ok(runtime.block_on(future))
}

// DurableSessionStore 的错误出口只保留文本。事务回调的类型化拒绝随句柄返回，
// 同时向 Session 返回 Err，使已经打开或修改的草稿全部丢弃。
struct CaptureRejection<'a> {
    change: &'a dyn SessionChange,
    rejection: Mutex<Option<BoxError>>,
}

#[async_trait]
impl SessionChange for CaptureRejection<'_> {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn Any + Send>, BoxError> {
        self.change.run(tx).await.map_err(|error| {
            let message = std::io::Error::other(error.to_string());
            *self.rejection.lock().expect("rejection lock") = Some(error);
            Box::new(message) as BoxError
        })
    }
}

fn commit_rejection(error: BoxError) -> CommitError {
    match error.downcast::<CommitError>() {
        Ok(error) => *error,
        Err(error) => storage_error(error),
    }
}

#[derive(Debug)]
struct CommitLedger {
    expected: WorkRevision,
    change: LedgerChange,
}

#[async_trait]
impl SessionChange for CommitLedger {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn Any + Send>, BoxError> {
        let mut ledger = tx.doc(&ledger_target()).await?;
        let initializing = ledger.value().is_empty();
        let mut snapshot = if initializing {
            LedgerSnapshot::default()
        } else {
            LedgerSnapshot::decode(ledger.value().clone())?
        };
        let receipt = snapshot.apply(self.expected, &self.change)?;
        if initializing {
            let mut legacy = tx.doc(&legacy_target()).await?;
            if !legacy_absent(legacy.value()) {
                return Err(Box::new(CommitError::InvalidTransition(
                    "legacy work ledger requires explicit adoption".into(),
                )));
            }
            *legacy.value_mut() = legacy_cutover_marker();
        }
        *ledger.value_mut() = encode_doc(&snapshot)?;
        Ok(Box::new(receipt))
    }
}

pub(super) fn encode_doc(value: &impl Serialize) -> Result<JsonObject, CommitError> {
    let value = serde_json::to_value(value).map_err(storage_error)?;
    let Value::Object(object) = value else {
        return Err(CommitError::Storage(
            "ledger document must be an object".into(),
        ));
    };
    Ok(object.into_iter().collect())
}

pub(super) fn storage_error(error: impl ToString) -> CommitError {
    CommitError::Storage(error.to_string())
}
