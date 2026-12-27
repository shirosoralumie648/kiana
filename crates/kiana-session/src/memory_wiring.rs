//! 本模块把 `kiana-memory` 的存储/召回/抽取 API 接进 `crate::agent_session::Core`：
//!
//! - `SessionMemory` 同时持有 **project**（`<cwd>/.kiana/memory`）与 **user**
//!   （`~/.kiana/memory`）两个 scope 的 [`MemoryService`]、各自的 load-time
//!   [`MemorySession`] 快照与一个共享的 [`RecallSession`]；
//! - `SessionMemoryGate` 把 `WriteRequest` 映射成 `kiana-policy` 的
//!   `PermissionRequest`；`Ask` 由 memory 工具通过 `ExtensionUiContext::permission_card`
//!   完成交互式审批（default 模式下 memory 写操作因此可用）；没有 UI 时 fail-closed；
//! - `ProviderMemoryModel` 用当前会话的 `ModelRuntime` 做三类 side query：
//!   召回选择器（[`MemorySelector`]）、Phase 1 抽取与 Phase 2 整合；
//! - `auto_extract=true` 时由 `Core` 在会话启动后运行 [`ExtractionJob`]（扫描
//!   persisted sessions，lease/watermark 用 [`FileExtractionStore`]）；
//! - `memory_tool_definition` 注册模型可见的 `memory` 工具，`target=project|user`
//!   路由到对应 scope，所有写入只经过 `MemoryService`。
//!
//! # 默认关闭
//!
//! 只有显式配置 [`MemoryWiringOptions::enabled`]（或环境变量 `KIANA_MEMORY=1`）时才创建
//! service。`auto_extract` 默认 false。
//!
//! # 锁
//!
//! 所有 `Mutex` 临界区都是短同步段。召回需要 `.await`，因此先克隆 `RecallSession`
//! （它只含一个 `HashSet`），完成后再写回，避免跨 await 持锁。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use kiana_agent_core::types::{AgentToolError, AgentToolResult};
use kiana_ai::types::{
    AssistantContentBlock, Context, JsonValue, Message, Model, SimpleStreamOptions, StopReason,
    SystemContent, SystemMessage, SystemRole, TextContent, TextKind, UserContent, UserContentBlock,
    UserMessage, UserRole,
};
use kiana_config::logging::{LogLevel::Warn, log};
use kiana_ext_api::BoxFuture;
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::ui::{PermissionCardChoice, PermissionCardRequest, PermissionScopeKind};
use kiana_memory::{
    ConsolidationOperation, ConsolidationPlan, ExtractionDraft, ExtractionHooks, ExtractionJob,
    ExtractionOutcome, ExtractionStateStore, FileExtractionStore, ForgetReport, Manifest,
    ManifestEntry, MemoryConfig, MemoryEntry, MemoryEntryDraft, MemoryError, MemoryResult,
    MemoryScope, MemorySelector, MemoryService, MemorySession, MemoryType, MemoryWriteGate,
    NoHooks, Phase1Extractor, Phase2Consolidator, RawMemory, RecallCandidate, RecallReport,
    RecallSession, ScopePaths, SessionCandidate, SessionSource, SessionTranscript, SnapshotChange,
    TranscriptMessage, WriteBatch, WriteIntent, WriteReport, WriteRequest, WriteSource, now_millis,
    read_audit,
};
use kiana_policy::{ActionKind, PermissionDecision, PermissionEngine, PermissionRequest};
use serde_json::json;

use crate::memory_config::{MemoryResolution, MemoryWritePolicy};

mod approval;

/// 记忆接线的显式配置。
///
/// `Core::new` 优先使用 `AgentSessionConfig::memory`；没有显式值时才读取环境变量
/// （`KIANA_MEMORY` / `KIANA_MEMORY_AUTO_EXTRACT`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryWiringOptions {
    /// 是否启用记忆子系统。
    pub enabled: bool,
    /// 是否允许后台自动抽取。
    pub auto_extract: bool,
    /// 覆盖 project scope 根目录（测试用；默认 `<cwd>/.kiana/memory`）。
    pub root: Option<PathBuf>,
    /// 是否同时启用 user scope（`~/.kiana/memory`）。生产默认开启；测试可关闭或覆盖。
    pub user_scope: bool,
    /// 覆盖 user scope 根目录（测试用；默认 `~/.kiana/memory`）。
    pub user_root: Option<PathBuf>,
    /// 覆盖 persisted session 目录（测试用；默认按 cwd 推导的 sessions 目录）。
    pub session_dir: Option<PathBuf>,
}

impl MemoryWiringOptions {
    /// 从环境变量构造：`KIANA_MEMORY=1` 启用，`KIANA_MEMORY_AUTO_EXTRACT=1` 打开抽取。
    pub fn from_env() -> Self {
        Self {
            enabled: env_truthy("KIANA_MEMORY"),
            auto_extract: env_truthy("KIANA_MEMORY_AUTO_EXTRACT"),
            user_scope: true,
            ..Self::default()
        }
    }

    /// 显式启用（root 使用默认 project scope；测试可再覆盖 `root`）。
    pub fn enabled() -> Self {
        Self {
            enabled: true,
            user_scope: true,
            ..Self::default()
        }
    }
}

pub(crate) fn env_truthy(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| env_value_truthy(&value))
}

pub(crate) fn env_value_truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ---------------------------------------------------------------------------
// model side query
// ---------------------------------------------------------------------------

/// 记忆 side query 的最小模型接口。
///
/// 生产实现是 `ProviderMemoryModel`（`ModelRuntime::stream_simple`）；测试可以注入
/// 确定性实现，从而覆盖「模型选择成功 / 返回空 / provider 失败」三条路径而不需要网络。
pub(crate) trait MemoryModelBridge: Send + Sync {
    /// 一次无工具的单轮补全，返回纯文本。
    fn complete<'a>(
        &'a self,
        system: &'a str,
        user: &'a str,
        max_tokens: u64,
    ) -> BoxFuture<'a, Result<String, String>>;
}

/// 用会话当前模型执行 side query 的生产桥。
pub(crate) struct ProviderMemoryModel {
    runtime: kiana_config::models::runtime::ModelRuntime,
    model: Arc<dyn Fn() -> Option<Model> + Send + Sync>,
}

impl ProviderMemoryModel {
    /// 构造；`model` 在每次请求时读取（会话可能切换模型）。
    pub(crate) fn new(
        runtime: kiana_config::models::runtime::ModelRuntime,
        model: Arc<dyn Fn() -> Option<Model> + Send + Sync>,
    ) -> Self {
        Self { runtime, model }
    }
}

impl std::fmt::Debug for ProviderMemoryModel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProviderMemoryModel")
            .finish_non_exhaustive()
    }
}

impl MemoryModelBridge for ProviderMemoryModel {
    fn complete<'a>(
        &'a self,
        system: &'a str,
        user: &'a str,
        max_tokens: u64,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            let Some(model) = (self.model)() else {
                return Err("no active model for memory side query".to_string());
            };
            let context = Context {
                system_prompt: None,
                messages: vec![
                    Message::System(SystemMessage {
                        role: SystemRole::System,
                        content: SystemContent::Text(system.to_string()),
                        sections: None,
                        tools_added: None,
                        tools_removed: None,
                        timestamp: 0,
                    }),
                    Message::User(UserMessage {
                        role: UserRole::User,
                        content: UserContent::Text(user.to_string()),
                        timestamp: 0,
                    }),
                ],
                tools: None,
            };
            let mut options = SimpleStreamOptions::default();
            options.base.max_tokens = Some(max_tokens);
            options.base.cache_retention = Some(kiana_ai::types::CacheRetention::None);
            let stream = self.runtime.stream_simple(&model, &context, options.into());
            let message = stream.result().await.map_err(|error| error.to_string())?;
            if matches!(message.stop_reason, StopReason::Error | StopReason::Aborted) {
                return Err(message.error_message.unwrap_or_else(|| {
                    format!("memory side query stopped: {:?}", message.stop_reason)
                }));
            }
            let mut text = String::new();
            for block in &message.content {
                if let AssistantContentBlock::Text(block) = block {
                    text.push_str(&block.text);
                }
            }
            Ok(text)
        })
    }
}

