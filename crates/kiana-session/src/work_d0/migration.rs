//! v2 Work 账本的只读预演、显式切换和隔离回退。

mod backup;

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use kiana_core::storage::jsonl::{JsonlStorageOptions, open_node_jsonl_storage};
use kiana_core::storage::session::create_session;
use kiana_core::storage::{
    BoxError, DocDefinition, DocTarget, DocToken, DocumentSemantics, JsonObject, SessionChange, Tx,
    define_doc,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use backup::{
    backup_manifest, join_error, read_backup, read_backup_json, sync_directory, write_backup_at,
};

use crate::acceptance::AcceptanceStatus;
use crate::subagent::work::{RunId, WORK_PROTOCOL_VERSION, WorkTerminal};
use crate::subagent::work_store::SUPPORTED_WORK_RECORD_VERSIONS;

use super::ledger::{
    DurableWorkLedgerV3, JournalEntry, LedgerEvent, LedgerSnapshot, RunTerminalOutcome,
    RunTerminalProjection, WORK_LEDGER_V3_SCHEMA_VERSION, WorkLedgerV3, WorkLifecycleV3, block_on,
    encode_doc, ledger_target, legacy_absent, legacy_cutover_marker, legacy_target,
};
use super::types::{
    CommitError, ConversationId, Digest, JournalSeq, WorkRevision, WorkUid, canonical_json_string,
};

const V2_SCHEMA_VERSION: u32 = 2;
const MANIFEST_FILE: &str = "work-ledger-backup.json";
const MAIN_FILE: &str = "main.jsonl";

static PROJECTION_DOC: LazyLock<DocToken> = LazyLock::new(|| {
    define_doc(DocDefinition::new(
        "kiana.work_ledger_v3_projection",
        1,
        DocumentSemantics::SESSION,
    ))
});

fn projection_target() -> DocTarget {
    DocTarget::session(&PROJECTION_DOC)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationCrashPoint {
    C1BeforeCommitAfterFreeze,
    C2BuildingAtomicBatchBeforeCommit,
    C3AfterStorageCommitBeforeAck,
    C4AfterCommitBeforeProjectionReplay,
}

#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    #[error("unsupported work ledger schema version {0}")]
    UnsupportedSchema(u32),
    #[error("legacy work ledger was not found")]
    MissingSource,
    #[error("legacy work ledger failed migration validation: {0:?}")]
    Rejected(Vec<MigrationRejection>),
    #[error("legacy work ledger revision changed after the migration input was frozen")]
    SourceRevisionConflict,
    #[error("migration identity or source fingerprint does not match the existing adoption")]
    AdoptionConflict,
    #[error("invalid migration ID")]
    InvalidMigrationId,
    #[error("migration backup mismatch: {0}")]
    BackupMismatch(String),
    #[error("migration interrupted at {0:?}")]
    Interrupted(MigrationCrashPoint),
    #[error(transparent)]
    Ledger(#[from] CommitError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LegacyEvidenceGap {
    NoIndependentVerdictBinding,
    MissingLegacyAcceptanceReport,
    UnverifiedLegacyAcceptance,
    MissingRawEvidence,
    ReadOnlyLegacyReference,
    ActiveRunNeedsReconciliation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectionReason {
    DuplicateId,
    UnsupportedSchema,
    CorruptHeader,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationRejection {
    pub reason: RejectionReason,
    pub record_key: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationIdentity {
    pub work_uid: WorkUid,
    pub legacy_work_id: String,
    pub owner: ConversationId,
    pub conversation_id: ConversationId,
    pub detached: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkConversion {
    pub work_uid: WorkUid,
    pub legacy_lifecycle: WorkLifecycleV3,
    pub legacy_evidence_gaps: Vec<LegacyEvidenceGap>,
    pub state: WorkLedgerV3,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationSourceReport {
    pub source: String,
    pub source_version: Option<u32>,
    pub source_fingerprint: Digest,
    pub identities: Vec<MigrationIdentity>,
    pub conversion_plan: Vec<WorkConversion>,
    pub keys_to_add: Vec<String>,
    pub rejections: Vec<MigrationRejection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationDryRunReport {
    pub sources: Vec<MigrationSourceReport>,
}

impl MigrationDryRunReport {
    pub fn canonical_json(&self) -> Result<String, MigrationError> {
        canonical(self)
    }
}

/// 预演支持单槽位、槽位根目录以及导出的 v2 JSON 文档。JSONL 恢复仅在临时副本运行。
pub fn dry_run_v2_to_v3(storage_dir: &Path) -> Result<MigrationDryRunReport, MigrationError> {
    if tokio::runtime::Handle::try_current().is_ok() {
        // 预演使用独立临时目录，且不依赖宿主运行时上的任何任务。
        return std::thread::scope(|scope| {
            scope
                .spawn(|| block_on(scan_sources(storage_dir))?)
                .join()
                .map_err(|_| io::Error::other("migration dry-run worker panicked"))?
        });
    }
    block_on(scan_sources(storage_dir))?
}

async fn scan_sources(storage_dir: &Path) -> Result<MigrationDryRunReport, MigrationError> {
    // canonicalize/is_file 与目录枚举都是同步磁盘操作，放进阻塞线程池，避免卡住主线程。
    let probe_dir = storage_dir.to_path_buf();
    let (source_root, is_file, has_main) =
        tokio::task::spawn_blocking(move || -> Result<(PathBuf, bool, bool), MigrationError> {
            let source_root = probe_dir.canonicalize()?;
            let is_file = probe_dir.is_file();
            let has_main = !is_file && probe_dir.join(MAIN_FILE).is_file();
            Ok((source_root, is_file, has_main))
        })
        .await
        .map_err(join_error)??;
    let mut sources = Vec::new();
    if is_file {
        sources.push(scan_export(storage_dir, file_name(storage_dir)?).await?);
    } else if has_main {
        if let Some(report) = scan_native(storage_dir, &source_root, ".".into()).await? {
            sources.push(report);
        }
    } else {
        let list_dir = storage_dir.to_path_buf();
        let entries = tokio::task::spawn_blocking(
            move || -> Result<Vec<(PathBuf, bool, bool)>, MigrationError> {
                let mut entries = fs::read_dir(&list_dir)?.collect::<Result<Vec<_>, _>>()?;
                entries.sort_by_key(|entry| entry.file_name());
                let mut listed = Vec::with_capacity(entries.len());
                for entry in entries {
                    let path = entry.path();
                    let kind = entry.file_type()?;
                    let is_dir_with_main = kind.is_dir() && path.join(MAIN_FILE).is_file();
                    let is_json_export = kind.is_file()
                        && path
                            .extension()
                            .is_some_and(|extension| extension == "json")
                        && path.file_name().is_some_and(|name| name != MANIFEST_FILE);
                    listed.push((path, is_dir_with_main, is_json_export));
                }
                Ok(listed)
            },
        )
        .await
        .map_err(join_error)??;
        for (path, is_dir_with_main, is_json_export) in entries {
            if is_dir_with_main {
                if let Some(report) = scan_native(&path, &source_root, file_name(&path)?).await? {
                    sources.push(report);
                }
            } else if is_json_export {
                sources.push(scan_export(&path, file_name(&path)?).await?);
            }
        }
    }
    Ok(MigrationDryRunReport { sources })
}

fn file_name(path: &Path) -> io::Result<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("migration source name is not valid UTF-8"))
}

async fn scan_export(path: &Path, name: String) -> Result<MigrationSourceReport, MigrationError> {
    // 导出的 v2 JSON 可能很大，整份读取放进阻塞线程池。
    let read_path = path.to_path_buf();
    let bytes = tokio::task::spawn_blocking(move || fs::read(&read_path))
        .await
        .map_err(join_error)??;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(value) => Ok(plan(name, &canonical_json_string(&value), &value)),
        Err(error) => {
            let mut report = empty_report(name, &bytes);
            reject(
                &mut report,
                RejectionReason::CorruptHeader,
                None,
                error.to_string(),
            );
            Ok(report)
        }
    }
}

async fn scan_native(
    path: &Path,
    source_root: &Path,
    name: String,
) -> Result<Option<MigrationSourceReport>, MigrationError> {
    // 建临时目录、复制 main 与 sidecar、枚举源目录都是同步磁盘操作，整体放进阻塞线程池。
    let source_path = path.to_path_buf();
    let source_root = source_root.to_path_buf();
    let temp = tokio::task::spawn_blocking(move || -> Result<tempfile::TempDir, MigrationError> {
        let temp_root = std::env::temp_dir().canonicalize()?;
        if temp_root.starts_with(&source_root) {
            return Err(
                io::Error::other("temporary directory is inside the migration source").into(),
            );
        }
        let temp = tempfile::tempdir_in(temp_root)?;
        // main 在最后一次提交确认后才引用 sidecar，先冻结 main 可忽略随后追加的尾部。
        fs::copy(source_path.join(MAIN_FILE), temp.path().join(MAIN_FILE))?;
        for entry in fs::read_dir(&source_path)? {
            let entry = entry?;
            let entry_name = entry.file_name();
            let is_sidecar = entry_name.to_str().is_some_and(|entry_name| {
                entry_name.ends_with(".jsonl")
                    && (entry_name.starts_with("doc-") || entry_name.starts_with("task-"))
            });
            if is_sidecar && entry.file_type()?.is_file() {
                fs::copy(entry.path(), temp.path().join(entry_name))?;
            }
        }
        Ok(temp)
    })
    .await
    .map_err(join_error)??;
    let storage = open_node_jsonl_storage(
        temp.path()
            .to_str()
            .ok_or_else(|| io::Error::other("temporary path is not UTF-8"))?,
        JsonlStorageOptions { fsync: true },
    )
    .await
    .map_err(storage_failure)?;
    let session = create_session(Arc::new(storage));
    let source = session
        .snapshot(&legacy_target())
        .await
        .map_err(storage_failure)?;
    Ok(source.map(|source| {
        let value = Value::from_iter(source);
        plan(name, &canonical_json_string(&value), &value)
    }))
}

fn empty_report(source: String, bytes: &[u8]) -> MigrationSourceReport {
    MigrationSourceReport {
        source,
        source_version: None,
        source_fingerprint: Digest::from_bytes(bytes),
        identities: Vec::new(),
        conversion_plan: Vec::new(),
        keys_to_add: Vec::new(),
        rejections: Vec::new(),
    }
}

fn reject(
    report: &mut MigrationSourceReport,
    reason: RejectionReason,
    record_key: Option<&str>,
    detail: impl Into<String>,
) {
    report.rejections.push(MigrationRejection {
        reason,
        record_key: record_key.map(str::to_owned),
        detail: detail.into(),
    });
}

fn plan(source: String, bytes: &str, value: &Value) -> MigrationSourceReport {
    let mut report = empty_report(source, bytes.as_bytes());
    report.source_version = value
        .get("version")
        .and_then(Value::as_u64)
        .and_then(|version| u32::try_from(version).ok());
    match report.source_version {
        Some(V2_SCHEMA_VERSION) => {}
        Some(version) => {
            reject(
                &mut report,
                RejectionReason::UnsupportedSchema,
                None,
                format!("unsupported work ledger schema version {version}"),
            );
            return report;
        }
        None => {
            reject(
                &mut report,
                RejectionReason::CorruptHeader,
                None,
                "invalid or missing v2 schema version",
            );
            return report;
        }
    }
    let Some(works) = value.get("works").and_then(Value::as_object) else {
        reject(
            &mut report,
            RejectionReason::CorruptHeader,
            None,
            "missing v2 works object",
        );
        return report;
    };
    if !value.get("records").is_some_and(Value::is_object) {
        reject(
            &mut report,
            RejectionReason::CorruptHeader,
            None,
            "missing v2 records object",
        );
    }
    let sorted: BTreeMap<_, _> = works.iter().collect();
    let mut seen_uids = BTreeSet::new();
    let mut seen_ids = BTreeSet::new();
    for (key, raw) in sorted {
        let Some(work_uid) = raw
            .get("workUid")
            .and_then(Value::as_str)
            .filter(|uid| !uid.trim().is_empty())
        else {
            reject(
                &mut report,
                RejectionReason::CorruptHeader,
                Some(key),
                "invalid or missing work UID",
            );
            continue;
        };
        let legacy_id = raw.get("workId").and_then(legacy_id);
        let duplicate_uid = !seen_uids.insert(work_uid);
        let duplicate_id = legacy_id.is_some_and(|id| !seen_ids.insert(id));
        if duplicate_uid || duplicate_id {
            reject(
                &mut report,
                RejectionReason::DuplicateId,
                Some(key),
                format!("duplicate work identity {work_uid} (legacy ID {legacy_id:?})"),
            );
            continue;
        }
        match convert(key, raw) {
            Ok((identity, conversion)) => {
                report.identities.push(identity);
                report.conversion_plan.push(conversion);
            }
            Err(error) => reject(
                &mut report,
                RejectionReason::CorruptHeader,
                Some(key),
                error,
            ),
        }
    }
    report
        .identities
        .sort_by(|left, right| left.work_uid.cmp(&right.work_uid));
    report
        .conversion_plan
        .sort_by(|left, right| left.work_uid.cmp(&right.work_uid));
    if report.rejections.is_empty() {
        report.keys_to_add = [
            "schemaVersion",
            "works",
            "journal",
            "adoption",
            "legacyArchive",
            "projection.cursor",
            "projection.replayCount",
        ]
        .map(str::to_owned)
        .to_vec();
    }
    report
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct V2Header {
    work_uid: WorkUid,
    work_id: Value,
    conversation_id: ConversationId,
    owner_conversation_id: ConversationId,
    state: WorkLifecycleV3,
    #[serde(default)]
    reference_only: bool,
    #[serde(default)]
    detached: bool,
    active_run_id: Option<RunId>,
    forked_from: Option<String>,
    #[serde(default)]
    runs: BTreeMap<String, V2Run>,
    objective: String,
    #[serde(default)]
    control: super::control::WorkControl,
    default_profile: String,
    #[serde(rename = "createdAtMs")]
    _created_at_ms: u64,
    #[serde(rename = "updatedAtMs")]
    _updated_at_ms: u64,
    #[serde(rename = "createdBy")]
    _created_by: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct V2Run {
    version: u32,
    protocol: u32,
    work_id: Value,
    run_id: RunId,
    parent_session_id: String,
    state: V2RunState,
    request: V2RunRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct V2RunRequest {
    work_id: Value,
    run_id: RunId,
    protocol: u32,
}

#[derive(Deserialize)]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum V2RunState {
    Running,
    Terminal {
        result: Box<V2Result>,
        #[serde(alias = "terminal_seq")]
        terminal_seq: Value,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct V2Result {
    work_id: Value,
    run_id: Option<RunId>,
    protocol: u32,
    terminal: WorkTerminal,
    finished_at_ms: Value,
    acceptance: Option<V2Acceptance>,
    #[serde(default)]
    evidence: Vec<Value>,
}

#[derive(Deserialize)]
struct V2Acceptance {
    report: V2AcceptanceReport,
}

#[derive(Deserialize)]
struct V2AcceptanceReport {
    status: AcceptanceStatus,
}

fn legacy_id(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

fn legacy_u64(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn convert(key: &str, raw: &Value) -> Result<(MigrationIdentity, WorkConversion), String> {
    let mut header: V2Header =
        serde_json::from_value(raw.clone()).map_err(|error| error.to_string())?;
    let work_id = legacy_id(&header.work_id)
        .filter(|id| *id > 0 && id.to_string() == key)
        .ok_or("workId does not match its v2 record key")?;
    if header.owner_conversation_id.0.trim().is_empty()
        || header.conversation_id.0.trim().is_empty()
        || header.objective.trim().is_empty()
        || header.default_profile.trim().is_empty()
    {
        return Err("v2 header has an empty owner, conversation, objective, or profile".into());
    }
    let mut running = None;
    let mut latest = None;
    for (run_key, run) in &header.runs {
        let request_work_id = legacy_id(&run.request.work_id).filter(|id| *id > 0);
        // v2 fork 会重绑历史记录的外层 WorkId，信封仍保留原始 WorkId。
        let inherited = matches!(run.state, V2RunState::Terminal { .. })
            && header
                .forked_from
                .as_ref()
                .is_some_and(|uid| !uid.trim().is_empty());
        if !SUPPORTED_WORK_RECORD_VERSIONS.contains(&run.version)
            || run.protocol != WORK_PROTOCOL_VERSION
            || run.request.protocol != run.protocol
            || run_key.trim().is_empty()
            || run.run_id.0 != *run_key
            || run.request.run_id != run.run_id
            || run.parent_session_id.trim().is_empty()
            || legacy_id(&run.work_id) != Some(work_id)
            || request_work_id.is_none_or(|id| id != work_id && !inherited)
        {
            return Err(format!("corrupt v2 Run identity or schema for {run_key}"));
        }
        match &run.state {
            V2RunState::Running => {
                if running.replace(&run.run_id).is_some() {
                    return Err("multiple active v2 Runs".into());
                }
            }
            V2RunState::Terminal {
                result,
                terminal_seq,
            } => {
                let finished =
                    legacy_u64(&result.finished_at_ms).ok_or("invalid legacy Run finish time")?;
                if legacy_u64(terminal_seq).is_none_or(|seq| seq == 0)
                    || legacy_id(&result.work_id) != request_work_id
                    || result.protocol != run.protocol
                    || result.run_id.as_ref().is_some_and(|id| id != &run.run_id)
                {
                    return Err(format!("corrupt v2 terminal Run {run_key}"));
                }
                if latest.is_none_or(|(previous, _, _)| finished >= previous) {
                    latest = Some((finished, &run.run_id, result));
                }
            }
        }
    }
    let manual_reconciliation = header.state == WorkLifecycleV3::NeedsManualReconciliation;
    if running != header.active_run_id.as_ref()
        || (header.state.requires_active_run() && running.is_none())
        || (running.is_some() && !header.state.requires_active_run() && !manual_reconciliation)
    {
        return Err("v2 active Run pointer does not match its lifecycle and history".into());
    }
    let detached = header.detached
        || header.reference_only
        || header.conversation_id != header.owner_conversation_id;
    let identity = MigrationIdentity {
        work_uid: header.work_uid.clone(),
        legacy_work_id: key.to_owned(),
        owner: header.owner_conversation_id.clone(),
        conversation_id: header.conversation_id.clone(),
        detached,
    };
    let mut gaps = vec![LegacyEvidenceGap::NoIndependentVerdictBinding];
    if detached {
        gaps.push(LegacyEvidenceGap::ReadOnlyLegacyReference);
    }
    let terminal = latest.map(|(_, run_id, result)| {
        match result
            .acceptance
            .as_ref()
            .map(|acceptance| acceptance.report.status)
        {
            None => gaps.push(LegacyEvidenceGap::MissingLegacyAcceptanceReport),
            Some(AcceptanceStatus::Unverified) => {
                gaps.push(LegacyEvidenceGap::UnverifiedLegacyAcceptance)
            }
            Some(AcceptanceStatus::Passed | AcceptanceStatus::Failed) => {}
        }
        if result.evidence.is_empty()
            || result.evidence.iter().any(|entry| {
                entry
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                    || entry.get("arguments").is_none()
                    || entry.get("output").is_none()
            })
        {
            gaps.push(LegacyEvidenceGap::MissingRawEvidence);
        }
        RunTerminalProjection {
            run_id: run_id.clone(),
            outcome: terminal_outcome(&result.terminal),
        }
    });
    let mut lifecycle = header.state;
    // v2 的 Accepted 未绑定 v3 候选、意图修订和独立证据，保留事实并回到待验证。
    if lifecycle == WorkLifecycleV3::Accepted {
        lifecycle = WorkLifecycleV3::Submitted;
    }
    // 只读引用和待对账的历史活动 Run 只保留在归档中。
    let mut active_run = header.active_run_id.take();
    if (detached || manual_reconciliation) && active_run.take().is_some() {
        lifecycle = WorkLifecycleV3::NeedsManualReconciliation;
        gaps.push(LegacyEvidenceGap::ActiveRunNeedsReconciliation);
    }
    let conversion = WorkConversion {
        work_uid: header.work_uid.clone(),
        legacy_lifecycle: header.state,
        legacy_evidence_gaps: gaps,
        state: adopted_state(header, detached, lifecycle, active_run, terminal),
    };
    Ok((identity, conversion))
}

fn adopted_state(
    header: V2Header,
    detached: bool,
    lifecycle: WorkLifecycleV3,
    active_run: Option<RunId>,
    terminal: Option<RunTerminalProjection>,
) -> WorkLedgerV3 {
    WorkLedgerV3 {
        work_uid: header.work_uid,
        owner: header.owner_conversation_id,
        detached,
        revision: WorkRevision(1),
        lifecycle,
        active_run,
        run_terminal: terminal,
        journal_cursor: JournalSeq(1),
        control: header.control,
    }
}

pub(crate) fn terminal_outcome(terminal: &WorkTerminal) -> RunTerminalOutcome {
    match terminal {
        WorkTerminal::Success { .. } => RunTerminalOutcome::Success,
        WorkTerminal::Failed { .. } => RunTerminalOutcome::Failed,
        WorkTerminal::Suspended { .. } => RunTerminalOutcome::Suspended,
        WorkTerminal::Cancelled { .. } => RunTerminalOutcome::Cancelled,
        WorkTerminal::TimedOut { .. } => RunTerminalOutcome::TimedOut,
        WorkTerminal::Skipped { .. } => RunTerminalOutcome::Skipped,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoptionReceipt {
    pub migration_id: String,
    pub source_fingerprint: Digest,
    pub source_version: u32,
    pub schema_version: u32,
    pub migrated_works: usize,
    pub journal_seq: JournalSeq,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationProjection {
    pub cursor: JournalSeq,
    pub replay_count: usize,
}

type CrashHook<'a> = dyn Fn(MigrationCrashPoint) -> bool + Send + Sync + 'a;

/// 从已提交快照冻结输入。事务用完整旧文档的 SHA-256 作为 v2 内容修订执行 CAS。
pub async fn adopt_v2_to_v3(
    store: &DurableWorkLedgerV3,
    backup_dir: &Path,
    migration_id: &str,
    crash_hook: impl Fn(MigrationCrashPoint) -> bool + Send + Sync,
) -> Result<AdoptionReceipt, MigrationError> {
    if migration_id.trim().is_empty() {
        return Err(MigrationError::InvalidMigrationId);
    }
    if let Some(snapshot) = store.snapshot().await? {
        return resume(store, backup_dir, migration_id, snapshot).await;
    }

    let source = store
        .read_doc(&legacy_target())
        .await?
        .ok_or(MigrationError::MissingSource)?;
    // 快照之间可能恰好完成切换；同一身份按已提交收据恢复。
    if source == legacy_cutover_marker()
        && let Some(snapshot) = store.snapshot().await?
    {
        return resume(store, backup_dir, migration_id, snapshot).await;
    }
    let wire = Value::from_iter(source);
    let archive = canonical_json_string(&wire);
    let report = plan(store.slot().to_owned(), &archive, &wire);
    check_plan(&report)?;
    let receipt = AdoptionReceipt {
        migration_id: migration_id.to_owned(),
        source_fingerprint: report.source_fingerprint,
        source_version: V2_SCHEMA_VERSION,
        schema_version: WORK_LEDGER_V3_SCHEMA_VERSION,
        migrated_works: report.conversion_plan.len(),
        journal_seq: JournalSeq(1),
    };
    // 写备份文件、校验与目录 fsync 都是同步磁盘操作，参数搬进阻塞线程池。
    let backup_slot = store.slot().to_owned();
    let backup_storage_path = store.storage_path();
    let backup_dir_owned = backup_dir.to_path_buf();
    let backup_receipt = receipt.clone();
    let backup_archive = archive.clone();
    tokio::task::spawn_blocking(move || {
        write_backup_at(
            &backup_slot,
            backup_storage_path.as_deref(),
            &backup_dir_owned,
            &backup_receipt,
            &backup_archive,
        )
    })
    .await
    .map_err(join_error)??;
    crash(&crash_hook, MigrationCrashPoint::C1BeforeCommitAfterFreeze)?;
    let states = report
        .conversion_plan
        .into_iter()
        .map(|conversion| conversion.state)
        .collect();
    let committed = store
        .transact(&Adopt {
            receipt: &receipt,
            archive: &archive,
            states,
            hook: &crash_hook,
        })
        .await
        .map_err(migration_rejection)?;
    if committed {
        crash(
            &crash_hook,
            MigrationCrashPoint::C3AfterStorageCommitBeforeAck,
        )?;
        crash(
            &crash_hook,
            MigrationCrashPoint::C4AfterCommitBeforeProjectionReplay,
        )?;
    }
    replay_migration_projection(store).await?;
    Ok(receipt)
}

fn check_plan(report: &MigrationSourceReport) -> Result<(), MigrationError> {
    if let Some(version) = report.source_version
        && version != V2_SCHEMA_VERSION
    {
        return Err(MigrationError::UnsupportedSchema(version));
    }
    if !report.rejections.is_empty() {
        return Err(MigrationError::Rejected(report.rejections.clone()));
    }
    Ok(())
}

async fn resume(
    store: &DurableWorkLedgerV3,
    backup_dir: &Path,
    migration_id: &str,
    snapshot: LedgerSnapshot,
) -> Result<AdoptionReceipt, MigrationError> {
    let receipt = snapshot
        .adoption
        .filter(|receipt| receipt.migration_id == migration_id)
        .ok_or(MigrationError::AdoptionConflict)?;
    // 读取并校验备份文件（含 SHA-256）放进阻塞线程池。
    let backup_dir_owned = backup_dir.to_path_buf();
    let (manifest, _) = tokio::task::spawn_blocking(move || read_backup(&backup_dir_owned))
        .await
        .map_err(join_error)??;
    if manifest != backup_manifest(store, &receipt) {
        return Err(MigrationError::AdoptionConflict);
    }
    replay_migration_projection(store).await?;
    Ok(receipt)
}

struct Adopt<'a> {
    receipt: &'a AdoptionReceipt,
    archive: &'a str,
    states: Vec<WorkLedgerV3>,
    hook: &'a CrashHook<'a>,
}

#[async_trait]
impl SessionChange for Adopt<'_> {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn Any + Send>, BoxError> {
        let mut ledger = tx.doc(&ledger_target()).await?;
        if !ledger.value().is_empty() {
            let existing = LedgerSnapshot::decode(ledger.value().clone())?;
            if existing.adoption.as_ref() == Some(self.receipt) {
                return Ok(Box::new(false));
            }
            return Err(MigrationError::AdoptionConflict.into());
        }
        let mut legacy = tx.doc(&legacy_target()).await?;
        if canonical_json_string(&Value::from_iter(legacy.value().clone())) != self.archive {
            return Err(MigrationError::SourceRevisionConflict.into());
        }
        let entry = JournalEntry {
            journal_seq: self.receipt.journal_seq,
            event: LedgerEvent::AdoptV2 {
                migration_id: self.receipt.migration_id.clone(),
                source_fingerprint: self.receipt.source_fingerprint.clone(),
            },
            states: self.states.clone(),
        };
        let snapshot = LedgerSnapshot {
            works: self
                .states
                .iter()
                .map(|state| (state.work_uid.clone(), state.clone()))
                .collect(),
            journal: vec![entry],
            adoption: Some(self.receipt.clone()),
            legacy_archive: Some(self.archive.to_owned()),
            ..LedgerSnapshot::default()
        };
        *ledger.value_mut() = encode_doc(&snapshot)?;
        *legacy.value_mut() = legacy_cutover_marker();
        crash(
            self.hook,
            MigrationCrashPoint::C2BuildingAtomicBatchBeforeCommit,
        )?;
        Ok(Box::new(true))
    }
}

fn crash(hook: &CrashHook<'_>, point: MigrationCrashPoint) -> Result<(), MigrationError> {
    if hook(point) {
        return Err(MigrationError::Interrupted(point));
    }
    Ok(())
}

fn migration_rejection(error: BoxError) -> MigrationError {
    match error.downcast::<MigrationError>() {
        Ok(error) => *error,
        Err(error) => match error.downcast::<CommitError>() {
            Ok(error) => (*error).into(),
            Err(error) => storage_failure(error),
        },
    }
}

fn storage_failure(error: impl ToString) -> MigrationError {
    CommitError::Storage(error.to_string()).into()
}

fn canonical(value: &impl Serialize) -> Result<String, MigrationError> {
    let value = serde_json::to_value(value).map_err(storage_failure)?;
    Ok(canonical_json_string(&value))
}

/// 从已提交的迁移事件补齐独立投影。游标与计数原子更新，重复恢复为空操作。
pub async fn replay_migration_projection(
    store: &DurableWorkLedgerV3,
) -> Result<MigrationProjection, MigrationError> {
    if store
        .snapshot()
        .await?
        .and_then(|snapshot| snapshot.adoption)
        .is_none()
    {
        return Ok(MigrationProjection::default());
    }
    store
        .transact(&ReplayMigration)
        .await
        .map_err(migration_rejection)
}

pub async fn migration_projection(
    store: &DurableWorkLedgerV3,
) -> Result<MigrationProjection, MigrationError> {
    match store.read_doc(&projection_target()).await? {
        Some(value) => serde_json::from_value(Value::from_iter(value)).map_err(storage_failure),
        None => Ok(MigrationProjection::default()),
    }
}

struct ReplayMigration;

#[async_trait]
impl SessionChange for ReplayMigration {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn Any + Send>, BoxError> {
        let ledger = tx.doc(&ledger_target()).await?;
        let snapshot = LedgerSnapshot::decode(ledger.value().clone())?;
        let receipt = snapshot.adoption.ok_or(MigrationError::AdoptionConflict)?;
        let mut draft = tx.doc(&projection_target()).await?;
        let expected = MigrationProjection {
            cursor: receipt.journal_seq,
            replay_count: 1,
        };
        if draft.value().is_empty() {
            *draft.value_mut() = encode_doc(&expected)?;
        } else {
            let current: MigrationProjection =
                serde_json::from_value(Value::from_iter(draft.value().clone()))?;
            if current != expected {
                return Err(MigrationError::AdoptionConflict.into());
            }
        }
        Ok(Box::new(expected))
    }
}

/// 读取已封存的规范 v2 文档。
pub async fn archived_v2_document(
    store: &DurableWorkLedgerV3,
) -> Result<Option<String>, MigrationError> {
    Ok(store
        .snapshot()
        .await?
        .and_then(|snapshot| snapshot.legacy_archive))
}

/// 回退只在新的根目录下恢复原槽位。先在隔离临时目录中完成 durable 提交，再发布槽位。
pub async fn rollback_from_backup(
    backup_dir: &Path,
    target_dir: &Path,
) -> Result<(), MigrationError> {
    // 读取并校验备份文件（含 SHA-256）放进阻塞线程池。
    let backup_dir_owned = backup_dir.to_path_buf();
    let (manifest, bytes) = tokio::task::spawn_blocking(move || read_backup(&backup_dir_owned))
        .await
        .map_err(join_error)??;
    let source: JsonObject = read_backup_json(&bytes)?;
    let wire = Value::from_iter(source.clone());
    let text = std::str::from_utf8(&bytes).map_err(storage_failure)?;
    check_plan(&plan(manifest.slot.clone(), text, &wire))?;
    let parent = target_dir
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // 建隔离临时目录也是磁盘写入，放进阻塞线程池。
    let stage_parent = parent.to_path_buf();
    let stage = tokio::task::spawn_blocking(move || tempfile::tempdir_in(stage_parent))
        .await
        .map_err(join_error)??;
    let store = DurableWorkLedgerV3::new(stage.path(), manifest.slot);
    store
        .transact::<()>(&RestoreV2(&source))
        .await
        .map_err(migration_rejection)?;
    if store.read_doc(&legacy_target()).await?.as_ref() != Some(&source) {
        return Err(MigrationError::BackupMismatch(
            "restored v2 bytes differ".into(),
        ));
    }
    let slot = store.storage_path().expect("durable rollback slot");
    let target_slot = target_dir.join(slot.file_name().expect("durable slot name"));
    drop(store);
    // 发布槽位：fsync 临时槽位、建目标目录、rename、失败清理、再 fsync 目录，整体放进
    // 阻塞线程池；失败清理不能被调用方取消打断（这里不接取消）。
    let target_dir_owned = target_dir.to_path_buf();
    let parent_owned = parent.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<(), MigrationError> {
        sync_directory(&slot)?;
        fs::create_dir(&target_dir_owned)?;
        if let Err(error) = fs::rename(&slot, &target_slot) {
            let _ = fs::remove_dir(&target_dir_owned);
            return Err(error.into());
        }
        sync_directory(&target_dir_owned)?;
        sync_directory(&parent_owned)?;
        Ok(())
    })
    .await
    .map_err(join_error)??;
    Ok(())
}

/// 在内存 Session 中载入 v2 导出，供故障点和事务一致性验证使用。
pub async fn in_process_v2(
    slot: impl Into<String>,
    source: &str,
) -> Result<DurableWorkLedgerV3, MigrationError> {
    let store = DurableWorkLedgerV3::in_process(slot);
    let document: JsonObject = serde_json::from_str(source).map_err(storage_failure)?;
    store
        .transact::<()>(&RestoreV2(&document))
        .await
        .map_err(migration_rejection)?;
    Ok(store)
}

struct RestoreV2<'a>(&'a JsonObject);

#[async_trait]
impl SessionChange for RestoreV2<'_> {
    async fn run(&self, tx: &dyn Tx) -> Result<Box<dyn Any + Send>, BoxError> {
        let mut draft = tx.doc(&legacy_target()).await?;
        if !legacy_absent(&draft.value()) {
            return Err(MigrationError::AdoptionConflict.into());
        }
        *draft.value_mut() = self.0.clone();
        Ok(Box::new(()))
    }
}
