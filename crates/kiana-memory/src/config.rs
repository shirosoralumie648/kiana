//! 配置与 scope 路径。
//!
//! 每个 scope 一个目录：
//!
//! - user：`~/.kiana/memory`（`dirs::home_dir()` 解析）；
//! - project：仓库之外的 Kiana 元数据目录，同一仓库的工作树共享一个存储。
//!
//! 目录布局（`ScopePaths` 的字段）：
//!
//! ```text
//! <root>/
//!   MEMORY.md              索引（人工可读，最多 200 行 / 25KB）
//!   memory_summary.md      抽取整合后的摘要（可选）
//!   audit.jsonl            每次写操作一条审计
//!   topics/<id>.md         主题文件（frontmatter + 正文）
//!   state/
//!     extraction.json      抽取 watermark / lease / 每日预算
//!     extraction.lock      lease 的跨进程互斥锁
//!     tombstones.jsonl     forget 墓碑（不含正文）
//!   .memory.lock           写锁（temp+rename 期间互斥）
//! ```
//!
//! 所有默认值都以「有界」为目标：召回最多 5 条、索引最多 200 行、扫描最多 200 个可用条目
//! （读取预算最多 400 个文件）、每个文件最多读 30 行。可信工作区默认使用 [`MemoryPreset::Balanced`]。

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

mod repository;

/// 默认索引行上限（与 Claude Code / qwen-code 的 MEMORY.md 契约一致）。
pub const DEFAULT_MAX_INDEX_LINES: usize = 200;
/// 默认索引字节上限（25 KB）。
pub const DEFAULT_MAX_INDEX_BYTES: usize = 25_000;
/// 索引单行字符上限（含 `- [name](path) — ` 前缀）。
pub const DEFAULT_MAX_INDEX_ENTRY_CHARS: usize = 200;
/// 召回扫描的可用候选数量上限；实际读取文件预算为其两倍。
pub const DEFAULT_SCAN_MAX_FILES: usize = 200;
/// 每个文件只读前 30 行来解析 frontmatter。
pub const DEFAULT_SCAN_MAX_LINES: usize = 30;
/// 召回最多注入 5 条。
pub const DEFAULT_RECALL_MAX_SELECTED: usize = 5;
/// 召回注入的近似 token 预算。
pub const DEFAULT_RECALL_TOKEN_BUDGET: usize = 2_000;
/// side query 的超时；超时立即回退启发式，不阻断模型调用。
pub const DEFAULT_PROVIDER_TIMEOUT_MS: u64 = 2_500;
/// 写锁默认等待时间。
pub const DEFAULT_LOCK_TIMEOUT_MS: u64 = 2_000;
/// 整个 scope 的正文预算（字节）。
pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 2_000_000;
/// 自动抽取只处理「足够旧」的会话（默认 6 小时）。
pub const DEFAULT_MIN_SESSION_AGE_MS: u64 = 21_600_000;
/// 抽取 lease 默认 TTL。
pub const DEFAULT_LEASE_TTL_MS: u64 = 120_000;
/// 每天最多抽取次数。
pub const DEFAULT_MAX_RUNS_PER_DAY: u32 = 12;
/// 每天最多写入的记忆字节数。
pub const DEFAULT_MAX_BYTES_PER_DAY: u64 = 4_000_000;
/// 单次抽取最多处理的会话数。
pub const DEFAULT_MAX_SESSIONS_PER_RUN: usize = 10;
/// 连续失败多少次后停止重试（等日期翻转或人工清理）。
pub const DEFAULT_MAX_CONSECUTIVE_FAILURES: u32 = 3;

/// 记忆 scope。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryScope {
    /// `~/.kiana/memory`。
    User,
    /// 项目元数据目录。
    Project,
}

impl MemoryScope {
    /// 稳定字符串（审计/状态文件）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
        }
    }
}