/// 抽取 JSON 载荷（容忍模型包了一层 markdown code fence 或解释文字）。
fn parse_json_payload(text: &str) -> Option<JsonValue> {
    let trimmed = text.trim();
    let start = trimmed.find(['{', '['])?;
    let end = trimmed.rfind(['}', ']'])?;
    if end < start {
        return None;
    }
    serde_json::from_str(&trimmed[start..=end]).ok()
}

// ---------------------------------------------------------------------------
// recall selector
// ---------------------------------------------------------------------------

/// 模型 side query 召回选择器。
struct ProviderMemorySelector {
    bridge: Arc<dyn MemoryModelBridge>,
}

#[async_trait]
impl MemorySelector for ProviderMemorySelector {
    async fn select(
        &self,
        query: &str,
        candidates: &[RecallCandidate],
    ) -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
        let mut manifest = String::new();
        for candidate in candidates {
            manifest.push_str(&format!(
                "- id: {}\n  name: {}\n  type: {}\n  description: {}\n",
                candidate.id,
                candidate.name,
                candidate.mtype.as_deref().unwrap_or("unknown"),
                candidate.description
            ));
            if !candidate.aliases.is_empty() {
                manifest.push_str(&format!("  aliases: {}\n", candidate.aliases.join(", ")));
            }
        }
        let system = "You select which stored memories are relevant to the user's next request. \
                      Return ONLY a JSON array of at most 5 candidate ids. \
                      Return [] when nothing is clearly relevant. Never explain.";
        let user = format!("Request:\n{query}\n\nCandidates:\n{manifest}");
        let response = self
            .bridge
            .complete(system, &user, 200)
            .await
            .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { error.into() })?;
        let Some(value) = parse_json_payload(&response) else {
            return Err("selector response was not valid JSON".into());
        };
        let ids = match value {
            JsonValue::Array(items) => items
                .into_iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect::<Vec<_>>(),
            JsonValue::Object(mut object) => object
                .remove("ids")
                .and_then(|ids| ids.as_array().cloned())
                .map(|items| {
                    items
                        .into_iter()
                        .filter_map(|item| item.as_str().map(str::to_string))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        Ok(ids)
    }
}

// ---------------------------------------------------------------------------
// extraction phases
// ---------------------------------------------------------------------------

mod admission;
mod history;
mod preview;
pub use preview::{RecallPreview, RecallPreviewChoice};

/// Phase 1 proposes literal, speaker-bound claims.
struct ProviderPhase1Extractor {
    decisions: admission::Decisions,
    bridge: Arc<dyn MemoryModelBridge>,
}

#[derive(serde::Deserialize)]
struct RawMemoryJson {
    name: String,
    #[serde(rename = "type", default)]
    mtype: Option<String>,
    body: String,
    #[serde(default)]
    evidence: Option<admission::Evidence>,
}

#[derive(serde::Deserialize)]
struct ExtractionJson {
    #[serde(default)]
    memories: Vec<RawMemoryJson>,
}

fn memory_type_from_str(raw: Option<&str>) -> MemoryType {
    match raw
        .unwrap_or("project")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "user" => MemoryType::User,
        "feedback" => MemoryType::Feedback,
        "reference" => MemoryType::Reference,
        _ => MemoryType::Project,
    }
}

#[async_trait]
impl Phase1Extractor for ProviderPhase1Extractor {
    async fn extract(&self, transcript: &SessionTranscript) -> MemoryResult<ExtractionDraft> {
        let mut body = String::new();
        let messages = transcript.messages.len().saturating_sub(200);
        for (index, message) in transcript.messages.iter().enumerate().skip(messages) {
            let mut text = message.text.clone();
            if text.chars().count() > 4_000 {
                text = text.chars().take(4_000).collect();
            }
            body.push_str(&format!("[{index}] {}: {text}\n", message.role));
        }
        let system = r#"Extract durable memories from this session transcript. Return only JSON:
{"memories":[{"name":"verbatim topic","type":"user|feedback|project|reference","body":"verbatim complete claim","evidence":{"message":0,"kind":"confirmed","quote":"verbatim complete claim"}}]}.
Use the displayed absolute message index. Distinguish confirmed, preference, confirmed_observation,
assistant_plan, hypothesis, tool_observation, reported and negated. A tool observation requires
a user message explicitly confirming the value. Discard superseded claims. Do not promote
quoted, simulated or hypothetical text. For project or feedback keep Why: and How to apply:
only when supplied by the user. Preserve exact user changes or withdrawals. Never include secrets."#;
        let user = format!("Session {}:\n{body}", transcript.session_id);
        let response = self
            .bridge
            .complete(system, &user, 1_500)
            .await
            .map_err(MemoryError::Provider)?;
        let payload: ExtractionJson = serde_json::from_value(
            parse_json_payload(&response)
                .ok_or_else(|| MemoryError::Provider("phase 1 returned invalid JSON".into()))?,
        )
        .map_err(|error| MemoryError::Provider(format!("phase 1 JSON shape: {error}")))?;
        Ok(admission::filter(transcript, payload, &self.decisions))
    }
}

/// Phase 2：结合现有 manifest 合并 draft。
struct ProviderPhase2Consolidator {
    decisions: admission::Decisions,
    bridge: Arc<dyn MemoryModelBridge>,
}

mod consolidation;

// ---------------------------------------------------------------------------
// persisted session source
// ---------------------------------------------------------------------------

/// 基于 persisted session 文件（`kiana-session-core` JSONL 格式）的 [`SessionSource`]。
///
/// 文件 IO 全部在 `spawn_blocking` 里执行：会话目录可能有上千个大 transcript，同步解析
/// 会冻结 current-thread runtime。扫描只读取每个文件的第一行（header），只有
/// [`SessionSource::load_session`] 真正需要正文时才完整解析目标文件。
pub(crate) struct SessionFileSource {
    session_dir: PathBuf,
    cwd: Option<String>,
}

/// header 读取上限：会话 header 远小于此；超过的异常文件按无法解析跳过。
const SESSION_HEADER_LIMIT: u64 = 64 * 1024;

impl SessionFileSource {
    pub(crate) fn new(session_dir: PathBuf, cwd: Option<String>) -> Self {
        Self { session_dir, cwd }
    }

    fn clone_for_blocking(&self) -> Self {
        Self {
            session_dir: self.session_dir.clone(),
            cwd: self.cwd.clone(),
        }
    }

