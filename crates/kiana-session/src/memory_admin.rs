//! 持久记忆管理及 TUI、CLI 共用的文本输出。
mod display;
mod overview;
pub use overview::{format_overview, summary_attachment_note};
mod recall_state;
pub use recall_state::{RecallAction, RecallState};
pub mod literal_search;
mod topics;

pub use display::{format_audit, format_list, format_rebuild, format_show, format_status};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use topics::{parse_topic, read_topic, read_topics};

pub use kiana_memory::{AuditRecord, MemoryScope};
use kiana_memory::{
    ExtractionOutcome, ExtractionStatus, IndexParseError, MemoryEntry, MemoryError, MemoryService,
    MemoryStore, ScopePaths, WriteSource, is_valid_id, now_millis, parse_index, read_audit,
};

use crate::memory_config::{MemoryResolution, MemoryWritePolicy};
use crate::memory_wiring::SessionMemory;

const SCOPES: [MemoryScope; 2] = [MemoryScope::Project, MemoryScope::User];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractionSummaryView {
    pub status: String,
    pub entries_written: usize,
    pub unmerged_updates: usize,
    pub watermark_ms: u64,
    pub errors: Vec<String>,
}

impl From<ExtractionOutcome> for ExtractionSummaryView {
    fn from(outcome: ExtractionOutcome) -> Self {
        let status = match outcome.status {
            ExtractionStatus::Extracted => "extracted",
            ExtractionStatus::NoSessions => "no_sessions",
            ExtractionStatus::SkippedDisabled => "skipped_disabled",
            ExtractionStatus::SkippedLeaseBusy => "skipped_lease_busy",
            ExtractionStatus::SkippedBudget => "skipped_budget",
            ExtractionStatus::SkippedRetry => "skipped_retry",
            ExtractionStatus::Failed => "failed",
        };
        Self {
            status: status.into(),
            entries_written: outcome.entries_written,
            unmerged_updates: outcome.unmerged_updates,
            watermark_ms: outcome.watermark_ms,
            errors: outcome.errors,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryScopeStatus {
    pub scope: MemoryScope,
    pub root: PathBuf,
    pub exists: bool,
    pub revision: Option<u64>,
    pub entries: usize,
    pub summary_bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryStatus {
    pub enabled: bool,
    pub auto_extract: bool,
    pub writes: MemoryWritePolicy,
    pub scopes: Vec<MemoryScopeStatus>,
    pub diagnostics: Vec<String>,
    pub last_extraction: Option<ExtractionSummaryView>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryEntrySummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub mtype: String,
    pub path: PathBuf,
    pub recall: RecallState,
    /// 正文的 UTF-8 字节数。
    pub bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryScopeList {
    pub scope: MemoryScope,
    pub root: PathBuf,
    pub exists: bool,
    pub revision: Option<u64>,
    pub entries: Vec<MemoryEntrySummary>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryEntryView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub mtype: String,
    pub revision: u64,
    pub body: String,
    pub path: PathBuf,
    pub recall: RecallState,
    pub preference_scope: Option<kiana_memory::entry::PreferenceScope>,
    /// 正文的 UTF-8 字节数。
    pub bytes: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryAuditView {
    pub scope: MemoryScope,
    pub total: usize,
    pub records: Vec<AuditRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryRebuildView {
    pub scope: MemoryScope,
    pub changed: bool,
    pub revision: u64,
    pub entries: usize,
    pub backup: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryReplaceOutcome {
    pub scope: MemoryScope,
    pub id: String,
    /// 替换后的条目 revision。
    pub revision: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum MemoryAdminError {
    Absent {
        scope: MemoryScope,
        root: PathBuf,
    },
    NotFound {
        scope: MemoryScope,
        id: String,
    },
    InvalidId(String),
    IdChanged {
        old: String,
        new: String,
    },
    InvalidFormat {
        reason: String,
        saved_path: Option<PathBuf>,
    },
    LockTimeout(String),
    UnsupportedVersion {
        path: PathBuf,
        version: u32,
    },
    Corrupt {
        path: PathBuf,
        backup: Option<PathBuf>,
    },
    PinnedEntryChanged,
    EditorFailed(String),
    Io(String),
}

impl fmt::Display for MemoryAdminError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Absent { scope, root } => write!(
                f,
                "{} memory is not initialized ({}).",
                scope_label(*scope),
                root.display()
            ),
            Self::NotFound { scope, id } => write!(
                f,
                "Memory entry not found: {id} ({} scope). Try \"/memory list\".",
                scope.as_str()
            ),
            Self::InvalidId(id) => write!(f, "Invalid memory entry id: {id}."),
            Self::IdChanged { old, new } => {
                write!(
                    f,
                    "Memory entry id cannot be changed (was {old}, got {new})."
                )
            }
            Self::InvalidFormat { reason, saved_path } => {
                write!(f, "Memory entry was not updated: {reason}.")?;
                if let Some(path) = saved_path {
                    write!(f, " Your edit was saved to {}.", path.display())?;
                }
                Ok(())
            }
            Self::LockTimeout(reason) | Self::Io(reason) => f.write_str(reason),
            Self::UnsupportedVersion { path, version } => {
                if path
                    .file_name()
                    .is_some_and(|name| name == kiana_memory::SUMMARY_FILE_NAME)
                {
                    write!(
                        f,
                        "Error: memory summary uses unsupported format version {version}."
                    )
                } else {
                    write!(
                        f,
                        "Error: memory index uses unsupported format version {version}; rerun with --force to rebuild it."
                    )
                }
            }
            Self::Corrupt { path, backup } => {
                let subject = if path
                    .file_name()
                    .is_some_and(|name| name == kiana_memory::INDEX_FILE_NAME)
                {
                    "index"
                } else {
                    "entry"
                };
                write!(f, "Error: memory {subject} is corrupt")?;
                if let Some(path) = backup {
                    write!(f, " (backup: {})", path.display())?;
                }
                Ok(())
            }
            Self::PinnedEntryChanged => {
                f.write_str("Memory entry changed while you were editing; run the command again.")
            }
            Self::EditorFailed(_) => {
                f.write_str("External editor failed; memory entry was not updated.")
            }
        }
    }
}

impl std::error::Error for MemoryAdminError {}

impl MemoryAdminError {
    fn from_memory(scope: MemoryScope, error: MemoryError) -> Self {
        match error {
            MemoryError::EntryNotFound(id) => Self::NotFound { scope, id },
            MemoryError::LockTimeout { .. } => Self::LockTimeout(error.to_string()),
            MemoryError::UnsupportedFormat { path, version } => {
                Self::UnsupportedVersion { path, version }
            }
            MemoryError::CorruptIndex { path, backup, .. }
            | MemoryError::CorruptEntry { path, backup, .. } => Self::Corrupt { path, backup },
            MemoryError::PinnedEntryChanged { .. } => Self::PinnedEntryChanged,
            error => Self::Io(error.to_string()),
        }
    }

    fn io(path: &Path, error: io::Error) -> Self {
        Self::Io(format!("memory i/o error at {}: {error}", path.display()))
    }
}

/// 读取已存在的记忆数据，或执行用户明确请求的维护操作。
pub struct MemoryAdmin {
    resolution: MemoryResolution,
    project: ScopePaths,
    user: Option<ScopePaths>,
    session: Option<Arc<SessionMemory>>,
    last_extraction: Option<ExtractionSummaryView>,
}

impl MemoryAdmin {
    /// 为独立命令构造管理入口。
    pub fn from_resolution(
        resolution: MemoryResolution,
        cwd: impl Into<String>,
        last_extraction: Option<ExtractionOutcome>,
    ) -> Self {
        let cwd: String = cwd.into();
        let project = match &resolution.options.root {
            Some(root) => ScopePaths::at_root(MemoryScope::Project, root),
            None => ScopePaths::project_at(cwd),
        };
        let user = match &resolution.options.user_root {
            Some(root) => Some(ScopePaths::at_root(MemoryScope::User, root)),
            None => ScopePaths::user_default(),
        };
        Self {
            resolution,
            project,
            user,
            session: None,
            last_extraction: last_extraction.map(Into::into),
        }
    }

    pub(crate) fn for_session(
        resolution: MemoryResolution,
        cwd: &str,
        session: Option<Arc<SessionMemory>>,
    ) -> Self {
        Self {
            session,
            ..Self::from_resolution(resolution, cwd, None)
        }
    }

    /// 查看配置、两类存储及最近的后台提取结果。
    pub fn status(&self) -> Result<MemoryStatus, MemoryAdminError> {
        let mut scopes = Vec::with_capacity(SCOPES.len());
        for scope in SCOPES {
            let store = self.open_existing(scope)?;
            let (revision, entries, summary_bytes) = match &store {
                Some(store) => {
                    let paths = store.paths();
                    let revision = read_revision(paths)?;
                    let entries = read_topics(paths)?.len();
                    let summary = store
                        .read_summary()
                        .map_err(|error| MemoryAdminError::from_memory(scope, error))?;
                    (
                        Some(revision),
                        entries,
                        summary.map_or(0, |text| text.len()),
                    )
                }
                None => (None, 0, 0),
            };
            scopes.push(MemoryScopeStatus {
                scope,
                root: self.root(scope),
                exists: store.is_some(),
                revision,
                entries,
                summary_bytes,
            });
        }
        let last_extraction = match &self.session {
            Some(memory) => memory.last_extraction().map(Into::into),
            None => self.last_extraction.clone(),
        };
        Ok(MemoryStatus {
            enabled: self.resolution.enabled,
            auto_extract: self.resolution.config.auto_extract,
            writes: self.resolution.writes.clone(),
            scopes,
            diagnostics: self.resolution.diagnostics.clone(),
            last_extraction,
        })
    }

    /// 列出指定 scope 或两类 scope 的条目，按 id 排序。
    pub fn list(
        &self,
        scope: Option<MemoryScope>,
    ) -> Result<Vec<MemoryScopeList>, MemoryAdminError> {
        let scopes = scope
            .as_ref()
            .map_or(SCOPES.as_slice(), std::slice::from_ref);
        scopes.iter().map(|&scope| self.list_scope(scope)).collect()
    }

    /// 读取条目详情。
    pub fn show(&self, scope: MemoryScope, id: &str) -> Result<MemoryEntryView, MemoryAdminError> {
        validate_id(id)?;
        let store = self
            .open_existing(scope)?
            .ok_or_else(|| MemoryAdminError::NotFound {
                scope,
                id: id.into(),
            })?;
        let path = store.paths().entry_path(id);
        let entry = parse_topic(&path, id, &read_topic(&path, scope, id)?)?;
        Ok(MemoryEntryView {
            recall: RecallState::for_entry(&entry),
            preference_scope: entry.preference_scope.clone(),
            id: entry.id,
            name: entry.name,
            description: entry.description,
            mtype: entry.mtype.as_str().into(),
            revision: entry.revision,
            bytes: entry.body.len(),
            body: entry.body,
            path,
        })
    }

    /// 读取最近的审计记录，保留文件中的先后顺序。
    pub fn audit(
        &self,
        scope: MemoryScope,
        limit: usize,
    ) -> Result<MemoryAuditView, MemoryAdminError> {
        let store = self.require_existing(scope)?;
        let records = match &self.session {
            Some(memory) if memory.has_scope(scope) => memory.audit(scope),
            _ => read_audit(&store.paths().audit_path),
        }
        .map_err(|error| MemoryAdminError::from_memory(scope, error))?;
        let total = records.len();
        let records = records
            .into_iter()
            .skip(total.saturating_sub(limit))
            .collect();
        Ok(MemoryAuditView {
            scope,
            total,
            records,
        })
    }

    /// 读取完整的主题文件，供外部编辑器使用。
    pub fn entry_text(&self, scope: MemoryScope, id: &str) -> Result<String, MemoryAdminError> {
        validate_id(id)?;
        let store = self.require_existing(scope)?;
        let path = store.paths().entry_path(id);
        String::from_utf8(read_topic(&path, scope, id)?).map_err(|_| corrupt(&path))
    }

    /// 重建已有 scope 的索引。只有显式 force 才允许覆盖未知版本。
    pub fn rebuild(
        &self,
        scope: MemoryScope,
        force: bool,
    ) -> Result<MemoryRebuildView, MemoryAdminError> {
        let store = self.require_existing(scope)?;
        let report = MemoryService::trusted(store)
            .rebuild_index_with(now_millis(), force)
            .map_err(|error| MemoryAdminError::from_memory(scope, error))?;
        Ok(MemoryRebuildView {
            scope,
            changed: report.changed,
            revision: report.snapshot.revision,
            entries: report.snapshot.entries.len(),
            backup: report.backup,
        })
    }

    /// 校验编辑器返回的完整文件，通过记忆服务替换原条目。
    pub fn replace_from_text(
        &self,
        scope: MemoryScope,
        id: &str,
        edited_text: &str,
    ) -> Result<MemoryReplaceOutcome, MemoryAdminError> {
        validate_id(id)?;
        let store = self.require_existing(scope)?;
        let path = store.paths().entry_path(id);
        let original = parse_topic(&path, id, &read_topic(&path, scope, id)?)?;
        let edited = MemoryEntry::from_file_bytes(edited_text.as_bytes()).map_err(|reason| {
            let saved_path = save_rejected_edit(store.paths(), id, edited_text).ok();
            MemoryAdminError::InvalidFormat { reason, saved_path }
        })?;
        if edited.id != id {
            return Err(MemoryAdminError::IdChanged {
                old: id.into(),
                new: edited.id,
            });
        }
        if edited.revision != original.revision {
            return Err(MemoryAdminError::PinnedEntryChanged);
        }

        let service = MemoryService::trusted(store);
        let now = now_millis();
        let staged = service
            .stage_replace(id, "", edited.to_draft(), now, WriteSource::User)
            .map_err(|error| match error {
                MemoryError::EntryNotFound(_) => MemoryAdminError::PinnedEntryChanged,
                error => MemoryAdminError::from_memory(scope, error),
            })?;
        if staged.pinned_bytes != original.to_file_bytes() {
            return Err(MemoryAdminError::PinnedEntryChanged);
        }
        service.approve(&staged, now).map_err(|error| match error {
            MemoryError::EntryNotFound(_) => MemoryAdminError::PinnedEntryChanged,
            error => MemoryAdminError::from_memory(scope, error),
        })?;
        Ok(MemoryReplaceOutcome {
            scope,
            id: id.into(),
            revision: original.revision.saturating_add(1),
        })
    }

    fn paths(&self, scope: MemoryScope) -> Option<&ScopePaths> {
        match scope {
            MemoryScope::Project => Some(&self.project),
            MemoryScope::User => self.user.as_ref(),
        }
    }

    fn root(&self, scope: MemoryScope) -> PathBuf {
        self.paths(scope)
            .map(|paths| paths.root.clone())
            .unwrap_or_default()
    }

    fn open_existing(&self, scope: MemoryScope) -> Result<Option<MemoryStore>, MemoryAdminError> {
        let Some(paths) = self.paths(scope) else {
            return Ok(None);
        };
        MemoryStore::open_existing(paths.clone(), self.resolution.config.clone())
            .map_err(|error| MemoryAdminError::from_memory(scope, error))
    }

    fn require_existing(&self, scope: MemoryScope) -> Result<MemoryStore, MemoryAdminError> {
        self.open_existing(scope)?
            .ok_or_else(|| MemoryAdminError::Absent {
                scope,
                root: self.root(scope),
            })
    }

    fn list_scope(&self, scope: MemoryScope) -> Result<MemoryScopeList, MemoryAdminError> {
        let store = self.open_existing(scope)?;
        let (revision, entries) = match &store {
            Some(store) => {
                let paths = store.paths();
                let revision = read_revision(paths)?;
                let entries = read_topics(paths)?
                    .into_iter()
                    .map(|(path, entry)| MemoryEntrySummary {
                        recall: RecallState::for_entry(&entry),
                        id: entry.id,
                        name: entry.name,
                        description: entry.description,
                        mtype: entry.mtype.as_str().into(),
                        path,
                        bytes: entry.body.len(),
                    })
                    .collect();
                (Some(revision), entries)
            }
            None => (None, Vec::new()),
        };
        Ok(MemoryScopeList {
            scope,
            root: self.root(scope),
            exists: store.is_some(),
            revision,
            entries,
        })
    }
}

fn validate_id(id: &str) -> Result<(), MemoryAdminError> {
    if is_valid_id(id) {
        Ok(())
    } else {
        Err(MemoryAdminError::InvalidId(id.into()))
    }
}

// 存储层的快照和条目读取在遇到损坏时会写入备份。管理面直接复用解析器。
fn read_revision(paths: &ScopePaths) -> Result<u64, MemoryAdminError> {
    let path = &paths.index_path;
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(MemoryAdminError::io(path, error)),
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| corrupt(path))?;
    parse_index(text)
        .map(|index| index.revision)
        .map_err(|error| match error {
            IndexParseError::UnsupportedVersion(version) => MemoryAdminError::UnsupportedVersion {
                path: path.clone(),
                version,
            },
            IndexParseError::Corrupt(_) => corrupt(path),
        })
}

fn corrupt(path: &Path) -> MemoryAdminError {
    let mut backup = path.as_os_str().to_owned();
    backup.push(".bak");
    let backup = PathBuf::from(backup);
    MemoryAdminError::Corrupt {
        path: path.to_path_buf(),
        backup: backup.is_file().then_some(backup),
    }
}

fn save_rejected_edit(paths: &ScopePaths, id: &str, text: &str) -> io::Result<PathBuf> {
    let dir = paths.state_dir.join("rejected-edits");
    fs::create_dir_all(&dir)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut timestamp = now_millis();
    loop {
        let path = dir.join(format!("{id}-{timestamp}.md"));
        match options.open(&path) {
            Ok(mut file) => {
                if let Err(error) = file
                    .write_all(text.as_bytes())
                    .and_then(|()| file.sync_data())
                {
                    drop(file);
                    let _ = fs::remove_file(&path);
                    return Err(error);
                }
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                timestamp = timestamp.checked_add(1).ok_or(error)?;
            }
            Err(error) => return Err(error),
        }
    }
}

fn scope_label(scope: MemoryScope) -> &'static str {
    match scope {
        MemoryScope::Project => "Project",
        MemoryScope::User => "User",
    }
}