/// 索引/扫描/正文的硬限制。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryLimits {
    /// 索引最多行数（包含格式头与警告行）。
    pub max_index_lines: usize,
    /// 索引最多字节数（包含警告行）。
    pub max_index_bytes: usize,
    /// 索引单条渲染后的字符上限。
    pub max_index_entry_chars: usize,
    /// 召回扫描的可用候选上限；实际读取文件预算为其两倍。
    pub scan_max_files: usize,
    /// 每个文件只读前 N 行解析 frontmatter。
    pub scan_max_lines: usize,
    /// 正文总字节预算。
    pub max_total_bytes: u64,
}

impl Default for MemoryLimits {
    fn default() -> Self {
        Self {
            max_index_lines: DEFAULT_MAX_INDEX_LINES,
            max_index_bytes: DEFAULT_MAX_INDEX_BYTES,
            max_index_entry_chars: DEFAULT_MAX_INDEX_ENTRY_CHARS,
            scan_max_files: DEFAULT_SCAN_MAX_FILES,
            scan_max_lines: DEFAULT_SCAN_MAX_LINES,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
        }
    }
}

/// 召回配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecallConfig {
    /// side query 最多选择多少条（额外再被 `max_selected` 截断）。
    pub max_selected: usize,
    /// 注入消息的近似 token 预算。
    pub token_budget: usize,
    /// provider 超时。
    pub provider_timeout: Duration,
}

impl Default for RecallConfig {
    fn default() -> Self {
        Self {
            max_selected: DEFAULT_RECALL_MAX_SELECTED,
            token_budget: DEFAULT_RECALL_TOKEN_BUDGET,
            provider_timeout: Duration::from_millis(DEFAULT_PROVIDER_TIMEOUT_MS),
        }
    }
}

/// 后台抽取配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractionConfig {
    /// 只处理修改时间早于 `now - min_session_age` 的会话（避免抽取正在写的会话）。
    pub min_session_age_ms: u64,
    /// lease TTL；过期后允许其他进程接管。
    pub lease_ttl_ms: u64,
    /// 每日运行次数上限。
    pub max_runs_per_day: u32,
    /// 每日写入字节上限。
    pub max_bytes_per_day: u64,
    /// 单次最多处理的会话数。
    pub max_sessions_per_run: usize,
    /// 每日连续失败上限，分别用于整体扫描和各会话修订。
    pub max_consecutive_failures: u32,
}

impl Default for ExtractionConfig {
    fn default() -> Self {
        Self {
            min_session_age_ms: DEFAULT_MIN_SESSION_AGE_MS,
            lease_ttl_ms: DEFAULT_LEASE_TTL_MS,
            max_runs_per_day: DEFAULT_MAX_RUNS_PER_DAY,
            max_bytes_per_day: DEFAULT_MAX_BYTES_PER_DAY,
            max_sessions_per_run: DEFAULT_MAX_SESSIONS_PER_RUN,
            max_consecutive_failures: DEFAULT_MAX_CONSECUTIVE_FAILURES,
        }
    }
}

/// 本地记忆预设。云同步授权独立配置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryPreset {
    /// Disable reads and writes.
    Off,
    /// Recall and quietly persist authorized low-risk writes.
    #[default]
    Balanced,
    /// Recall and require review for model-proposed writes.
    Strict,
    /// Recall and accept explicit user writes. Do not extract automatically.
    Manual,
}

/// 记忆子系统配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryConfig {
    /// Local memory policy. Use `for_workspace` when accepting workspace trust from a host.
    pub preset: MemoryPreset,
    /// Whether the host has established workspace trust.
    pub workspace_trusted: bool,
    /// A host- or profile-imposed restriction on writes.
    pub read_only: bool,
    /// 索引/扫描/正文限制。
    pub limits: MemoryLimits,
    /// 召回限制。
    pub recall: RecallConfig,
    /// 抽取限制。
    pub extraction: ExtractionConfig,
    /// Host override for automatic extraction. Workspace trust and preset still apply.
    pub auto_extract: bool,
    /// 写锁等待时间。
    pub lock_timeout: Duration,
    /// 写入前是否脱敏（默认 true；治理要求任何写入路径都不能落下 secret）。
    pub redact_secrets: bool,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self::for_workspace(MemoryPreset::default(), true)
    }
}