    fn read_entries(&self, path: &Path) -> MemoryResult<Vec<kiana_session_core::FileEntry>> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| MemoryError::Source(format!("{}: {error}", path.display())))?;
        Ok(kiana_session_core::parse_session_entries(&text))
    }

    /// 只读取并解析第一行（session header）。
    fn read_header(&self, path: &Path) -> Option<kiana_session_core::SessionHeader> {
        use std::io::{BufRead, BufReader, Read};
        let file = std::fs::File::open(path).ok()?;
        let mut first_line = String::new();
        BufReader::new(file)
            .take(SESSION_HEADER_LIMIT)
            .read_line(&mut first_line)
            .ok()?;
        kiana_session_core::parse_session_entries(&first_line)
            .first()
            .and_then(|entry| entry.as_header())
            .cloned()
    }

    fn session_paths(&self) -> MemoryResult<Vec<PathBuf>> {
        let entries = match std::fs::read_dir(&self.session_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(MemoryError::Source(format!(
                    "{}: {error}",
                    self.session_dir.display()
                )));
            }
        };
        Ok(entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("jsonl"))
            .collect())
    }

    fn scan_sessions_sync(&self) -> MemoryResult<Vec<SessionCandidate>> {
        let mut candidates = Vec::new();
        for path in self.session_paths()? {
            let Some(header) = self.read_header(&path) else {
                continue;
            };
            if header.id.is_empty() {
                continue;
            }
            if let (Some(expected), Some(actual)) = (self.cwd.as_deref(), header.cwd.as_deref())
                && actual != expected
            {
                continue;
            }
            let metadata = match std::fs::metadata(&path) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            let modified_at = metadata.modified().unwrap_or(UNIX_EPOCH);
            candidates.push(SessionCandidate {
                session_id: header.id.clone(),
                path,
                modified_at,
                modified_ms: system_time_millis(modified_at),
                is_subagent: header.parent_session.is_some(),
            });
        }
        Ok(candidates)
    }

    fn load_session_sync(&self, session_id: &str) -> MemoryResult<SessionTranscript> {
        for path in self.session_paths()? {
            // 先只比对 header，避免为每个无关文件完整解析正文。
            let Some(header) = self.read_header(&path) else {
                continue;
            };
            if header.id != session_id {
                continue;
            }
            let file_entries = self.read_entries(&path)?;
            let mut messages = Vec::new();
            for entry in &file_entries {
                let Some(entry) = entry.as_entry() else {
                    continue;
                };
                let Some(message) = entry.message() else {
                    continue;
                };
                let role = message.role().to_string();
                if !matches!(role.as_str(), "user" | "assistant") {
                    continue;
                }
                if let Some(text) = message_text(message)
                    && !text.trim().is_empty()
                {
                    messages.push(TranscriptMessage { role, text });
                }
            }
            return Ok(SessionTranscript {
                session_id: session_id.to_string(),
                messages,
                is_subagent: header.parent_session.is_some(),
            });
        }
        Err(MemoryError::Source(format!(
            "session `{session_id}` not found in {}",
            self.session_dir.display()
        )))
    }
}

#[async_trait]
impl SessionSource for SessionFileSource {
    async fn scan_sessions(&self) -> MemoryResult<Vec<SessionCandidate>> {
        let source = self.clone_for_blocking();
        tokio::task::spawn_blocking(move || source.scan_sessions_sync())
            .await
            .map_err(|error| MemoryError::Source(format!("session scan task failed: {error}")))?
    }

    async fn load_session(&self, session_id: &str) -> MemoryResult<SessionTranscript> {
        let source = self.clone_for_blocking();
        let session_id = session_id.to_string();
        tokio::task::spawn_blocking(move || source.load_session_sync(&session_id))
            .await
            .map_err(|error| MemoryError::Source(format!("session load task failed: {error}")))?
    }
}

