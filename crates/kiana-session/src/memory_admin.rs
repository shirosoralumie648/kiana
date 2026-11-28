//! 持久记忆管理及 TUI、CLI 共用的文本输出。

use std::fmt::{self, Write as _};
use std::fs::{self, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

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

fn read_topics(paths: &ScopePaths) -> Result<Vec<(PathBuf, MemoryEntry)>, MemoryAdminError> {
    let dir = &paths.topics_dir;
    let files = match fs::read_dir(dir) {
        Ok(files) => files,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(MemoryAdminError::io(dir, error)),
    };
    let mut entries = Vec::new();
    for file in files {
        let file = file.map_err(|error| MemoryAdminError::io(dir, error))?;
        let path = file.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("md") {
            continue;
        }
        let Some(id) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|id| is_valid_id(id))
        else {
            continue;
        };
        if !file
            .file_type()
            .map_err(|error| MemoryAdminError::io(&path, error))?
            .is_file()
        {
            continue;
        }
        let bytes = match read_topic(&path, paths.scope, id) {
            Ok(bytes) => bytes,
            Err(MemoryAdminError::NotFound { .. }) => continue,
            Err(error) => return Err(error),
        };
        let entry = parse_topic(&path, id, &bytes)?;
        entries.push((path, entry));
    }
    entries.sort_by(|(_, left), (_, right)| left.id.cmp(&right.id));
    Ok(entries)
}

fn read_topic(path: &Path, scope: MemoryScope, id: &str) -> Result<Vec<u8>, MemoryAdminError> {
    let map_error = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => MemoryAdminError::NotFound {
            scope,
            id: id.into(),
        },
        _ => MemoryAdminError::io(path, error),
    };
    if !fs::symlink_metadata(path).map_err(map_error)?.is_file() {
        return Err(MemoryAdminError::Io(format!(
            "memory entry is not a regular file at {}",
            path.display()
        )));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path).map_err(map_error)?;
    if !file.metadata().map_err(map_error)?.is_file() {
        return Err(MemoryAdminError::Io(format!(
            "memory entry is not a regular file at {}",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(map_error)?;
    Ok(bytes)
}

fn parse_topic(path: &Path, id: &str, bytes: &[u8]) -> Result<MemoryEntry, MemoryAdminError> {
    let entry = MemoryEntry::from_file_bytes(bytes).map_err(|_| corrupt(path))?;
    if entry.id != id {
        return Err(corrupt(path));
    }
    Ok(entry)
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

fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

/// 格式化记忆配置和 scope 状态。
pub fn format_status(status: &MemoryStatus) -> String {
    let mut lines = if status.enabled {
        vec![format!(
            "Memory: enabled (autoExtract: {})",
            on_off(status.auto_extract)
        )]
    } else {
        vec![
            "Memory: disabled".into(),
            "Enable it with \"memory\": { \"enabled\": true } in settings, or set KIANA_MEMORY=1."
                .into(),
        ]
    };
    let writes = &status.writes;
    let mut sources = Vec::new();
    if writes.auto_approve_extraction {
        sources.push("extraction");
    }
    if writes.auto_approve_tool {
        sources.push("tool");
    }
    lines.push(format!(
        "Writes: requireApproval={}, rememberApproval={}, autoApproveSources={}",
        on_off(writes.require_approval),
        on_off(writes.remember_approval),
        if sources.is_empty() {
            "none".into()
        } else {
            sources.join(",")
        },
    ));
    for scope in &status.scopes {
        let state = match scope.revision {
            Some(revision) => format!("revision {revision}, {} entries", scope.entries),
            None => "not initialized".into(),
        };
        lines.push(format!(
            "{} scope: {} ({state})",
            scope_label(scope.scope),
            scope.root.display()
        ));
    }
    if !status.diagnostics.is_empty() {
        lines.push(format!("Warnings ({}):", status.diagnostics.len()));
        lines.extend(
            status
                .diagnostics
                .iter()
                .map(|diagnostic| format!("  - {diagnostic}")),
        );
    }
    lines.join("\n")
}

/// 格式化按 scope 分组的条目清单。
pub fn format_list(scopes: &[MemoryScopeList]) -> String {
    let mut lines = Vec::new();
    for scope in scopes {
        let label = scope_label(scope.scope);
        match scope.revision {
            None => lines.push(format!(
                "{label} memory is not initialized ({}).",
                scope.root.display()
            )),
            Some(_) if scope.entries.is_empty() => {
                lines.push(format!("{label} memory: no entries."))
            }
            Some(revision) => {
                lines.push(format!("{label} memory (revision {revision}):"));
                lines.extend(scope.entries.iter().map(|entry| {
                    format!(
                        "  {}  {}  {}  ({} chars)",
                        entry.id, entry.mtype, entry.name, entry.bytes
                    )
                }));
            }
        }
    }
    lines.join("\n")
}

/// 格式化条目详情，保留正文原文。
pub fn format_show(entry: &MemoryEntryView) -> String {
    format!(
        "id: {}\nname: {}\ndescription: {}\ntype: {}\nrevision: {}\npath: {}\n\n---\n\n{}",
        entry.id,
        entry.name,
        entry.description,
        entry.mtype,
        entry.revision,
        entry.path.display(),
        entry.body
    )
}

/// 格式化审计记录。
pub fn format_audit(view: &MemoryAuditView, limit: usize) -> String {
    let count = limit.min(view.records.len());
    let mut text = format!(
        "Audit ({}, last {count} of {}):",
        view.scope.as_str(),
        view.total
    );
    for record in &view.records[view.records.len() - count..] {
        let revision = record
            .revision
            .map_or_else(|| "-".into(), |revision| revision.to_string());
        let _ = write!(
            text,
            "\nts_ms={} source={} op={} outcome={} entry={} revision={revision}",
            record.ts_ms,
            record.source,
            record.op,
            record.outcome,
            record.entry.as_deref().unwrap_or("-"),
        );
    }
    text
}

/// 格式化重建结果和可选备份路径。
pub fn format_rebuild(view: &MemoryRebuildView) -> String {
    let mut text = if view.changed {
        format!(
            "Rebuilt {} memory index: {} entries, revision {}.",
            view.scope.as_str(),
            view.entries,
            view.revision
        )
    } else {
        format!(
            "{} memory index is up to date (revision {}).",
            scope_label(view.scope),
            view.revision
        )
    };
    if let Some(backup) = &view.backup {
        let _ = write!(text, "\nBacked up previous index to {}.", backup.display());
    }
    text
}