impl MemoryConfig {
    /// Resolve the preset with an explicit workspace trust decision from the host.
    pub fn for_workspace(preset: MemoryPreset, workspace_trusted: bool) -> Self {
        Self {
            preset,
            workspace_trusted,
            read_only: !workspace_trusted,
            limits: MemoryLimits::default(),
            recall: RecallConfig::default(),
            extraction: ExtractionConfig::default(),
            auto_extract: workspace_trusted && preset == MemoryPreset::Balanced,
            lock_timeout: Duration::from_millis(DEFAULT_LOCK_TIMEOUT_MS),
            redact_secrets: true,
        }
    }

    /// Global opt-out overrides an otherwise enabled preset.
    pub fn reads_enabled(&self) -> bool {
        self.preset != MemoryPreset::Off
            && std::env::var_os("KIANA_DISABLE_MEMORY").as_deref() != Some("1".as_ref())
    }

    /// Whether local policy permits writes, before consulting the caller's write gate.
    pub fn writes_enabled(&self) -> bool {
        self.reads_enabled() && self.workspace_trusted && !self.read_only
    }

    /// Whether a background extraction job may start under this policy.
    pub fn auto_extraction_enabled(&self) -> bool {
        self.auto_extract && self.writes_enabled() && self.preset == MemoryPreset::Balanced
    }
}

/// 一个 scope 的所有落盘路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopePaths {
    /// scope 类型。
    pub scope: MemoryScope,
    /// 根目录。
    pub root: PathBuf,
    /// `MEMORY.md`。
    pub index_path: PathBuf,
    /// `memory_summary.md`。
    pub summary_path: PathBuf,
    /// `topics/`。
    pub topics_dir: PathBuf,
    /// `state/`。
    pub state_dir: PathBuf,
    /// `state/extraction.json`。
    pub extraction_state_path: PathBuf,
    /// `state/extraction.lock`。
    pub extraction_lock_path: PathBuf,
    /// `state/tombstones.jsonl`。
    pub tombstone_path: PathBuf,
    /// `audit.jsonl`。
    pub audit_path: PathBuf,
    /// 审计追加的跨进程锁（`audit.lock`）。
    pub audit_lock_path: PathBuf,
    /// `.memory.lock`。
    pub lock_path: PathBuf,
    repository: Option<repository::Repository>,
    user_id: Option<String>,
    device_id: Option<String>,
}