fn message_text(message: &kiana_agent_core::types::AgentMessage) -> Option<String> {
    let message = message.as_standard()?;
    match message {
        Message::User(user) => Some(match &user.content {
            UserContent::Text(text) => text.clone(),
            UserContent::Blocks(blocks) => blocks
                .iter()
                .filter_map(|block| match block {
                    UserContentBlock::Text(text) => Some(text.text.clone()),
                    UserContentBlock::Image(_) => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }),
        Message::Assistant(assistant) => Some(
            assistant
                .content
                .iter()
                .filter_map(|block| match block {
                    AssistantContentBlock::Text(text) => Some(text.text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        _ => None,
    }
}

fn system_time_millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// scope runtime
// ---------------------------------------------------------------------------

/// 单个 scope 的运行时：service + 冻结快照 + 权限 gate。
pub(crate) struct ScopeMemory {
    pub(crate) service: MemoryService,
    prompt: Mutex<MemorySession>,
    paths: ScopePaths,
    /// 权限 gate 的动态槽位。`Core::new` 时权限层可能还没启用（CLI
    /// `--permission-mode` 稍后才创建引擎），因此不能把 `None` 固化成 `DenyAllGate`。
    gate: Arc<PermissionGateSlot>,
}

/// 可在运行期注入 `SessionMemoryGate` 的 gate 包装。
struct PermissionGateSlot {
    inner: Mutex<GateState>,
}

#[derive(Clone)]
enum GateState {
    DenyUntilEngine,
    Engine(Arc<SessionMemoryGate>),
    Trusted,
}

impl GateState {
    fn resolve(&self, request: &WriteRequest) -> GateResolution {
        match self {
            Self::Engine(gate) => gate.resolve(request),
            state => {
                if let Err(reason) = validate_explicit_ids(&request.intents) {
                    return GateResolution::Denied { reason };
                }
                if matches!(state, Self::Trusted) {
                    GateResolution::Allowed
                } else {
                    GateResolution::Denied {
                        reason: "memory writes require the permission layer to be enabled"
                            .to_string(),
                    }
                }
            }
        }
    }
}

impl MemoryWriteGate for PermissionGateSlot {
    fn authorize(&self, request: &WriteRequest) -> MemoryResult<()> {
        let state = lock(&self.inner).clone();
        match state {
            GateState::Engine(gate) => gate.authorize(request),
            state => state.resolve(request).into_result(),
        }
    }
}

impl ScopeMemory {
    fn new(
        paths: ScopePaths,
        config: &MemoryConfig,
        writes: &MemoryWritePolicy,
        permissions: Option<Arc<PermissionEngine>>,
        permissions_disabled: bool,
        cwd: &str,
    ) -> MemoryResult<Self> {
        let store = kiana_memory::MemoryStore::open(paths.clone(), config.clone())?;
        let state = if permissions_disabled {
            GateState::Trusted
        } else {
            GateState::DenyUntilEngine
        };
        let gate = Arc::new(PermissionGateSlot {
            inner: Mutex::new(state),
        });
        let service = MemoryService::new(store, Arc::clone(&gate) as Arc<dyn MemoryWriteGate>);
        let session = MemorySession::load(service.clone())?;
        let scope = Self {
            service,
            prompt: Mutex::new(session),
            paths,
            gate,
        };
        if let Some(engine) = permissions {
            scope.enable_permission_gate(engine, cwd, writes);
        }
        Ok(scope)
    }

    /// 当前权限 gate（未启用时 `None`）。
    fn gate(&self) -> Option<Arc<SessionMemoryGate>> {
        match &*lock(&self.gate.inner) {
            GateState::Engine(gate) => Some(Arc::clone(gate)),
            _ => None,
        }
    }

    /// 权限引擎在会话构造之后才创建时（CLI `--permission-mode`），补上门禁。
    fn enable_permission_gate(
        &self,
        engine: Arc<PermissionEngine>,
        cwd: &str,
        writes: &MemoryWritePolicy,
    ) {
        let mut slot = lock(&self.gate.inner);
        if matches!(*slot, GateState::DenyUntilEngine) {
            *slot = GateState::Engine(Arc::new(SessionMemoryGate {
                engine,
                cwd: PathBuf::from(cwd),
                paths: self.paths.clone(),
                writes: writes.clone(),
                approved: Mutex::new(Vec::new()),
                session_approvals: Mutex::new(Vec::new()),
            }));
        }
    }

    fn prompt_section(&self) -> Option<String> {
        lock(&self.prompt).visible_prompt_index().ok().flatten()
    }

    fn after_compaction(&self) -> MemoryResult<SnapshotChange> {
        lock(&self.prompt).after_compaction()
    }
}

/// 一个 scope 的预检查结果。
enum GateResolution {
    /// 权限层和记忆写策略允许。
    Allowed,
    /// 需要交互式审批。
    NeedsApproval { reason: String },
    /// 拒绝。
    Denied { reason: String },
}

impl GateResolution {
    fn into_result(self) -> MemoryResult<()> {
        match self {
            Self::Allowed => Ok(()),
            Self::Denied { reason } => Err(MemoryError::PermissionDenied { reason }),
            Self::NeedsApproval { reason } => Err(MemoryError::PermissionDenied {
                reason: format!(
                    "{reason} (interactive memory approval is required and was not completed)"
                ),
            }),
        }
    }
}

/// 会话级记忆运行时：project + user 两个 scope + 冻结快照 + 召回/模型状态。
pub(crate) struct SessionMemory {
    project: Option<ScopeMemory>,
    user: Option<ScopeMemory>,
    recall: Mutex<RecallSession>,
    config: MemoryConfig,
    writes: MemoryWritePolicy,
    cwd: String,
    model: Mutex<Option<Arc<dyn MemoryModelBridge>>>,
    session_source: SessionFileSource,
    last_extraction: Mutex<Option<ExtractionOutcome>>,
    /// 关掉记忆时用它停掉还在跑的后台提取。
    extraction_stop: tokio_util::sync::CancellationToken,
    last_saved: Mutex<Option<LastSaveRecord>>,
    recently_used: Mutex<Vec<String>>,
    history: Mutex<Option<history::Pending>>,
    preview: Mutex<Option<preview::Pending>>,
}

pub(crate) struct LastSaveRecord {
    pub label: String,
    pub items: Vec<UndoItem>,
}

pub(crate) struct UndoItem {
    pub scope: MemoryScope,
    pub id: Option<String>,
    pub name: String,
    pub previous: Option<MemoryEntryDraft>,
}

impl SessionMemory {
    /// 构造并加载 load-time 快照。`enabled == false` 时返回 `Ok(None)`。
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Retain the explicit wiring constructor")
    )]
    pub(crate) fn new(
        options: &MemoryWiringOptions,
        cwd: &str,
        permissions: Option<Arc<PermissionEngine>>,
        permissions_disabled: bool,
        project_trusted: bool,
    ) -> MemoryResult<Option<Arc<Self>>> {
        let config = MemoryConfig {
            auto_extract: options.auto_extract,
            ..MemoryConfig::default()
        };
        Self::new_with_config(
            options,
            &config,
            &MemoryWritePolicy::default(),
            cwd,
            permissions,
            permissions_disabled,
            project_trusted,
        )
    }

    /// 使用已解析的配置加载会话记忆，允许默认项目根目录。
    pub fn new_resolved(
        resolution: &MemoryResolution,
        cwd: &str,
        permissions: Option<Arc<PermissionEngine>>,
        permissions_disabled: bool,
    ) -> Result<Option<Arc<Self>>, String> {
        Self::new_resolved_with_project_trust(
            resolution,
            cwd,
            permissions,
            permissions_disabled,
            true,
        )
    }

    pub(crate) fn new_resolved_with_project_trust(
        resolution: &MemoryResolution,
        cwd: &str,
        permissions: Option<Arc<PermissionEngine>>,
        permissions_disabled: bool,
        project_trusted: bool,
    ) -> Result<Option<Arc<Self>>, String> {
        Self::new_with_config(
            &resolution.options,
            &resolution.config,
            &resolution.writes,
            cwd,
            permissions,
            permissions_disabled,
            project_trusted,
        )
        .map_err(|error| error.to_string())
    }

    fn new_with_config(
        options: &MemoryWiringOptions,
        config: &MemoryConfig,
        writes: &MemoryWritePolicy,
        cwd: &str,
        permissions: Option<Arc<PermissionEngine>>,
        permissions_disabled: bool,
        project_trusted: bool,
    ) -> MemoryResult<Option<Arc<Self>>> {
        if !options.enabled {
            return Ok(None);
        }
        let paths = match &options.root {
            Some(root) => Some(ScopePaths::at_root(MemoryScope::Project, root.clone())),
            None => project_trusted.then(|| ScopePaths::project_at(cwd)),
        };
        let project = paths
            .map(|paths| {
                ScopeMemory::new(
                    paths,
                    config,
                    writes,
                    permissions.clone(),
                    permissions_disabled,
                    cwd,
                )
            })
            .transpose()?;
        let user = if options.user_scope {
            let user_paths = match &options.user_root {
                Some(root) => Some(ScopePaths::at_root(MemoryScope::User, root.clone())),
                None => ScopePaths::user_default(),
            };
            match user_paths {
                Some(user_paths) => match ScopeMemory::new(
                    user_paths,
                    config,
                    writes,
                    permissions.clone(),
                    permissions_disabled,
                    cwd,
                ) {
                    Ok(scope) => Some(scope),
                    Err(error) => {
                        // 显式给了 user_root 说明调用方要求该 scope；失败必须可见。
                        if options.user_root.is_some() {
                            return Err(error);
                        }
                        // 默认 home 不可写时仍保留 project 记忆能力。
                        None
                    }
                },
                None => None,
            }
        } else {
            None
        };
        if project.is_none() && user.is_none() {
            return Ok(None);
        }
        let session_dir = match &options.session_dir {
            Some(dir) => dir.clone(),
            None => session_dir_default(cwd),
        };
        Ok(Some(Arc::new(Self {
            project,
            user,
            recall: Mutex::new(RecallSession::new().with_workspace(cwd)),
            config: config.clone(),
            writes: writes.clone(),
            cwd: cwd.to_string(),
            model: Mutex::new(None),
            session_source: SessionFileSource::new(session_dir, Some(cwd.to_string())),
            last_extraction: Mutex::new(None),
            extraction_stop: tokio_util::sync::CancellationToken::new(),
            last_saved: Mutex::new(None),
            recently_used: Mutex::new(Vec::new()),
            history: Mutex::new(None),
            preview: Mutex::new(None),
        })))
    }

    /// 注入 side query 桥（生产由 `Core::initialize_memory_runtime` 调用）。
    pub(crate) fn set_model_bridge(&self, bridge: Arc<dyn MemoryModelBridge>) {
        *lock(&self.model) = Some(bridge);
    }

    /// 是否已经接上模型 side query。
    pub(crate) fn has_model_bridge(&self) -> bool {
        lock(&self.model).is_some()
    }

    pub(crate) fn scope(&self, scope: MemoryScope) -> MemoryResult<&ScopeMemory> {
        let memory = match scope {
            MemoryScope::Project => &self.project,
            MemoryScope::User => &self.user,
        };
        memory.as_ref().ok_or_else(|| {
            MemoryError::InvalidArgument(format!(
                "{} memory scope is not available in this session",
                scope.as_str()
            ))
        })
    }

    /// 当前快照的索引与摘要；两个 scope 都有条目时分别加标题。
    pub(crate) fn system_prompt_index(&self) -> Option<String> {
        let project = self.project.as_ref().and_then(ScopeMemory::prompt_section);
        let user = self.user.as_ref().and_then(ScopeMemory::prompt_section);
        match (user, project) {
            (Some(user), Some(project)) => Some(format!(
                "## User memory\n{user}\n\n## Project memory\n{project}"
            )),
            (Some(user), None) => Some(user),
            (None, Some(project)) => Some(project),
            (None, None) => None,
        }
    }

    /// 压缩提交成功后重新加载两个 scope 的快照。
    pub(crate) fn after_compaction(&self) -> MemoryResult<SnapshotChange> {
        let mut combined = SnapshotChange {
            previous_revision: 0,
            new_revision: 0,
            changed: false,
        };
        for scope in self.project.iter().chain(self.user.iter()) {
            let change = scope.after_compaction()?;
            combined.previous_revision += change.previous_revision;
            combined.new_revision += change.new_revision;
            combined.changed |= change.changed;
        }
        Ok(combined)
    }

    /// 合并两个 scope 的 manifest：project 优先，同名/同 id 去重。
    fn merged_manifest(&self) -> MemoryResult<Manifest> {
        let project = match &self.project {
            Some(project) => project.service.store().scan_manifest()?,
            None => Manifest::default(),
        };
        let user = match &self.user {
            Some(user) => Some(user.service.store().scan_manifest()?),
            None => None,
        };
        let mut ids: HashSet<String> = HashSet::new();
        let mut names: HashSet<String> = HashSet::new();
        let mut merged = Vec::new();
        let mut scanned_files = project.scanned_files;
        let mut read_files = project.read_files;
        let mut truncated = project.truncated;
        let mut errors = project.errors.clone();
        for entry in project.entries {
            ids.insert(entry.id.clone());
            names.insert(entry.name.clone());
            merged.push(entry);
        }
        if let Some(user) = user {
            scanned_files += user.scanned_files;
            read_files += user.read_files;
            truncated |= user.truncated;
            errors.extend(user.errors);
            for entry in user.entries {
                if ids.contains(&entry.id) || names.contains(&entry.name) {
                    continue;
                }
                ids.insert(entry.id.clone());
                names.insert(entry.name.clone());
                merged.push(entry);
            }
        }
        Ok(Manifest {
            entries: merged,
            scanned_files,
            read_files,
            truncated,
            errors,
        })
    }

    /// 每轮召回。返回一条 `<memory-context>` user 消息正文；摘要和召回结果均为空时为 `None`。
    pub(crate) async fn recall(&self, query: &str) -> Option<String> {
        let mut sections = self.summary_sections();
        if let Some(message) = self
            .recall_report(query)
            .await
            .ok()
            .and_then(|report| report.message)
        {
            sections.push(message.content);
        }
        (!sections.is_empty()).then(|| sections.join("\n"))
    }

    /// 召回报告（诊断/测试）：生产同样走这里。
    pub(crate) async fn recall_report(&self, query: &str) -> MemoryResult<RecallReport> {
        if query.trim().is_empty() {
            return Ok(empty_recall_report());
        }
        let manifest = self.merged_manifest()?;
        let mut recall = lock(&self.recall).clone();
        let selector = lock(&self.model)
            .clone()
            .map(|bridge| ProviderMemorySelector { bridge });
        let report = recall
            .recall_from_manifest(
                manifest,
                query,
                selector
                    .as_ref()
                    .map(|selector| selector as &dyn MemorySelector),
                &self.config.recall,
            )
            .await?;
        if !report.selected.is_empty() {
            let mut recent = lock(&self.recently_used);
            for item in &report.selected {
                recent.retain(|name| name != &item.name);
                recent.push(item.name.clone());
            }
            let overflow = recent.len().saturating_sub(12);
            recent.drain(..overflow);
        }
        *lock(&self.recall) = recall;
        Ok(report)
    }

    /// 权限引擎在会话构造之后才创建时，为两个 scope 补上写入门禁。
    pub(crate) fn enable_permission_gate(&self, engine: Arc<PermissionEngine>, cwd: &str) {
        for scope in self.project.iter().chain(self.user.iter()) {
            scope.enable_permission_gate(Arc::clone(&engine), cwd, &self.writes);
        }
    }

    /// 压缩后允许重新召回（`RecallSession` 已注入集合清空）。
    pub(crate) fn reset_recall(&self) {
        lock(&self.recall).reset();
    }

    /// 显式预批准一次写入（供交互式审批在上层完成后的 token 登记）。
    pub(crate) fn approve_write(&self, request: &WriteRequest) {
        if let Ok(scope) = self.scope(request.scope)
            && let Some(gate) = scope.gate()
        {
            lock(&gate.approved).push(request.clone());
        }
    }

    /// 工具/审批层唯一的写入口。
    pub(crate) fn apply(
        &self,
        scope: MemoryScope,
        batch: WriteBatch,
        source: WriteSource,
    ) -> MemoryResult<WriteReport> {
        let undo = approval::capture_undo(self, scope, &batch);
        let label = approval::batch_label(&batch);
        let report = self.scope(scope)?.service.apply(batch, source)?;
        if source != WriteSource::Extraction {
            *lock(&self.last_saved) = Some(LastSaveRecord { label, items: undo });
        }
        self.reset_recall();
        let _ = self.after_compaction();
        Ok(report)
    }

    /// 计算一次写入的权限请求与预检查结果（工具层在弹审批卡前调用）。
    fn write_authorization(
        &self,
        scope: MemoryScope,
        batch: &WriteBatch,
        source: WriteSource,
    ) -> MemoryResult<(WriteRequest, GateResolution)> {
        let memory = self.scope(scope)?;
        let request = memory.service.authorization_request(batch, source);
        let state = lock(&memory.gate.inner).clone();
        let authorization = state.resolve(&request);
        Ok((request, authorization))
    }

    /// 遗忘入口（工具调用使用 `WriteSource::Tool`）。
    pub(crate) fn forget(
        &self,
        scope: MemoryScope,
        id: &str,
        reason: &str,
        source: WriteSource,
    ) -> MemoryResult<ForgetReport> {
        self.forget_reviewed(scope, id, reason, source, None)
    }

    /// Refresh only the scope the user selected. The local inspection flow
    /// supplies the digest from the search result through the approval screen.
    pub(crate) fn forget_reviewed(
        &self,
        scope: MemoryScope,
        id: &str,
        reason: &str,
        source: WriteSource,
        digest: Option<&str>,
    ) -> MemoryResult<ForgetReport> {
        let scope = self.scope(scope)?;
        let report = match digest {
            Some(digest) => {
                scope
                    .service
                    .forget_if_unchanged(id, digest, reason, now_millis(), source)?
            }
            None => scope.service.forget(id, reason, now_millis(), source)?,
        };
        self.reset_recall();
        // The write has committed. A transient refresh error must not report
        // failure of the already completed deletion.
        let _ = scope.after_compaction();
        Ok(report)
    }

    /// 读取条目（工具 list/replace 解析 id 用）。
    pub(crate) fn list_entries(&self, scope: MemoryScope) -> MemoryResult<Vec<MemoryEntry>> {
        self.scope(scope)?.service.store().list_entries()
    }

    /// 当前会话是否加载了指定 scope。
    pub(crate) fn has_scope(&self, scope: MemoryScope) -> bool {
        self.scope(scope).is_ok()
    }

    /// 审计记录（管理面和诊断）。
    pub(crate) fn audit(&self, scope: MemoryScope) -> MemoryResult<Vec<kiana_memory::AuditRecord>> {
        read_audit(&self.scope(scope)?.paths.audit_path)
    }

    /// 是否配置了后台自动抽取。
    pub(crate) fn auto_extract(&self) -> bool {
        self.project.is_some() && self.config.auto_extract
    }

    /// 最近一次后台抽取结果（管理面和诊断）。
    pub(crate) fn last_extraction(&self) -> Option<ExtractionOutcome> {
        lock(&self.last_extraction).clone()
    }

    /// 在后台运行一次抽取；调用方通常是 `Core` 的会话启动路径。
    pub(crate) fn spawn_background_extraction(
        self: &Arc<Self>,
        current_session_id: Option<String>,
    ) {
        if !self.auto_extract() || !self.has_model_bridge() {
            return;
        }
        let memory = Arc::clone(self);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let extraction = memory.run_extraction(current_session_id.as_deref());
                let Some(outcome) = memory.extraction_stop.run_until_cancelled(extraction).await
                else {
                    return;
                };
                match outcome {
                    Ok(outcome) => *lock(&memory.last_extraction) = Some(outcome),
                    Err(error) => {
                        *lock(&memory.last_extraction) = Some(ExtractionOutcome {
                            status: kiana_memory::ExtractionStatus::Failed,
                            sessions_seen: 0,
                            sessions_processed: 0,
                            entries_written: 0,
                            unmerged_updates: 0,
                            bytes_written: 0,
                            skipped: Vec::new(),
                            errors: vec![error.to_string()],
                            revision: None,
                            watermark_ms: 0,
                        });
                    }
                }
            });
        }
    }

    /// 停掉还在跑的后台提取：不再请求模型，也不再写入。
    pub(crate) fn stop_background_extraction(&self) {
        self.extraction_stop.cancel();
    }

    /// 用当前时间运行一次抽取（生产入口）。
    pub(crate) async fn run_extraction(
        &self,
        current_session_id: Option<&str>,
    ) -> MemoryResult<ExtractionOutcome> {
        self.run_extraction_at(now_millis(), current_session_id, &NoHooks)
            .await
    }

    /// 注入时钟/hook 的抽取入口（测试与复用）。
    pub(crate) async fn run_extraction_at(
        &self,
        now_ms: u64,
        current_session_id: Option<&str>,
        hooks: &dyn ExtractionHooks,
    ) -> MemoryResult<ExtractionOutcome> {
        let Some(project) = self.project.as_ref().filter(|_| self.config.auto_extract) else {
            return Ok(ExtractionOutcome {
                status: kiana_memory::ExtractionStatus::SkippedDisabled,
                sessions_seen: 0,
                sessions_processed: 0,
                entries_written: 0,
                unmerged_updates: 0,
                bytes_written: 0,
                skipped: Vec::new(),
                errors: Vec::new(),
                revision: None,
                watermark_ms: 0,
            });
        };
        let bridge = lock(&self.model).clone().ok_or_else(|| {
            MemoryError::Provider("memory extraction requires a model bridge".to_string())
        })?;
        let state: Arc<dyn ExtractionStateStore> = Arc::new(FileExtractionStore::for_scope(
            &project.paths,
            self.config.lock_timeout,
        ));
        let decisions = admission::Decisions::default();
        let extractor = ProviderPhase1Extractor {
            decisions: decisions.clone(),
            bridge: Arc::clone(&bridge),
        };
        let consolidator = ProviderPhase2Consolidator {
            bridge,
            decisions: decisions.clone(),
        };
        let mut job = ExtractionJob::new(
            &project.service,
            state,
            &self.session_source,
            &extractor,
            &consolidator,
            &self.config,
        );
        job.current_session_id = current_session_id.map(str::to_string);
        job.hooks = hooks;
        let mut outcome = job.run_at(now_ms).await?;
        admission::report(&decisions, &mut outcome);
        Ok(outcome)
    }
}

fn empty_recall_report() -> RecallReport {
    RecallReport {
        strategy: kiana_memory::RecallStrategy::None,
        selected: Vec::new(),
        dropped: Vec::new(),
        fallback_reason: None,
        message: None,
        tokens_estimated: 0,
        manifest_count: 0,
        surfaced_count: 0,
        manifest_truncated: false,
    }
}

/// 默认 persisted session 目录：与 `SessionManager` 的 `<agentDir>/sessions/--<cwd>--`
/// 布局一致。
fn session_dir_default(cwd: &str) -> PathBuf {
    let agent_dir = kiana_core::config::get_agent_dir();
    PathBuf::from(kiana_session_core::get_default_session_dir_path(
        cwd,
        &agent_dir.to_string_lossy(),
    ))
}

impl std::fmt::Debug for SessionMemory {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionMemory")
            .field("cwd", &self.cwd)
            .field("auto_extract", &self.config.auto_extract)
            .field("user_scope", &self.user.is_some())
            .finish_non_exhaustive()
    }
}

// ---------------------------------------------------------------------------
// permission gate
// ---------------------------------------------------------------------------

fn validate_explicit_ids(intents: &[WriteIntent]) -> Result<(), String> {
    for id in intents.iter().filter_map(|intent| intent.id.as_deref()) {
        if !kiana_memory::is_valid_id(id) {
            return Err(format!("invalid memory entry id: {id}"));
        }
    }
    Ok(())
}

/// 检查各写入意图，再按来源和会话审批处理引擎返回的 `Ask`。
struct SessionMemoryGate {
    engine: Arc<PermissionEngine>,
    cwd: PathBuf,
    paths: ScopePaths,
    writes: MemoryWritePolicy,
    approved: Mutex<Vec<WriteRequest>>,
    session_approvals: Mutex<Vec<(MemoryScope, WriteSource)>>,
}

impl SessionMemoryGate {
    fn record_session_approval(&self, scope: MemoryScope, source: WriteSource) {
        let mut approvals = lock(&self.session_approvals);
        if !approvals.contains(&(scope, source)) {
            approvals.push((scope, source));
        }
    }

    fn resolve(&self, request: &WriteRequest) -> GateResolution {
        if let Err(reason) = validate_explicit_ids(&request.intents) {
            return GateResolution::Denied { reason };
        }
        let mut first_ask = None;
        for intent in &request.intents {
            let path = match &intent.id {
                Some(id) => {
                    let path = self.paths.entry_path(id);
                    if !path.starts_with(&self.paths.topics_dir) {
                        return GateResolution::Denied {
                            reason: format!("invalid memory entry id: {id}"),
                        };
                    }
                    path
                }
                None => self.paths.topics_dir.clone(),
            };
            let permission = PermissionRequest {
                tool_name: "memory".to_string(),
                action: ActionKind::Write,
                cwd: self.cwd.clone(),
                paths: vec![path],
                read_paths: Vec::new(),
                hosts: Vec::new(),
                command: None,
                command_tokens: Vec::new(),
                shell: None,
                network: false,
                simple_command: true,
                analysis_incomplete: false,
                args: json!({
                    "scope": request.scope.as_str(),
                    "op": intent.kind.as_str(),
                    "name": intent.name,
                }),
                builtin: false,
                remote: false,
                reason: Some("memory write".to_string()),
            };
            match self.engine.evaluate(&permission) {
                PermissionDecision::Allow { .. } => {}
                PermissionDecision::Deny { reason } => {
                    return GateResolution::Denied { reason };
                }
                PermissionDecision::Ask { reason, .. } => {
                    first_ask.get_or_insert(reason);
                }
            }
        }
        let Some(reason) = first_ask else {
            return GateResolution::Allowed;
        };
        let source = request.source;
        if (source == WriteSource::Extraction && self.writes.auto_approve_extraction)
            || (source == WriteSource::Tool && self.writes.auto_approve_tool)
            || !self.writes.require_approval
            || lock(&self.session_approvals).contains(&(request.scope, source))
            || source == WriteSource::Approval
        {
            GateResolution::Allowed
        } else {
            GateResolution::NeedsApproval { reason }
        }
    }
}