impl ScopePaths {
    /// 在给定根目录上构造（测试与 wire 层复用）。
    pub fn at_root(scope: MemoryScope, root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            scope,
            index_path: root.join("MEMORY.md"),
            summary_path: root.join("memory_summary.md"),
            topics_dir: root.join("topics"),
            state_dir: root.join("state"),
            extraction_state_path: root.join("state").join("extraction.json"),
            extraction_lock_path: root.join("state").join("extraction.lock"),
            tombstone_path: root.join("state").join("tombstones.jsonl"),
            audit_path: root.join("audit.jsonl"),
            audit_lock_path: root.join("state").join("audit.lock"),
            lock_path: root.join(".memory.lock"),
            root,
            repository: None,
            user_id: None,
            device_id: None,
        }
    }

    /// user scope：`home/.kiana/memory`。
    pub fn user_at(home: impl AsRef<Path>) -> Self {
        Self::at_root(
            MemoryScope::User,
            home.as_ref().join(".kiana").join("memory"),
        )
    }

    /// 在工作树外打开项目存储。同一个 Git common directory 的工作树共享项目目录。
    pub fn project_at(cwd: impl AsRef<Path>) -> Self {
        let repository = repository::Repository::for_workspace(cwd.as_ref());
        let checkout = repository.main_checkout().unwrap_or(&repository.workspace);
        let metadata = dirs::home_dir()
            .map(|home| home.join(".kiana"))
            .into_iter()
            .chain(dirs::data_local_dir().map(|data| data.join("kiana")))
            .chain(checkout.ancestors().skip(1).map(|path| path.join(".kiana")))
            .map(|path| repository::resolved_path(&path))
            .find(|path| repository.external_to_checkout(path))
            .unwrap_or_else(|| checkout.join(".kiana"));
        Self::project_paths(repository, metadata, None)
    }

    /// 使用宿主选择的独立元数据根目录。
    pub fn project_in(
        metadata_root: impl AsRef<Path>,
        cwd: impl AsRef<Path>,
    ) -> crate::MemoryResult<Self> {
        Self::project_with_owner(metadata_root.as_ref(), cwd.as_ref(), None)
    }

    /// 将项目存储同时绑定到认证账号、当前工作树及其仓库身份。
    pub fn project_for(
        metadata_root: impl AsRef<Path>,
        cwd: impl AsRef<Path>,
        user_id: &str,
    ) -> crate::MemoryResult<Self> {
        check_owner_id(user_id)?;
        Self::project_with_owner(metadata_root.as_ref(), cwd.as_ref(), Some(user_id))
    }

    /// 在独立元数据根目录下打开绑定认证账号的个人记忆。
    pub fn user_for(metadata_root: impl AsRef<Path>, user_id: &str) -> crate::MemoryResult<Self> {
        check_owner_id(user_id)?;
        let mut paths = Self::at_root(
            MemoryScope::User,
            repository::resolved_path(metadata_root.as_ref())
                .join("accounts")
                .join(crate::content_digest(user_id.as_bytes()))
                .join("memory"),
        );
        paths.user_id = Some(user_id.to_owned());
        Ok(paths)
    }

    /// 绑定设备身份的本机记忆，无账号同步路径。
    pub fn device_for(
        metadata_root: impl AsRef<Path>,
        device_id: &str,
    ) -> crate::MemoryResult<Self> {
        check_owner_id(device_id)?;
        let mut paths = Self::at_root(
            MemoryScope::User,
            repository::resolved_path(metadata_root.as_ref())
                .join("devices")
                .join(crate::content_digest(device_id.as_bytes()))
                .join("memory"),
        );
        paths.device_id = Some(device_id.to_owned());
        Ok(paths)
    }

    /// 明确选择旧项目库，供宿主读取并迁移。默认项目路径不读取仓库内的记忆。
    pub fn legacy_project_at(cwd: impl AsRef<Path>) -> Self {
        Self::at_root(
            MemoryScope::Project,
            cwd.as_ref().join(".kiana").join("memory"),
        )
    }

    pub fn layer(&self) -> crate::sync_layers::MemoryLayer {
        use crate::sync_layers::MemoryLayer;
        if self.device_id.is_some() {
            return MemoryLayer::DeviceLocal;
        }
        match self.scope {
            MemoryScope::User => MemoryLayer::UserGlobal,
            MemoryScope::Project => MemoryLayer::ProjectShared,
        }
    }

    pub fn user_id(&self) -> Option<&str> {
        self.user_id.as_deref()
    }

    pub fn device_id(&self) -> Option<&str> {
        self.device_id.as_deref()
    }

    pub(crate) fn expected_disk_binding(&self) -> Option<String> {
        let identity = if let Some(device) = self.device_id() {
            format!("device\0{device}")
        } else if let Some(repo) = self.reference_fingerprint() {
            format!("project\0{}\0{repo}", self.user_id().unwrap_or_default())
        } else {
            format!("account\0{}", self.user_id()?)
        };
        Some(format!(
            "kiana-memory-scope-v1 {}\n",
            crate::content_digest(identity.as_bytes())
        ))
    }

    /// 当前工作树根目录，代码引用从这里解析。
    pub fn workspace(&self) -> Option<&Path> {
        self.repository
            .as_ref()
            .map(|repo| repo.workspace.as_path())
    }

    /// 未绑定可验证 Git 身份的项目只可在本机使用。
    pub fn repo_fingerprint(&self) -> Option<&str> {
        self.repository.as_ref()?.fingerprint.as_deref()
    }

    /// Opaque key for the local reference index, including repositories pending sync binding.
    pub fn reference_fingerprint(&self) -> Option<String> {
        let repository = self.repository.as_ref()?;
        Some(
            self.repo_fingerprint()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("local:{}", repository.local_key())),
        )
    }

    /// Verify a host-provided worktree belongs to this local repository.
    pub fn is_same_repository(&self, workspace: &Path) -> bool {
        self.repository
            .as_ref()
            .is_some_and(|repo| repo.matches_workspace(workspace))
    }

    fn project_with_owner(
        metadata_root: &Path,
        cwd: &Path,
        user_id: Option<&str>,
    ) -> crate::MemoryResult<Self> {
        if metadata_root
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        {
            return Err(crate::MemoryError::InvalidArgument(
                "project memory metadata root must not contain parent traversal".into(),
            ));
        }
        let paths = Self::project_paths(
            repository::Repository::for_workspace(cwd),
            repository::resolved_path(metadata_root),
            user_id,
        );
        paths
            .verify_storage_location()
            .map_err(|error| crate::error::io_error(&paths.root, error))?;
        Ok(paths)
    }

    fn project_paths(
        repository: repository::Repository,
        metadata_root: PathBuf,
        user_id: Option<&str>,
    ) -> Self {
        let key = repository
            .fingerprint
            .as_deref()
            .and_then(|identity| identity.strip_prefix("sha256:"))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("local-{}", repository.local_key()));
        let owner_root = match user_id {
            Some(id) => metadata_root
                .join("accounts")
                .join(crate::content_digest(id.as_bytes())),
            None => metadata_root,
        };
        let mut paths = Self::at_root(
            MemoryScope::Project,
            owner_root.join("projects").join(key).join("memory"),
        );
        paths.repository = Some(repository);
        paths.user_id = user_id.map(str::to_owned);
        paths
    }

    pub(crate) fn verify_storage_location(&self) -> std::io::Result<()> {
        if self.repository.is_some() || self.user_id.is_some() || self.device_id.is_some() {
            for path in [
                &self.root,
                &self.topics_dir,
                &self.state_dir,
                &self.index_path,
                &self.summary_path,
                &self.extraction_state_path,
                &self.extraction_lock_path,
                &self.tombstone_path,
                &self.audit_path,
                &self.audit_lock_path,
                &self.lock_path,
                &self.state_dir.join("scope-binding"),
            ] {
                let resolved = repository::resolved_path(path);
                if self
                    .repository
                    .as_ref()
                    .is_some_and(|repo| !repo.external_to_checkout(&resolved))
                {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "project memory storage must be outside the Git checkout",
                    ));
                }
                if resolved != *path {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "bound memory storage must not be a symlink",
                    ));
                }
            }
        }
        Ok(())
    }

    /// Legacy custom locations can participate in sync only when their payload and state
    /// both resolve within the selected memory root.
    pub(crate) fn verify_sync_storage_location(&self) -> std::io::Result<()> {
        let root = repository::resolved_path(&self.root);
        if repository::resolved_path(&self.topics_dir) != root.join("topics")
            || repository::resolved_path(&self.state_dir) != root.join("state")
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "sync storage cannot redirect its payload or state directories",
            ));
        }
        Ok(())
    }

    /// 使用当前用户 home 目录的 user scope；无法解析 home 时返回 `None`。
    pub fn user_default() -> Option<Self> {
        dirs::home_dir().map(Self::user_at)
    }

    /// 创建目录骨架（幂等）。
    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        self.verify_storage_location()?;
        std::fs::create_dir_all(&self.root)?;
        std::fs::create_dir_all(&self.topics_dir)?;
        std::fs::create_dir_all(&self.state_dir)?;
        Ok(())
    }

    /// 主题文件路径：`topics/<id>.md`。
    pub fn entry_path(&self, id: &str) -> PathBuf {
        self.topics_dir.join(format!("{id}.md"))
    }

    /// 主题文件在索引里的相对路径：`topics/<id>.md`。
    pub fn entry_relative_path(id: &str) -> String {
        format!("topics/{id}.md")
    }
}

fn check_owner_id(id: &str) -> crate::MemoryResult<()> {
    if crate::sync_layers::is_portable_device_id(id) {
        return Ok(());
    }
    Err(crate::MemoryError::InvalidArgument(
        "invalid memory owner identifier".into(),
    ))
}