impl MemoryWriteGate for SessionMemoryGate {
    fn authorize(&self, request: &WriteRequest) -> MemoryResult<()> {
        let resolution = self.resolve(request);
        let exact_approval = {
            let mut approved = lock(&self.approved);
            approved
                .iter()
                .position(|entry| entry == request)
                .map(|index| approved.remove(index))
        };
        if matches!(resolution, GateResolution::NeedsApproval { .. }) && exact_approval.is_some() {
            return Ok(());
        }
        resolution.into_result()
    }
}

/// 构造模型可见的 `memory` 工具。
pub(crate) fn memory_tool_definition(memory: Arc<SessionMemory>) -> ToolDefinition {
    ToolDefinition {
        name: "memory".to_string(),
        label: "Memory".to_string(),
        description: "Manage persistent memory. Project scope is <cwd>/.kiana/memory and user \
                      scope is ~/.kiana/memory. Use add/replace/remove/patch to update memories, \
                      forget to delete, and list to inspect them."
            .to_string(),
        prompt_snippet: Some(
            "Persist durable user feedback and project facts across sessions.".to_string(),
        ),
        prompt_guidelines: Some(vec![
            "Do not store secrets, transient task state, or conversation transcripts in memory."
                .to_string(),
            "Use target=user for cross-project preferences and target=project for repository facts."
                .to_string(),
            "feedback/project memories must include a rule/fact line plus `Why:` and `How to apply:`."
                .to_string(),
            "Never claim that you remembered or saved something (e.g. say \"已记住\") unless the memory tool just returned a successful write receipt in this turn."
                .to_string(),
        ]),
        parameters: memory_tool_schema(),
        constrained_sampling: None,
        #[cfg(feature = "tui")]
        render_shell: None,
        prepare_arguments: None,
        output_schema: None,
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        default_active: Some(true),
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(MemoryToolExecute { memory }),
        #[cfg(feature = "tui")]
        render_call: None,
        #[cfg(feature = "tui")]
        render_result: None,
    }
}

fn memory_tool_schema() -> JsonValue {
    json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "enum": ["add", "replace", "remove", "patch", "forget", "list", "batch"],
                "description": "Operation to perform: add, replace, remove, patch, forget, list, or batch."
            },
            "target": {
                "type": "string",
                "enum": ["project", "user"],
                "default": "project",
                "description": "Memory scope: project for this repository, or user for cross-project preferences. Defaults to project."
            },
            "id": { "type": "string", "description": "Entry id for replace, remove, patch, forget, or batch operations. Provide id or name." },
            "name": { "type": "string", "description": "Unique entry name for add or replace, or a lookup key when id is omitted." },
            "description": { "type": "string", "description": "One-line summary shown in memory lists and system prompts." },
            "type": {
                "type": "string",
                "enum": ["user", "feedback", "project", "reference"],
                "description": "Memory kind: user, feedback, project, or reference. Defaults to project."
            },
            "body": { "type": "string", "description": "Full memory content. feedback and project entries need a rule or fact line plus Why: and How to apply: lines." },
            "old_text": { "type": "string", "description": "Exact existing text to replace for patch." },
            "new_text": { "type": "string", "description": "Replacement text for patch." },
            "reason": { "type": "string", "description": "Short reason recorded when forgetting an entry." },
            "operations": {
                "type": "array",
                "description": "For batch: ordered operations, each with action plus the fields that action needs (add, replace, remove, or patch).",
                "items": { "type": "object", "description": "One memory operation with action and its fields." }
            }
        },
        "required": ["action"],
        "additionalProperties": false
    })
}

struct MemoryToolExecute {
    memory: Arc<SessionMemory>,
}

impl ToolDefinitionExecute for MemoryToolExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: JsonValue,
        signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
        ctx: Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
    ) -> kiana_ext_api::BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            self.run_with_ui(params, ctx, signal.cloned())
                .await
                .map(text_result)
                .map_err(|error| AgentToolError {
                    message: error.to_string(),
                    name: None,
                    stack: None,
                })
        })
    }
}

impl MemoryToolExecute {
    async fn run_with_ui(
        &self,
        params: JsonValue,
        ctx: Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
        signal: Option<tokio_util::sync::CancellationToken>,
    ) -> MemoryResult<String> {
        let target = params
            .get("target")
            .and_then(JsonValue::as_str)
            .unwrap_or("project");
        let scope = match target {
            "project" => MemoryScope::Project,
            "user" => MemoryScope::User,
            other => {
                return Err(MemoryError::InvalidArgument(format!(
                    "unknown memory target `{other}`"
                )));
            }
        };
        let action = params
            .get("action")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| MemoryError::InvalidArgument("missing `action`".to_string()))?;
        match action {
            "list" => {
                let entries = self.memory.list_entries(scope)?;
                let mut lines = Vec::with_capacity(entries.len());
                for entry in entries.into_iter().filter(|entry| {
                    !entry.is_withheld_at(now_millis()) && !entry.requires_reverification
                }) {
                    lines.push(format!(
                        "- [{}]({}) — {} ({})",
                        entry.name,
                        entry.id,
                        entry.description,
                        entry.mtype.as_str()
                    ));
                }
                if lines.is_empty() {
                    Ok(format!("No memories stored for target `{target}`."))
                } else {
                    Ok(lines.join("\n"))
                }
            }
            "add" => {
                let draft = self.draft_from(&params)?;
                let report = self
                    .apply_tool(
                        scope,
                        WriteBatch::new().add(draft),
                        WriteSource::Tool,
                        &ctx,
                        signal.clone(),
                    )
                    .await?;
                Ok(format_report(&report))
            }
            "replace" => {
                let id = self.resolve_id(scope, &params)?;
                let draft = self.draft_from(&params)?;
                let report = self
                    .apply_tool(
                        scope,
                        WriteBatch::new().replace(id, draft),
                        WriteSource::Tool,
                        &ctx,
                        signal.clone(),
                    )
                    .await?;
                Ok(format_report(&report))
            }
            "remove" => {
                let id = self.resolve_id(scope, &params)?;
                let report = self
                    .apply_tool(
                        scope,
                        WriteBatch::new().remove(id),
                        WriteSource::Tool,
                        &ctx,
                        signal.clone(),
                    )
                    .await?;
                Ok(format_report(&report))
            }
            "patch" => {
                let id = self.resolve_id(scope, &params)?;
                let old_text = params
                    .get("old_text")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| {
                        MemoryError::InvalidArgument("missing `old_text`".to_string())
                    })?;
                let new_text = params
                    .get("new_text")
                    .and_then(JsonValue::as_str)
                    .ok_or_else(|| {
                        MemoryError::InvalidArgument("missing `new_text`".to_string())
                    })?;
                let report = self
                    .apply_tool(
                        scope,
                        WriteBatch::new().patch(id, old_text, new_text),
                        WriteSource::Tool,
                        &ctx,
                        signal.clone(),
                    )
                    .await?;
                Ok(format_report(&report))
            }
            "forget" => {
                let id = self.resolve_id(scope, &params)?;
                let reason = params
                    .get("reason")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("forgotten by tool call");
                let source = WriteSource::Tool;
                let (request, authorization) = self.memory.write_authorization(
                    scope,
                    &WriteBatch::new().remove(&id),
                    source,
                )?;
                self.approve_if_needed(&request, authorization, &ctx)
                    .await?;
                let report = self.memory.forget(scope, &id, reason, source)?;
                Ok(format_forget(scope, &report))
            }
            "batch" => self.run_batch(scope, &params, &ctx, signal).await,
            other => Err(MemoryError::InvalidArgument(format!(
                "unsupported memory action `{other}`"
            ))),
        }
    }

    async fn run_batch(
        &self,
        scope: MemoryScope,
        params: &JsonValue,
        ctx: &Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
        signal: Option<tokio_util::sync::CancellationToken>,
    ) -> MemoryResult<String> {
        let operations = params
            .get("operations")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| {
                MemoryError::InvalidArgument("missing `operations` array".to_string())
            })?;
        let mut batch = WriteBatch::new();
        for operation in operations {
            let action = operation
                .get("action")
                .and_then(JsonValue::as_str)
                .ok_or_else(|| {
                    MemoryError::InvalidArgument("each operation needs an `action`".to_string())
                })?;
            batch = match action {
                "add" => batch.add(self.draft_from(operation)?),
                "replace" => {
                    let id = self.resolve_id(scope, operation)?;
                    batch.replace(id, self.draft_from(operation)?)
                }
                "remove" => {
                    let id = self.resolve_id(scope, operation)?;
                    batch.remove(id)
                }
                "patch" => {
                    let id = self.resolve_id(scope, operation)?;
                    let old_text = operation
                        .get("old_text")
                        .and_then(JsonValue::as_str)
                        .ok_or_else(|| {
                            MemoryError::InvalidArgument("missing `old_text`".to_string())
                        })?;
                    let new_text = operation
                        .get("new_text")
                        .and_then(JsonValue::as_str)
                        .ok_or_else(|| {
                            MemoryError::InvalidArgument("missing `new_text`".to_string())
                        })?;
                    batch.patch(id, old_text, new_text)
                }
                other => {
                    return Err(MemoryError::InvalidArgument(format!(
                        "unsupported batch action `{other}`"
                    )));
                }
            };
        }
        let report = self
            .apply_tool(scope, batch, WriteSource::Tool, ctx, signal)
            .await?;
        Ok(format_report(&report))
    }

    /// 权限预检查 + （必要时）per-tool 审批卡 + 应用。
    async fn apply_tool(
        &self,
        scope: MemoryScope,
        mut batch: WriteBatch,
        source: WriteSource,
        ctx: &Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
        signal: Option<tokio_util::sync::CancellationToken>,
    ) -> MemoryResult<WriteReport> {
        self.approve_batch(scope, &mut batch, source, ctx, signal)
            .await?;
        self.memory.apply(scope, batch, source)
    }

    async fn approve_if_needed(
        &self,
        request: &WriteRequest,
        authorization: GateResolution,
        ctx: &Arc<dyn kiana_ext_api::types::ExtensionToolContextApi>,
    ) -> MemoryResult<()> {
        match authorization {
            GateResolution::Allowed => Ok(()),
            GateResolution::Denied { reason } => Err(MemoryError::PermissionDenied { reason }),
            GateResolution::NeedsApproval { reason } => {
                let card = PermissionCardRequest {
                    tool_name: "memory".to_string(),
                    builtin: false,
                    args: json!({
                        "scope": request.scope.as_str(),
                        "source": request.source.as_str(),
                        "intents": request.intents.iter().map(|intent| json!({
                            "op": intent.kind.as_str(),
                            "id": intent.id,
                            "name": intent.name,
                        })).collect::<Vec<_>>(),
                    }),
                    cwd: self.memory.cwd.clone(),
                    decision_reason: reason,
                    always_scopes: if self.memory.writes.remember_approval {
                        vec![PermissionScopeKind::Session]
                    } else {
                        Vec::new()
                    },
                    dangerous: false,
                    read_directory: None,
                    read_mentioned: false,
                };
                let ctx = Arc::clone(ctx);
                let choice = crate::agent_session::run_on_session_thread(async move {
                    if ctx.has_ui() {
                        ctx.ui().permission_card(card).await
                    } else {
                        None
                    }
                })
                .await
                .flatten();
                match choice {
                    Some(PermissionCardChoice::AllowOnce) => {
                        self.memory.approve_write(request);
                        Ok(())
                    }
                    Some(PermissionCardChoice::AllowAlways(scope)) => {
                        if scope != PermissionScopeKind::Session {
                            log(Warn, "memory", &format!("Limited {scope:?} approval to session"));
                        }
                        if let Some(gate) = self.memory.scope(request.scope)?.gate() {
                            gate.record_session_approval(request.scope, request.source);
                        }
                        self.memory.approve_write(request);
                        Ok(())
                    }
                    Some(PermissionCardChoice::Reject { reason }) => {
                        Err(MemoryError::PermissionDenied {
                            reason: reason
                                .unwrap_or_else(|| "memory approval was cancelled".to_string()),
                        })
                    }
                    None
                    | Some(
                        PermissionCardChoice::AllowSessionPrefix(_)
                        | PermissionCardChoice::AllowReadDirectory,
                    ) => Err(MemoryError::PermissionDenied {
                        reason: "memory write requires interactive approval, but no UI is available; allow this source via memory.writes.autoApproveSources or disable memory.writes.requireApproval".to_string(),
                    }),
                }
            }
        }
    }

    fn draft_from(&self, params: &JsonValue) -> MemoryResult<MemoryEntryDraft> {
        let name = params
            .get("name")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| MemoryError::InvalidArgument("missing `name`".to_string()))?;
        let description = params
            .get("description")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| MemoryError::InvalidArgument("missing `description`".to_string()))?;
        let body = params
            .get("body")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| MemoryError::InvalidArgument("missing `body`".to_string()))?;
        let mtype = match params
            .get("type")
            .and_then(JsonValue::as_str)
            .unwrap_or("project")
        {
            "user" => MemoryType::User,
            "feedback" => MemoryType::Feedback,
            "project" => MemoryType::Project,
            "reference" => MemoryType::Reference,
            other => {
                return Err(MemoryError::InvalidArgument(format!(
                    "unknown memory type `{other}`"
                )));
            }
        };
        let draft = MemoryEntryDraft::new(name, description, mtype, body);
        draft.validate()?;
        if crate::memory_intent::contains_secret(name)
            || crate::memory_intent::contains_secret(description)
            || crate::memory_intent::contains_secret(body)
        {
            return Err(approval::secret_error());
        }
        Ok(draft)
    }

    fn resolve_id(&self, scope: MemoryScope, params: &JsonValue) -> MemoryResult<String> {
        if let Some(id) = params.get("id").and_then(JsonValue::as_str) {
            return Ok(id.to_string());
        }
        let name = params
            .get("name")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| {
                MemoryError::InvalidArgument(
                    "provide `id` or `name` to identify the entry".to_string(),
                )
            })?;
        let entries = self.memory.list_entries(scope)?;
        let matches: Vec<&MemoryEntry> =
            entries.iter().filter(|entry| entry.name == name).collect();
        match matches.as_slice() {
            [entry] => Ok(entry.id.clone()),
            [] => Err(MemoryError::EntryNotFound(name.to_string())),
            _ => Err(MemoryError::InvalidArgument(format!(
                "multiple memories named `{name}`; pass `id` instead"
            ))),
        }
    }
}

fn format_forget(scope: MemoryScope, report: &ForgetReport) -> String {
    let n = report.removed.len();
    let unit = if n == 1 { "entry" } else { "entries" };
    format!(
        "Forgot {n} {unit} in {} memory, including derived entries (revision {}). Other scopes were not checked.",
        scope.as_str(),
        report.revision
    )
}

fn format_report(report: &WriteReport) -> String {
    let names: Vec<&str> = report.applied.iter().map(|op| op.name.as_str()).collect();
    let receipt = if names.is_empty() {
        "已记住：记忆已更新（输入 /memory undo 可撤销）".to_string()
    } else {
        format!("已记住：{}（输入 /memory undo 可撤销）", names.join("、"))
    };
    format!(
        "Applied {} operation(s). revision={} usage={:.1}%\n{receipt}",
        report.applied.len(),
        report.revision,
        report.usage_ratio * 100.0
    )
}

/// 把工具结果包成 `AgentToolResult`（文本块）。
fn text_result(text: impl Into<String>) -> AgentToolResult<JsonValue> {
    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text: text.into(),
            text_signature: None,
        })],
        details: JsonValue::Null,
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

#[cfg(test)]
#[path = "memory_wiring_tests/recall.rs"]
mod recall_tests;

#[cfg(test)]
mod tests;
