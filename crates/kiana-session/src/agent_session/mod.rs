//! core/agent-session.ts（4458 行）：门面、钩子、队列、重试、压缩、bash、模型切换、工具注册表。
//!
//! TS 源：`packages/coding-agent/src/core/agent-session.ts`。实现按 TS 的成员顺序组织：
//! 解析辅助 → 公开类型 → 私有状态 → 构造与钩子安装 → 事件流 → prompt/队列 → 模型/thinking
//! → 压缩 → 扩展 → 重试 → bash → 树导航 → 统计/导出。
//!
//! # 并发形态
//!
//! `AgentSession` 是 `Arc<Core>` + 资源加载器的组合。`Core` 只含 `Send + Sync` 状态
//! （`agent` / `settings_manager` / `model_runtime` / `Mutex<SessionManager>` / 扩展 runner），
//! 所以安装在 [`Agent`] 上的钩子（要求 `Send + Sync`）可以持有它的 `Weak`。资源加载器
//! （`ResourceLoader` trait 没有 `Send + Sync` 约束）只由 `AgentSession` 自身持有，不进入钩子。
//!
//! 会话管理器的方法需要 `&mut self`，因此放在 `Mutex` 后面；所有临界区都是短同步段，
//! 绝不在 `.await` 期间持有。扩展派发（`runner.emit`）之前会先释放会话锁，避免扩展
//! handler 回调 `ctx.sendMessage` 时重入死锁（ARCHITECTURE §4.2）。
//!
//! # 职责边界
//!
//! 本文件把 [`AgentSessionConfig`] 中的 [`Agent`]、`SessionManager`、设置、模型运行时、
//! 工具定义与扩展 runner 组装成 [`AgentSession`]，并在 `Agent` 的各个钩子上安装会话层
//! 逻辑（工具调用扩展、turn 边界、压缩、上下文投影、消息持久化）。不负责的部分：
//! CLI/RPC 的输入输出（`agent_session_runtime` / `sdk` 及其上游）、会话文件格式
//! （`kiana-session-core`）、扩展的 JS 沙箱与事件派发实现（`kiana-extensions`）。
//!
//! # 一次 prompt 的执行流程
//!
//! 1. [`AgentSession::prompt`] 归一化图片、展开扩展命令 / skill 命令 / prompt 模板；
//!    流式期间按 `streamingBehavior` 进入 steering 或 follow-up 队列后直接返回。
//! 2. 非流式时检查模型与认证，进入 `prepare_run`：先对最后一条 assistant 消息做压缩
//!    检查，再派发 `before_agent_start`，组装本轮用户消息与本 turn 的系统提示增量。
//! 3. `start_run` 调 `agent.prompt_messages`，随后在循环里依次检查中止请求与持久化
//!    错误、执行 `handle_post_agent_run`（自动重试、溢出/阈值压缩）、派发
//!    `agent_before_settle` 边界，再调用 `agent.continue_()` 推进下一轮。
//! 4. 循环结束后冲刷待写入的 bash / custom 消息，派发 `agent_settled`，执行在该事件
//!    期间排队的动作，最后把第一个持久化错误作为 run 的错误返回。
//!
//! 循环的每一轮对应一个 agent turn；`AgentSession` 不自己驱动事件循环，而是通过
//! `install_agent_hooks` 安装到 `Agent` 上的回调被调用。
//!
//! # 主要内部结构
//!
//! - `Core`：全部 `Send + Sync` 的会话状态；每个字段的说明见结构体定义。
//! - `SessionSnapshot`：交给 `ExtensionRunner` 的实时只读会话视图；按 id 缓存泄漏的
//!   条目，避免每次读取都克隆整份会话。
//! - 线程本地注册表：`CORE_REGISTRY`（句柄 → `Weak<Core>`）、`RESOURCE_LOADERS`
//!   （`ResourceLoader` 没有 `Send + Sync` 约束，因此只能留在会话线程）与
//!   `BRIDGE_LOCAL`（把 `!Send` 的扩展派发桥回会话线程的常驻 `LocalSet`）。
//!
//! # 注意事项
//!
//! - `AgentListener` 与边界钩子都没有错误通道，持久化/压缩失败只能先记录到
//!   `Core::persistence_error`，再由 `start_run` 在 run 结束点返回；改动返回路径时
//!   必须保留这个约定，否则错误会被静默吞掉。
//! - 扩展的 `message_end` 替换在 TS 里是原地修改对象，Rust 用 `message_replacements`
//!   与 `nested_result_replacements` 两张表补齐可见性。`message_key` 决定消息身份，
//!   改动它会影响持久化、边界事件与重试判定。
//! - 公开事件（`AgentSessionEvent`）的字段顺序即 `JSON.stringify` 的键序，部分被
//!   RPC 契约锁定，不要在枚举里重排字段。
//!
//! # 阅读顺序
//!
//! 公开类型与事件 → [`AgentSessionError`] → `Core` 字段与 `install_agent_hooks` →
//! `handle_agent_event` → `start_run` 及其辅助函数 → 压缩/重试 → 工具注册表 →
//! `AgentSession` 的公开方法。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use crate::continuity::{
    ContinuityOptions, ContinuityRuntime, receipt_status, tool_result_text, written_paths_from_args,
};
use crate::memory_wiring::{
    MemoryModelBridge, MemoryWiringOptions, ProviderMemoryModel, SessionMemory,
};
use indexmap::{IndexMap, IndexSet};
use kiana_agent_core::agent::{Agent, AgentError, AgentListener, Subscription};
pub use kiana_agent_core::agent::{PendingMessageId, PendingMessageKind};
use kiana_agent_core::agent_loop::{RunToolCallOptions, run_tool_call};
use kiana_agent_core::context_report::{
    CondensationConfig, CondensationEvent, CondensationPhase, ContextReport, ContextReportOptions,
    build_context_report_with, observe_condensation,
};
use kiana_agent_core::types::{
    AfterToolCallContext, AfterToolCallResult, AgentContext, AgentEvent, AgentLoopTurnUpdate,
    AgentMessage, AgentTool, AgentToolCall, AgentToolCallOutcome, BeforeToolCallContext,
    BeforeToolCallResult, PrepareNextTurnContext, QueueMode, StreamFn,
};
use kiana_agent_core::{
    AgentRunCollector, ApiCallRecord, CompactionRecord, SessionSpan, SessionTelemetry,
    ToolCallRecord, ToolStatus, TurnTracker,
};
use kiana_ai::request_policy::{
    ProviderErrorClass, TypedProviderError, account_provider_usage,
    classify_provider_error_with_typed, precheck_input_with_defaults,
};
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Context, ImageContent, Message, Model,
    ModelThinkingLevel, ProviderEnv, ProviderHeaders, StopReason, SystemContent, SystemMessage,
    SystemRole, TextContent, TextKind, ToolResultMessage, TranscriptContext, Usage, UserContent,
    UserContentBlock, UserMessage, UserRole,
};
use kiana_ai::utils::overflow::{is_context_overflow, is_recoverable_length};
use kiana_ai::utils::retry::{
    RetryCallbacks, RetryPolicy, is_retryable_assistant_error, retry_delay_ms_js,
};
use kiana_ai::utils::text::{
    content_text_assistant, content_text_system, content_text_user, content_text_user_content,
};
use kiana_ai::utils::transcript::{
    get_current_system_message, get_current_tools, get_tool_state_changes, normalize_context,
};
use kiana_compaction::branch_summarization::{
    GenerateBranchSummaryOptions, collect_entries_for_branch_summary, generate_branch_summary,
};
use kiana_compaction::compaction::{
    CompactionPreparation, CompactionResult, CompactionSettings, calculate_context_tokens,
    estimate_context_tokens, estimate_projected_context_tokens, estimate_tokens,
    prepare_compaction_scoped, should_compact,
};
use kiana_compaction::fallback::{FallbackConfig, build_fallback_result};
use kiana_compaction::gate::{AttemptOutcome, CompactionGate};
use kiana_compaction::pipeline::{
    CompactModelOptions, HistorySnapshot as CompactionHistorySnapshot,
    compact_with_structured_template, prepare_with_pruning,
};
use kiana_compaction::pruning::{PruneConfig, PruneOutcome};
use kiana_compaction::recovery::{
    PlanRecovery, RecoveryBudget, RecoveryInput, build_recovery_attachment, collect_called_skills,
    collect_context_deltas,
};
use kiana_config::cache::warmer::{CacheWarmer, CacheWarmingStatus};
use kiana_config::models::registry::ModelRegistry;
use kiana_config::models::runtime::{ModelRuntime, ModelRuntimeAuthOverrides, ResolveModelOptions};
use kiana_config::settings::SettingsManager;
use kiana_config::settings::compaction::CompactionModelRef;
use kiana_config::settings::layers::{
    ConfigLayer, ConfigLayerSource, ConfigLayers, LayerLoadError, LayerLoadMode, MergedConfig,
};
use kiana_config::settings::schema::SteeringMode;
use kiana_core::artifact_store::ArtifactStore;
use kiana_core::mcp_servers::is_mcp_tool_name;
use kiana_core::slash_commands::{SlashCommandInfo, SlashCommandSource};
use kiana_core::source_info::{
    BUILTIN_PATH_PREFIX, SourceInfo, create_synthetic_source_info, is_synthetic_path,
};
use kiana_ext_api::events::{
    AgentActivityOutcome, AgentBeforeSettleEvent, AgentBeforeSettleEventType, AgentEndEvent,
    AgentEndEventType, AgentSettledEvent, AgentSettledEventType, AgentStartEvent,
    AgentStartEventType, BoundaryContextPreview, CompactionReason, ExtensionEvent,
    ExtensionEventResult, InputEventResult, InputSource, MessageEndEvent, MessageStartEvent,
    MessageStartEventType, MessageUpdateEvent, MessageUpdateEventType, ModelSelectEvent,
    ModelSelectEventType, ModelSelectSource, ResourcesDiscoverReason, SessionBoundaryDraft,
    SessionCompactEvent, SessionCompactEventType, SessionCompactFailedEvent,
    SessionCompactFailedEventType, SessionEvent, SessionInfoChangedEvent,
    SessionInfoChangedEventType, SessionStartEvent, SessionTreeEvent, SessionTreeEventType,
    StreamingBehavior, ThinkingLevelSelectEvent, ThinkingLevelSelectEventType, ToolCallEvent,
    ToolExecutionEndEvent, ToolExecutionEndEventType, ToolExecutionStartEvent,
    ToolExecutionStartEventType, ToolExecutionUpdateEvent, ToolExecutionUpdateEventType,
    ToolResultEvent, TurnEndEvent, TurnEndEventType, TurnStartEvent, TurnStartEventType,
};
use kiana_ext_api::system_prompt::{
    BuildSystemPromptOptions, NormalizedBuildSystemPromptOptions, Skill,
};
use kiana_ext_api::tool_types::ToolAnnotations;
use kiana_ext_api::types::{
    CompactOptions, DeliverAs, ExecuteToolOptions, ExtensionCommandContextActions, ExtensionError,
    ExtensionMode, SendMessageOptions, SendUserMessageDeliverAs, SendUserMessageOptions,
};
use kiana_ext_api::ui::{PermissionCardChoice, PermissionCardRequest, PermissionScopeKind};
use kiana_extensions::RegisteredTool;
use kiana_extensions::runner::{
    BeforeAgentStartTrigger, BoundaryBaseEvent, BuildBoundaryContext, ExtensionRunner,
};
use kiana_extensions::wrapper::wrap_registered_tools;
use kiana_extensions::{
    ExtensionErrorListener, ExtensionUiContext, ShutdownHandler, ToolDefinition, ToolExposure,
    ToolInfo, ToolLoadout,
};
use kiana_hooks::{
    HookAuditRecord, HookAuditSink, HookEvent, HookInput, HookOutcome, HookRegistry, HookRunner,
    HookRunnerConfig, HookSource, HookTurnState, HooksConfig, HttpHookPolicy,
};
use kiana_permissions::{
    ApprovalDecision, ApprovalScope, PERMISSION_PATHS_ARG, PermissionDecision, PermissionEngine,
    PermissionFlags, PermissionMode, PermissionPolicy, PermissionRequest, PermissionRule,
};
use kiana_resources::loader::{ResourceExtensionPath, ResourceExtensionPaths, ResourceLoader};
use kiana_resources::mcp_annotations::{allows_persistent_approval, apply_mcp_annotations};
use kiana_resources::prompts::PromptTemplate;
use kiana_resources::skills::activation::now_utc;
use kiana_resources::skills::prompt::SkillReader;
use kiana_resources::skills::{
    SKILL_TOOL_NAME, SkillDefinition, SkillTool, create_skill_tool_definition,
    evaluate_with_activations, format_skill_definitions_for_prompt_with_cwd,
    load_skill_definition_from_file, skill_index_budget_chars,
};
use kiana_resources::system_prompt::{
    build_system_prompt, build_system_prompt_sections, diff_system_prompt_sections,
    normalize_build_system_prompt_options,
};
use kiana_sandbox::{ExecutionPolicy, SandboxDecision, SandboxManager, SandboxPolicy, ToolInput};
use kiana_session_core::compaction_support::{
    CommitTransaction, HistorySnapshot, append_compaction_transactional,
    append_work_checkpoint_transactional,
};
use kiana_session_core::messages::{BashExecutionMessage, CustomMessage, convert_to_llm};
use kiana_session_core::nested_tool_calls::{
    LocalFuture, NestedToolCallHost, NestedToolCallRunner, NestedToolExecutionEvent,
};
use kiana_session_core::recovery::{
    RecoveryClass, RecoveryContinuation, RecoveryPlan, plan_manager_recovery, repair_request_view,
};
use kiana_session_core::session_export::export_session_to_jsonl;
use kiana_session_core::session_manager::{
    CompactionEntry, ContextEditReplacement, FileEntry, ReadonlySessionManager, SessionEntry,
    SessionManager, SessionManagerError, SessionProjection,
};
use kiana_session_core::usage_totals::{add_usage_to_totals, combine_usage, create_usage_totals};
use kiana_session_core::virtual_models::{
    ModelRouteReason, VIRTUAL_MODEL_STATE_ENTRY, VirtualModelStateData, find_latest_response,
    get_branch_selection, get_virtual_model_state, is_virtual_model,
};
use kiana_tools::bash::BashOperations;
use kiana_tools::bash_executor::{BashResult, execute_bash_with_operations};
use kiana_tools::definition::create_tool_definition_from_agent_tool;
use kiana_tools::index::{
    ApplyPatchSettings, ApplyPatchToolOptions, BashToolOptions, EditToolOptions,
    OutputBudgetOptions, PowerShellToolOptions, ReadToolOptions, ToolDefinitions, ToolsOptions,
    WriteToolOptions, create_all_tool_definitions_for_model, should_expose_apply_patch,
    wrap_agent_tool_with_output_budget,
};
use kiana_core::file_read_cache::FileReadSnapshot;
use kiana_tools::read::ReadStateRegistry;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use tokio_util::sync::CancellationToken;

use kiana_config::defaults::THINKING_LEVEL_OPTIONS;

mod helpers;
pub use helpers::{ExecuteBashOptions, stream_simple_stream_fn};
use helpers::{
    ReplacementMessage, abort_scope_from_token, ai_thinking_level, apply_session_request_policy,
    create_owned_tool_matcher, image_resize_options_from_model, js_thrown_value_is_error,
    models_equal, normalize_message_content, normalized_to_build_options, queue_mode_from_settings,
    session_event_from_agent_event, session_event_from_agent_event_with_message, spawn_local_event,
    steering_mode_from_queue, thinking_level_text,
};

mod provider_config;
pub use provider_config::ExportThemeOptions;
use provider_config::{build_extension_resource_paths, provider_config_to_input};

mod replaced_context;
use replaced_context::SessionReplacedContext;

mod session_thread;
use session_thread::{
    bridge_local, dispatch_local, dispatch_local_abortable, lookup_loader, register_core,
    register_loader, run_local_blocking, spawn_local_dispatch, unregister_core, unregister_loader,
};
pub(crate) use session_thread::{lookup_core, session_local_driver_is_live, session_local_set};
pub use session_thread::{
    run_on_session_thread, run_on_session_thread_blocking, spawn_on_session_thread,
};

mod tool_registry;

mod types;
pub use types::*;
use types::{
    PendingMemoryContext, RecoveryReplaySeed, estimate_messages_tokens, js_trim,
    node_fs_error_message, without_deleted_headers,
};

// ============================================================================
// JS helpers
// ============================================================================

/// `Mutex::lock` 的封装：锁中毒（其他线程在持锁期间 panic）时直接取回数据继续，
/// 不把 poisoning 传播给会话层调用方。
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `Date.now()`。
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// checkpoint 的新 covered 集合 = 旧 covered ∪ 作用域视图里切点之前（不含切点）的条目。
fn checkpoint_covered_ids(
    included_entry_ids: &[String],
    first_kept_entry_id: &str,
    prior_covered: &[String],
) -> Vec<String> {
    let mut covered = prior_covered.to_vec();
    for entry_id in included_entry_ids {
        if entry_id == first_kept_entry_id {
            break;
        }
        covered.push(entry_id.clone());
    }
    covered.sort();
    covered.dedup();
    covered
}

/// Work-scoped 压缩的扩展事件用快照条目（未持久化；持久化形态是 checkpoint custom entry）。
fn checkpoint_event_entry(
    entry_id: &str,
    compaction: &CompactionResult,
    from_extension: bool,
) -> kiana_session_core::session_manager::CompactionEntry {
    kiana_session_core::session_manager::CompactionEntry {
        kind: kiana_session_core::session_manager::CompactionType::Marker,
        id: entry_id.to_string(),
        parent_id: None,
        timestamp: kiana_ai::model_catalog::js_date_to_iso_string(now_ms()),
        summary: compaction.summary.clone(),
        first_kept_entry_id: compaction.first_kept_entry_id.clone(),
        tokens_before: compaction.tokens_before as f64,
        details: compaction.details.clone(),
        usage: compaction.usage.clone(),
        from_hook: Some(from_extension),
        system_message: None,
        first_kept_entry_index: None,
        raw_entry: None,
    }
}

/// 消息的稳定键（Rust 值语义下替代 TS 的对象身份）。
fn message_key(message: &AgentMessage) -> String {
    serde_json::to_string(message).unwrap_or_default()
}

/// 文本消息内容块。
fn text_content(text: impl Into<String>) -> UserContentBlock {
    UserContentBlock::Text(TextContent {
        kind_text: TextKind::Text,
        text: text.into(),
        text_signature: None,
    })
}

/// `contentText(message.content, "")`，按消息角色分派。
fn agent_message_text(message: &AgentMessage) -> String {
    match message {
        AgentMessage::Standard(Message::User(user)) => content_text_user_content(&user.content, ""),
        AgentMessage::Standard(Message::Assistant(assistant)) => {
            content_text_assistant(&assistant.content, "")
        }
        AgentMessage::Standard(Message::ToolResult(result)) => {
            content_text_user(&result.content, "")
        }
        AgentMessage::Standard(Message::System(system)) => content_text_system(&system.content, ""),
        AgentMessage::Custom(object) => {
            // TS 的 `contentText(event.message.content, "")`：字符串原样返回；数组取 text 块。
            match object.get("content") {
                Some(serde_json::Value::String(text)) => text.clone(),
                Some(serde_json::Value::Array(blocks)) => blocks
                    .iter()
                    .filter(|&block| {
                        block.get("type").and_then(serde_json::Value::as_str) == Some("text")
                    })
                    .map(|block| {
                        block
                            .get("text")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect::<Vec<_>>()
                    .join(""),
                _ => String::new(),
            }
        }
    }
}

/// 从消息里取 assistant 视图。
fn as_assistant(message: &AgentMessage) -> Option<&AssistantMessage> {
    match message {
        AgentMessage::Standard(Message::Assistant(assistant)) => Some(assistant),
        _ => None,
    }
}

/// 从 JSON 值构造 `ToolCallEvent`（内建/自定义变体由 serde 分派）。
fn tool_call_event_from_json(value: serde_json::Value) -> Option<ToolCallEvent> {
    serde_json::from_value(value).ok()
}

/// 从 JSON 值构造 `ToolResultEvent`。
fn tool_result_event_from_json(value: serde_json::Value) -> Option<ToolResultEvent> {
    serde_json::from_value(value).ok()
}

/// `CustomMessage`（typed 视图）→ `AgentMessage`。
fn custom_message_agent_message(message: &CustomMessage) -> AgentMessage {
    message.to_agent_message()
}

// ============================================================================
// Session snapshot（供 ExtensionRunner 的 ReadonlySessionManager）
// ============================================================================

mod snapshot;
pub(crate) use snapshot::SessionSnapshot;

mod nested_host;
use nested_host::{
    BashChunkCallback, CommandSources, DeferredSettledAction, DeliverMode, ExecuteToolAction,
    GetCallableToolsAction, GetSystemPromptOptionsAction, NestedToolCache,
    RegisterNativeProviderAction, SessionNestedHost, ToolDefinitionEntry, ToolNameMatcher,
};

/// 会话核心状态。所有字段都是 `Send + Sync`，因此 [`Agent`] 钩子用 `Weak<Core>` 引用它。
///
/// 字段按功能分组（运行状态原子量 / 队列与待写消息 / 取消令牌 / 消息身份与替换 /
/// 工具表），每组前的注释说明该组的共同约束；单个字段的语义见字段文档。锁的约定：
/// 所有 `Mutex` 临界区都是短同步段，绝不在 `.await` 期间持有（见文件级文档）。
/// 一次 run 使用的 Work 作用域快照。
#[derive(Debug, Clone, Default)]
struct WorkScopeSnapshot {
    loaded: bool,
    store_present: bool,
    ledger_error: Option<String>,
    headers: Vec<crate::work_context::WorkScopeHeader>,
}

pub(crate) struct Core {
    agent: Agent,
    session_manager: Mutex<SessionManager>,
    /// `newSession({ setup })` 期间的会话管理器覆盖。
    ///
    /// setup 拿到的是 `Arc<Mutex<SessionManager>>`，而 `Core` 持有的是内嵌
    /// `Mutex<SessionManager>`。为了让 `kiana.setSessionName()` 等 Core 路由的 API 与
    /// setup 的直写落到同一份状态，setup 期间把该槽位指向共享管理器；所有
    /// `with_session*` 先检查它。
    session_override: Mutex<Option<Arc<Mutex<SessionManager>>>>,
    snapshot: Arc<SessionSnapshot>,
    settings_manager: SettingsManager,
    model_runtime: ModelRuntime,
    cache_warmer: Option<CacheWarmer>,

    cwd: String,
    scoped_models: Mutex<Vec<ScopedModel>>,
    initial_active_tool_names: Option<Vec<String>>,
    uses_default_tools: bool,
    default_tool_modifiers: Vec<String>,
    allowed_tools: Option<ToolNameMatcher>,
    allowlist_filters_mcp: bool,
    excluded_tools: Option<ToolNameMatcher>,
    base_tools_override: Option<IndexMap<String, AgentTool>>,
    session_start_event: SessionStartEvent,
    extension_runner_ref: Option<Arc<Mutex<Option<Arc<ExtensionRunner>>>>>,
    custom_tools: Vec<ToolDefinition>,

    extension_runner: Mutex<Option<Arc<ExtensionRunner>>>,
    extension_ui_context: Mutex<Option<Arc<dyn ExtensionUiContext>>>,
    /// 权限引擎。`None` 表示未启用（默认；设置 `KIANA_PERMISSIONS` 后在构造时启用）。
    permissions: Mutex<Option<Arc<PermissionEngine>>>,
    /// 第 10 周持久记忆运行时；默认关闭，`AgentSessionConfig::memory`/`KIANA_MEMORY=1`
    /// 显式启用。load-time 快照是 system prompt `memory` section 的唯一来源。
    memory: Option<Arc<SessionMemory>>,
    /// 模型回答语言（system prompt `output_language` section）；`None` 不追加规则。
    output_language: Option<String>,
    /// 第 11 周后半的连续性运行时；默认关闭。
    continuity: Option<Arc<ContinuityRuntime>>,
    /// 本会话准备子代理时见过的自定义隔离状态目录。
    ///
    /// `IsolationOptions.state_dir` 是逐次调用参数，启动 sweep 必须知道它才能回收
    /// 对应目录；这里记录本进程见过的目录，另有 Work 账本/子会话 header 推导出的
    /// 目录由调用方传入。
    isolation_state_dirs: Mutex<std::collections::BTreeSet<std::path::PathBuf>>,
    /// 启动阶段 `recover_work` 的结果（`sdk` 启动时写入）。
    ///
    /// `None` 表示本会话没有 durable Work 账本或尚未执行恢复；`Some(Ok(report))`
    /// 是成功（空报告表示没有遗留 Work）；`Some(Err(_))` 是恢复失败。宿主据此
    /// 区分“无可恢复”和“恢复失败”。
    work_recovery: Mutex<Option<Result<Option<crate::subagent::WorkRecoveryReport>, String>>>,
    /// 会话打开时的恢复计划（只读分类；`InterruptedTurn` 已在构造前应用 canonical 修复）。
    initial_recovery: Mutex<Option<RecoveryPlan>>,
    /// 尚未消费的恢复 continuation（宿主调用 `take_recovery_continuation` 取走）。
    pending_recovery: Mutex<Option<RecoveryContinuation>>,
    /// 正在重放的 InterruptedPrompt 尾部 user（entry id + 消息键 + 原消息）。
    ///
    /// `prepare_run` 用它代替新构造的用户消息；`MessageEnd` 用它跳过重复写
    /// canonical user entry，但保留消息键到原 entry id 的映射。
    replay_seed: Mutex<Option<RecoveryReplaySeed>>,
    /// 执行所有权拒绝原因；`Some` 时本进程不得启动模型 run。
    execution_refusal: Option<String>,
    /// 每个 AgentStart 递增；用于 checkpoint 的 turn 去重键（跨 run 不重复）。
    run_sequence: AtomicU64,
    /// 由召回注入的瞬时 user 消息正文。它们在 `MessageEnd` 时被识别并跳过持久化，
    /// 对外事件也不展示（`<memory-context>` 是参考数据，不是用户真实输入）。
    pending_memory_contexts: Mutex<Vec<PendingMemoryContext>>,
    /// settings/env 是否显式关闭了权限检查（`permissions.off`）。
    permissions_disabled: bool,
    /// CLI `--yes`：无交互式 UI 时把 `Ask` 当作 `Allow once`。
    ///
    /// 只影响 `Ask` 的“没有 UI”回退分支；`Deny` 决策、规则与权限模式完全不受影响。
    auto_approve_ask: AtomicBool,
    /// `--add-dir` 追加的可写根。即使权限层关闭也保留：它同时进入沙箱策略。
    additional_writable_roots: Mutex<Vec<PathBuf>>,
    /// Settings layers used to attribute workspace roots throughout the session.
    workspace_config_layers: Mutex<ConfigLayers>,
    workspace_edit_lock: Mutex<()>,
    /// Hook 执行器；配置解析失败时为 `None`（hook 初始化失败不阻断会话启动）。
    hook_runner: Mutex<Option<Arc<HookRunner>>>,
    /// 本回合共享的 hook 状态（deny 上限、`KIANA_HOOK_DEPTH` 继承）。
    ///
    /// 同一回合的所有事件必须复用同一个状态；每轮新建会让 deny 上限失效。
    /// 锁只做短同步拷贝，绝不在 hook `.await` 期间持有。
    hook_turn: Mutex<HookTurnState>,
    /// 串行化 hook 事件对 `hook_turn` 的「读快照 → await → 写回」。
    ///
    /// 并行工具批次会同时触发多次 PreToolUse；若各自读快照再写回，`deny_count`
    /// 的增量会互相覆盖，per-turn deny 上限形同虚设。
    hook_turn_lock: tokio::sync::Mutex<()>,
    /// Hook 审计环形缓冲（有界、非阻塞）。
    hook_audit: Arc<SessionHookAudit>,
    /// 会话级读记录表：read 写入，write/edit 的 read-before-write 门禁读取。
    ///
    /// 每个会话独立一份，避免单进程多会话互相授权（`ReadStateRegistry::global()` 是
    /// 进程级共享的缺省值，只适合没有会话隔离需求的调用方）。
    read_state: Arc<ReadStateRegistry>,
    /// 会话级执行策略：权限模式（read-only/bypass）与 addDirs/workspaceRoots 的投影。
    ///
    /// 与 `write`/`edit` 的门禁和 bash 的 `SandboxManager` 共用同一份实例；权限模式或
    /// 目录在运行期变化时重建（见 [`Core::refresh_execution_policy`]）。
    execution_policy: Mutex<Arc<ExecutionPolicy>>,
    /// 与 [`Core::execution_policy`] 对应的沙箱 manager；策略不需要隔离时为 `None`。
    sandbox: Mutex<Option<Arc<SandboxManager>>>,
    /// 配置层（System/Managed/Enterprise/User/Project/Local）合并后的整体指纹。
    config_fingerprint: String,
    /// 配置层逐 key path 的胜出来源（“这个值从哪来”）。
    config_origins: std::collections::BTreeMap<String, ConfigLayerSource>,
    /// 配置层加载/严格诊断（启动诊断用）。
    config_diagnostics: Vec<String>,
    extension_mode: Mutex<ExtensionMode>,
    extension_command_context_actions: Mutex<Option<ExtensionCommandContextActions>>,
    extension_abort_handler: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    extension_shutdown_handler: Mutex<Option<ShutdownHandler>>,
    extension_error_listener: Mutex<Option<ExtensionErrorListener>>,
    extension_error_unsubscriber: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,

    event_listeners: Mutex<Vec<(u64, AgentSessionEventListener)>>,
    next_listener_id: AtomicU64,
    subscription: Mutex<Option<Subscription>>,

    // -- 运行状态标志 ------------------------------------------------------
    //
    // 以下原子量只表达布尔/计数，不保护其它数据；它们用 `SeqCst` 读写，跨线程可见。
    /// 是否有 run（由 `prompt` / `continue_` 驱动）在执行；`is_streaming` 直接读它。
    is_agent_run_active: AtomicBool,
    /// run 期间收到的中止请求；`handle_agent_event` 在 `AgentStart` 时据此调用
    /// `agent.abort()`，`start_run` 的循环检查点也会直接读取。
    agent_run_abort_requested: AtomicBool,
    /// `agent_before_settle` 边界派发中。此时收到的 abort 不能立刻打断边界，
    /// 先记到下一个标志，等边界返回后再让循环退出。
    is_before_settle: AtomicBool,
    /// 边界派发期间收到的 abort，边界结束后由 `start_run` 消费。
    abort_during_before_settle: AtomicBool,
    /// 正在派发 `agent_settled`。此期间新到的 `prompt`/custom 消息会被延后执行，
    /// 避免在 settled 流程内部重入 run。
    is_emitting_agent_settled: AtomicBool,
    /// 上下文溢出/截断恢复是否已尝试过；用于把 compact-and-retry 限制为一次。
    overflow_recovery_attempted: AtomicBool,
    /// 当前自动重试次数（0 表示不在重试中），与 `retry_abort` 配合。
    retry_attempt: AtomicU64,
    /// 当前 run 内的 turn 序号，扩展的 `turn_start`/`turn_end` 事件使用。
    turn_index: AtomicU64,

    // -- 队列与待写消息 ----------------------------------------------------
    /// idle 等待者；会话重新空闲时全部唤醒（对应 TS 的同一个 `_idleWaitPromise`）。
    idle_wait: Mutex<Vec<tokio::sync::oneshot::Sender<()>>>,
    /// The most recently published queue projection, used for change notifications only.
    last_queue_update: Mutex<(Vec<String>, Vec<String>)>,
    /// `sendCustomMessage(..., deliverAs: nextTurn)` 排入的下一条消息，`prepare_run`
    /// 时并入本轮输入。
    pending_next_turn_messages: Mutex<Vec<CustomMessage>>,
    /// run 中产生、不触发 turn 的 custom 消息；在 turn 结束或 run 的 flush 点写入。
    pending_custom_messages: Mutex<Vec<CustomMessage>>,
    /// 运行中执行的 bash 结果；run 结束后由 flush 写入会话。
    pending_bash_messages: Mutex<Vec<BashExecutionMessage>>,

    // -- 取消令牌 ----------------------------------------------------------
    //
    // 这些槽位“有值”同时表示对应操作正在进行（`is_compacting` 就依赖这一点）。
    /// 手动 `compact()` 的取消令牌。
    compaction_abort: Mutex<Option<CancellationToken>>,
    /// 自动压缩的取消令牌。用 `Arc` 是为了在 finally 里按指针比较，只清除本次压缩
    /// 自己登记的令牌，不误清并发/后续的另一次压缩。
    auto_compaction_abort: Mutex<Option<Arc<CancellationToken>>>,
    /// 分支摘要（`navigateTree`）的取消令牌。
    branch_summary_abort: Mutex<Option<CancellationToken>>,
    /// 自动重试退避期间的取消令牌；`is_retrying` 读它是否存在。
    retry_abort: Mutex<Option<CancellationToken>>,
    /// 每个执行中的 bash 的 (id, 令牌)；`abortBash`/`dispose` 取消全部。
    bash_abort: Mutex<Vec<(u64, CancellationToken)>>,
    next_bash_id: AtomicU64,
    /// 上一次失败的 assistant 消息，交给下一次 `prepare_request` 作为路由/重试输入。
    failed_response: Mutex<Option<AssistantMessage>>,

    // -- 消息身份与替换 ----------------------------------------------------
    //
    // TS 的 `message_end` 替换是原地改对象；Rust 的消息是值，因此用下面这些表把
    // “消息内容键 → 条目/替换值”的映射补回来。
    /// 消息内容键 → 会话条目 id；`refresh_finalized_context` 会整体重建。
    entry_ids_by_message: Mutex<IndexMap<String, String>>,
    /// 已派发过 `turn_end` 边界的消息键，防止 `finish_turn` 钩子与事件监听重复派发。
    boundary_dispatched_messages: Mutex<HashSet<String>>,
    /// run 内扩展 `message_end` 返回的替换消息（键为替换前消息的内容键）。
    message_replacements: Mutex<IndexMap<String, AgentMessage>>,
    /// 最近一条 assistant 消息：`message_end` 持久化时写入，`handle_post_agent_run`
    /// 取走并据此决定重试/压缩。只消费一次。
    last_assistant_message: Mutex<Option<AssistantMessage>>,
    /// 最近一个 turn 的结束原因（completed/error/aborted），供边界事件使用。
    last_activity_outcome: Mutex<AgentActivityOutcome>,
    /// `agent_settled` 派发期间排队的 prompt/custom 动作，派发结束后依次执行。
    deferred_settled_actions: Mutex<Vec<DeferredSettledAction>>,

    // -- 工具表 ------------------------------------------------------------
    //
    // 注意这里有三个不同的表：
    // - `base_tool_definitions`：内建（或 override）工具的原始定义；
    // - `tool_registry`：包装后的 `AgentTool`（内建 + 扩展），`Agent` 实际调用的对象；
    // - `tool_definitions`：所有允许的工具定义（内建 + SDK + 扩展），带来源信息。
    /// 内建（或 base override）工具的原始定义；`build_runtime` 重建。
    ///
    /// 键仍是 8 个内建 `ToolName`，但 `edit` 槽的 `definition.name` 可能按模型路由为
    /// `apply_patch`（见 week 7）。需要模型可见名字时读 `definition.name`。
    base_tool_definitions: Mutex<IndexMap<String, ToolDefinition>>,
    /// 模型可见 `task` 工具的委派桥；`Core::new` 时为 `None`，由
    /// `AgentSession::new` 在构造出会话门面后安装。
    task_delegator: Mutex<Option<Arc<dyn crate::subagent::task_tool::TaskDelegator>>>,
    /// `edit` 槽当前实际的模型可见工具名（`edit` 或 `apply_patch`）。
    ///
    /// `base_tool_definitions` 的键不随模型路由变化，因此激活名单/允许列表必须借助
    /// 这个值把配置里的 `edit` 映射到实际名字，反之亦然。
    edit_tool_name: Mutex<String>,
    /// 当前可调用的 `AgentTool`（内建 + 扩展，已包装），按名字索引。
    tool_registry: Mutex<IndexMap<String, AgentTool>>,
    /// 来自扩展/SDK 的工具名（可能覆盖内建名）。权限层据此判定「不能凭名字自动放行」。
    custom_tool_names: Mutex<HashSet<String>>,
    /// 扩展在派发期间调用 `refreshTools()` 时置位；真正的刷新推迟到安全的读取点，
    /// 避免重入 `kiana-extensions` 正在可变借用的扩展表（regression #5109）。
    pending_tool_refresh: AtomicBool,
    pending_tool_names: Mutex<IndexSet<String>>,
    hidden_declarations: Mutex<HashSet<String>>,
    tool_definitions: Mutex<IndexMap<String, ToolDefinitionEntry>>,
    tool_prompt_snippets: Mutex<IndexMap<String, String>>,
    tool_prompt_guidelines: Mutex<IndexMap<String, Vec<String>>>,
    commands: Mutex<CommandSources>,
    /// 资源加载器的 thread-local 注册 id（`None` = 无加载器）。
    ///
    /// TS 在每次使用时读取 live `ResourceLoader`（getter）；Rust 的 loader 不是 `Send`，
    /// 不能存进 `Core`，因此保存注册 id，并在每次读取命令/技能/上下文文件时按 id 取回
    /// 加载器重新快照（宿主直接调用 `resourceLoader.reload()` 后也能看到新数据）。
    resource_loader_id: Option<usize>,

    /// 扩展后的技能定义（第 5 周）：从 live loader 的技能快照重新读取正文/frontmatter。
    ///
    /// 与 `commands.skills`（冻结契约的 `Skill` 记录）并存：`Skill` 只含索引字段，
    /// `SkillDefinition` 含正文、`allowed-tools`、`paths` 等前端/权限所需信息。
    skill_definitions: Mutex<Vec<SkillDefinition>>,
    /// 会话级 `skill` 工具与激活台账（`allowed-tools` 权限、TTL、撤销）。
    ///
    /// 懒构造：`refresh_tool_registry` 在建立工具表时创建；资源 reload 只更新定义。
    skill_tool: Mutex<Option<Arc<SkillTool>>>,
    /// 本会话已触达的路径（`paths` 技能可见性）。
    ///
    /// 权限请求构造时记录 `paths` 与 `read_paths`（bash 的虚拟读写路径也在其中）。
    touched_paths: Mutex<HashSet<PathBuf>>,
    /// 当前 plan / plan-mode 状态（第 6 周 pruning 保护与压缩恢复）。
    plan_state: Mutex<SessionPlanState>,

    /// 会话级 artifact 存储（工具输出落盘 / JSON outline / 聚合预算）。
    ///
    /// 惰性创建：内存会话（session dir 为空）没有可写目录时保持 `None`，预算层退化为
    /// middle-out 截断。
    artifact_store: OnceLock<Arc<ArtifactStore>>,
    /// 压缩门控：同一历史 no-op 缓存 + 5 分钟冷却（跨调用保存）。
    compaction_gate: Mutex<CompactionGate>,
    /// 压缩后待注入下一次 provider 请求的 hidden context（非 tool result）。
    pending_recovery_attachment: Mutex<Option<PendingRecoveryAttachment>>,
    /// hook 的 `additionalContext`（`PreToolUse` / `SessionStart` / `PostCompact`），
    /// 待注入下一次 provider 请求；每个元素已 XML 转义并包好 `<hook-context>`。
    pending_hook_contexts: Mutex<Vec<String>>,
    /// 最近一次手动压缩的收敛观测（`compact()` 成功提交后写入）。
    last_condensation: Mutex<Option<CondensationEvent>>,
    /// 最近一次已组装请求的上下文版本（W-02；只读诊断，不含请求正文）。
    last_context_revision: Mutex<Option<crate::work_context::ContextRevision>>,
    /// 第 9 周：会话级 OTel 埋点（无 exporter 时为内存 context，仍可测试）。
    telemetry: Arc<SessionTelemetry>,
    /// 当前 run 的 collector（TUI/评测汇总）；每个 run 新建。
    run_collector: Mutex<Option<Arc<AgentRunCollector>>>,
    /// 当前 run / turn 的 span 句柄。
    agent_run_span: Mutex<Option<SessionSpan>>,
    turn_span: Mutex<Option<SessionSpan>>,
    turn_tracker: Mutex<Option<TurnTracker>>,

    base_system_prompt_options: Mutex<Option<NormalizedBuildSystemPromptOptions>>,
    run_system_prompt_options: Mutex<Option<NormalizedBuildSystemPromptOptions>>,

    nested_tool_calls: Mutex<Option<Arc<NestedToolCallRunner<SessionNestedHost>>>>,
    /// `message_start` 时为 toolResult 算好的替换消息（`nestedCalls` + 合并 usage），
    /// 等 `message_end` 把消息放进 agent state 后再应用；按 `tool_call_id` 索引。
    nested_result_replacements: Mutex<HashMap<String, ToolResultMessage>>,
    self_ref: Mutex<Weak<Core>>,
    registry_id: AtomicU64,
    /// 子代理复用的“原始”流函数（尚未套本会话的 attestation / request-policy 包装）。
    ///
    /// 子代理必须复用它而不是裸 `streamSimple`：真实 provider 的鉴权（models.json
    /// apiKey / OAuth / headers）与虚拟模型路由都在 SDK 的流函数里，裸 `streamSimple`
    /// 绕过了 ModelRuntime，子代理请求会以 `No API key for provider` 失败。
    /// 宿主可在构造后 `set_stream_function`；守卫会同步刷新这里，子代理与主 turn
    /// 使用同一个鉴权入口。
    subagent_original_stream_function: Arc<Mutex<StreamFn>>,
    /// 上一个字段对应的函数是否仍是规范 `streamSimple`（决定 wrapper 是否补 policy）。
    subagent_stream_is_builtin: Arc<std::sync::atomic::AtomicBool>,
    /// `agent.streamFunction` 的「标准」形态：`AgentSession` 构造时安装的流函数包装。
    /// `_getSummarizationRequestAuth` 用它识别 `agent.streamFunction` 是否仍是我们安装的
    /// 那个包装（被宿主替换过时改看新函数本身）。
    standard_stream_function: StreamFn,
    /// 构造后宿主替换流函数时的分类：`None` = 仍是本会话安装的包装；
    /// `Some(true)` = 替换为规范 `streamSimple`；`Some(false)` = 自定义函数。
    /// 摘要鉴权用它判断是否走 ambient auth（与 TS `streamFunction === streamSimple` 对齐）。
    stream_replacement_builtin: Arc<Mutex<Option<bool>>>,
    /// 构造时 `agent.streamFunction` 是否是 [`stream_simple_stream_fn`] 的规范实例
    /// （TS 的 `agent.streamFunction === streamSimple`）。
    builtin_stream_function: bool,
    /// 虚拟模型路由失败时由 `prepareRequest` 写入、由流函数包装取出并让请求失败。
    pending_stream_error: Arc<Mutex<Option<kiana_ai::AiError>>>,
    /// 编译器签发的 dispatch attestation；流包装按 digest 匹配并消费。
    pending_attestations: Arc<Mutex<Vec<crate::work_context::RequestAttestation>>>,
    /// 本次请求的 typed 作用域错误；流包装在 provider 调用前取出并零请求失败。
    pending_context_error: Arc<Mutex<Option<crate::work_context::ContextScopeError>>>,
    /// 最近一次作用域/attestation 失败（运行中可观察）。
    last_context_error: Arc<Mutex<Option<crate::work_context::ContextScopeError>>>,
    /// P3：审批等待者（approvalId → oneshot）；决定持久化后由 `decide_approval` 唤醒。
    approval_waiters: crate::approval_broker::ApprovalWaiters,
    /// 审批默认 TTL（毫秒；测试可调）。
    approval_ttl_ms: AtomicU64,
    /// 每次 run 起始刷新的 Work 作用域快照（账本 header + 读错误）。
    work_scope: Mutex<WorkScopeSnapshot>,
    /// 调用方显式允许 Degraded 回退（用户确认后设置）。
    allow_degraded_scope: std::sync::atomic::AtomicBool,
    /// 运行期会话持久化失败（TS 的 `SessionManager.append*` 直接抛出的 fs 异常）。
    ///
    /// TS 的 agent 监听器是 await 的，监听器抛错会 reject `prompt()`；Rust 的
    /// [`AgentListener`] 没有错误通道（冻结契约），因此在监听器里记录、由 `_startRun`
    /// 在 run 结束时 reject（见交付报告 deviations）。
    persistence_error: Mutex<Option<String>>,
}

/// 扩展注册失败时按 TS 的同步抛出语义中断动作。
///
/// `kiana-ext-api` 的 provider 动作签名返回 `()`（冻结契约）；`kiana-extensions` 的 runner 把
/// 注入的 Rust 闭包装进 `catch_item`，panic 的 payload 会经 `PROVIDER_ACTION_ERROR`
/// 变成扩展调用点的同步 JS 异常（见 `runner/mod.rs#bind_core`）。
fn throw_provider_error(error: impl std::fmt::Display) -> ! {
    panic!("{error}");
}

mod setup;
pub use setup::session_config_diagnostics;
use setup::{
    PendingRecoveryAttachment, SessionHookAudit, build_hook_runner, execution_context_for,
    load_session_config_layers, sanitize_config_layer_value, settings_language,
    strip_null_permission_fields, verify_dispatch_attestation, workspace_paths,
    wrap_stream_with_session_policy,
};

mod agent_events;
mod approval;
pub use approval::AUTO_APPROVE_REASON;
pub(crate) use approval::with_shell_command_prefix;
use approval::{
    PreToolUseHookEffect, RECOVERY_REPLAY_INTENT, RECOVERY_REPLAY_MARKER, ask_for_approval,
    blocked_tool_result, build_permission_card_request, permission_card_choice_to_decision,
    with_apply_patch_permission_paths,
};

mod boundary;
mod builtin_tools;
mod commands;
mod compaction;
mod core_init;
mod core_model;
mod hooks;
mod plan_artifacts;
#[cfg(test)]
use plan_artifacts::provider_status_from_message;
use plan_artifacts::{
    assistant_error_is_retryable, plan_state_from_entries, skill_reader_for_tools,
    stop_reason_label, transcript_for_context,
};
mod post_run;
mod request;
mod run;
mod tool_loadout;
mod tool_policy;

// ============================================================================
// AgentSession
// ============================================================================

/// `AgentSession`：交互/print/RPC 模式共享的会话门面。
///
/// TS: `agent-session.ts#AgentSession`。持有 `Core`（`Send + Sync` 状态）与资源加载器
/// （trait 没有 `Send + Sync` 约束，不进入 Agent 钩子）。
#[derive(Clone)]
pub struct AgentSession {
    core: Arc<Core>,
    resource_loader_id: usize,
}

/// 第 11 周：子代理运行时入口。
///
/// 这些方法只做**快照**，不启动模型循环：调用方拿到 [`SubagentRuntime`] 后自己驱动
/// 模型与工具。这样交互/TUI、print、RPC 三种前端可以复用同一套子代理状态机，而不会
/// 把模型调用方式绑死在会话门面里。
///
/// 父上下文的关键点：
/// - 工具表用 `get_callable_tools()`（已应用激活名单、exposure 与 exclude 过滤）；
/// - 权限策略取当前引擎的 policy，父会话的 `session_allow` 记录**不**复制；
/// - 模型取 `agent.model()`（无模型时为默认模型），子代理的 `model: inherit` 使用它。
impl AgentSession {
    /// 当前 turn 的稳定身份（`<runSequence>:<turnIndex>`），用于 WorkRecord.parentTurnId。
    pub fn current_turn_id(&self) -> String {
        format!(
            "{}:{}",
            self.core.run_sequence.load(Ordering::SeqCst),
            self.core.turn_index.load(Ordering::SeqCst)
        )
    }

    /// 构造子代理父上下文快照。
    pub fn subagent_parent_context(&self) -> crate::subagent::SubagentParentContext {
        let session_id = lock(&self.core.session_manager)
            .get_session_id()
            .to_string();
        // ADR-007：子代理不能再次调用 task，否则会把父会话当成新的委派根。
        let callable: Vec<kiana_agent_core::types::AgentTool> = self
            .core
            .get_callable_tools()
            .into_iter()
            .filter(|tool| !crate::subagent::task_tool::is_delegation_tool_name(&tool.name))
            .collect();
        let tools = crate::subagent::ToolPool::new(callable);
        let policy = lock(&self.core.permissions)
            .as_ref()
            .map(|engine| engine.policy());
        let permission_mode = policy
            .as_ref()
            .map(|policy| policy.mode)
            .unwrap_or(PermissionMode::Default);
        let mut context =
            crate::subagent::SubagentParentContext::new(session_id, self.core.cwd.clone(), tools);
        context.allowed_tools = crate::subagent::ToolPermissionSet::all();
        context.permission_policy = policy;
        context.permission_mode = permission_mode;
        context.model = Some(self.core.agent.model());
        context.get_api_key = self.core.agent.get_api_key();
        context.custom_tools = lock(&self.core.custom_tool_names).iter().cloned().collect();
        context.shell_command_prefix = self.settings_manager().get_shell_command_prefix();
        // MCP annotations 是权限决策的一部分：子代理走自己的权限上下文，必须拿到
        // 同一份 hints，否则 destructive/openWorld 工具会绕过强制确认。
        self.core.flush_pending_tool_refresh();
        context.mcp_annotations = lock(&self.core.tool_definitions)
            .iter()
            .filter_map(|(name, entry)| {
                entry
                    .definition
                    .annotations
                    .clone()
                    .map(|annotations| (name.clone(), annotations))
            })
            .collect();
        context
    }

    /// 准备一个子代理（独立 tool pool / system prompt / permission context /
    /// token budget / transcript）。
    pub fn prepare_subagent(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        options: crate::subagent::SubagentRuntimeOptions,
    ) -> Result<crate::subagent::SubagentRuntime, crate::subagent::SubagentError> {
        // 低层 prepare+run 协议没有 Work 身份，不能执行声明式 stages。
        if definition.stages.is_some() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "agent `{}` declares stages; run it with `spawn_subagent_with_work`",
                    definition.name
                ),
            });
        }
        self.core
            .register_isolation_state_dir(options.isolation_options.state_dir.as_deref());
        crate::subagent::SubagentRuntime::prepare(
            definition,
            self.subagent_parent_context(),
            options,
        )
    }

    /// 恢复已有子代理会话；transcript 复用，工具与权限按当前父上下文重建。
    pub fn resume_subagent(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        options: crate::subagent::SubagentRuntimeOptions,
        session_path: impl AsRef<std::path::Path>,
    ) -> Result<crate::subagent::SubagentRuntime, crate::subagent::SubagentError> {
        if definition.stages.is_some() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "agent `{}` declares stages; staged work is not resumable",
                    definition.name
                ),
            });
        }
        self.core
            .register_isolation_state_dir(options.isolation_options.state_dir.as_deref());
        crate::subagent::SubagentRuntime::resume(
            definition,
            self.subagent_parent_context(),
            options,
            session_path,
        )
    }

    /// 解析子代理定义里的 `model:`。
    ///
    /// `inherit` 使用父会话当前模型；具名模型在运行时注册表里按 `id`、
    /// `provider/id` 或显示名查找，找不到时显式报错（不静默回退到父模型，避免用户以为
    /// 子代理用了指定模型）。
    pub fn resolve_subagent_model(
        &self,
        definition: &crate::agent_definition::AgentDefinition,
    ) -> Result<Model, crate::subagent::SubagentError> {
        use crate::agent_definition::AgentModel;
        match &definition.model {
            AgentModel::Inherit => Ok(self.model().unwrap_or_else(|| self.core.agent.model())),
            AgentModel::Named(name) => {
                let models = self.model_runtime().get_models(None);
                models
                    .into_iter()
                    .find(|model| {
                        model.id == *name
                            || format!("{}/{}", model.provider, model.id) == *name
                            || model.name == *name
                    })
                    .ok_or_else(|| crate::subagent::SubagentError::Agent {
                        message: format!(
                            "unknown model `{name}` for subagent `{}`",
                            definition.name
                        ),
                    })
            }
        }
    }

    /// 启动并驱动一个子代理直到终态（生产入口）。
    ///
    /// 这是第 11 周运行时缺失的模型循环门面：加载/传入的定义 → `prepare_subagent`
    /// 建运行时 → `run_subagent` 跑 agent loop。终态、usage、receipts、yield 输出和
    /// 会话文件都会返回；调用方不需要自己拼 `Agent` 或处理事件。
    ///
    /// 隔离工作区（`worktree` / `cow-clone`）的收尾与参照实现一致：**有改动就保留**
    /// （ownership 记录标记 `retained`，路径写进 `outcome.isolation`，可继续
    /// `resume_subagent` 或由调用方合并），**无改动才清理**。不把 delta 自动 apply
    /// 回父仓库：父工作区的未提交改动、cow-clone 的脏拷贝与嵌套仓库都无法可靠地
    /// 表示为一条可重放补丁，自动 apply 会在这些场景下失败或重复应用。
    pub async fn spawn_subagent(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<crate::subagent::SubagentRunOutcome, crate::subagent::SubagentError> {
        // 声明式 stage 需要 Work 身份（写前记录、review.json 命名空间与事件）；
        // 普通路径不能静默只跑第一阶段。
        if definition.stages.is_some() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "agent `{}` declares stages; run it with `spawn_subagent_with_work`",
                    definition.name
                ),
            });
        }
        let model = self.resolve_subagent_model(&definition)?;
        let runtime = std::sync::Arc::new(self.prepare_subagent(definition, runtime_options)?);
        self.run_prepared_subagent(runtime, model, prompt.into(), cancel)
            .await
    }

    /// 运行一个已准备的子代理。
    ///
    /// 隔离收尾与 acceptance 判定在 `run_subagent` 内部完成（工作区必须先于
    /// `Drop` 清理被读取），这里只负责注入生产环境的 stream 函数。
    async fn run_prepared_subagent(
        &self,
        runtime: std::sync::Arc<crate::subagent::SubagentRuntime>,
        model: Model,
        prompt: String,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<crate::subagent::SubagentRunOutcome, crate::subagent::SubagentError> {
        crate::subagent::run_subagent(
            runtime,
            crate::subagent::SubagentRunOptions {
                model,
                stream_fn: Some(self.core.attested_subagent_stream_fn()),
                prompt,
                cancel,
                session_id: None,
            },
        )
        .await
    }

    /// 按名字从默认 agent 目录加载定义；名字不存在时列出可用名字。
    fn load_subagent_definition(
        &self,
        name: &str,
    ) -> Result<crate::agent_definition::AgentDefinition, crate::subagent::SubagentError> {
        let loader =
            crate::agent_definition::AgentDefinitionLoader::with_default_roots(&self.core.cwd);
        let report = loader.load();
        report.get(name).cloned().ok_or_else(|| {
            let available = report
                .definitions
                .iter()
                .map(|definition| definition.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            crate::subagent::SubagentError::Agent {
                message: format!("unknown subagent `{name}`; available: {available}"),
            }
        })
    }

    /// 按名字从默认 agent 目录（用户/项目/策略）加载定义并启动子代理。
    ///
    /// 名字不存在时错误里列出可用名字（内置 `general-purpose` / `explore` 始终存在）。
    pub async fn spawn_named_subagent(
        &self,
        name: &str,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<crate::subagent::SubagentRunOutcome, crate::subagent::SubagentError> {
        let definition = self.load_subagent_definition(name)?;
        self.spawn_subagent(definition, runtime_options, prompt, cancel)
            .await
    }

    /// 启动一个带 Work envelope 的子代理（宿主 opt-in 入口）。
    ///
    /// 默认 `spawn_subagent` 路径完全不变；只有本方法会生成 `WorkId` / `RunId`、发出
    /// 库内 `WorkEvent`、可选地持久化 `WorkResult`。注入 `WorkStore` 时采用写前记录：
    /// `begin` → `attach_session` → 运行 → `finish`，让崩溃后的 sweep 能识别遗留 Work。
    pub async fn spawn_subagent_with_work(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
        work_options: crate::subagent::WorkOptions,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        let prepared = self
            .prepare_work(definition, runtime_options, prompt, work_options)
            .await?;
        self.run_work_lifecycle(
            prepared.request,
            prepared.record,
            prepared.prompt,
            cancel,
            prepared.work_options,
            prepared.launch,
        )
        .await
    }

    /// 后台执行一个带 Work envelope 的子代理；立即返回 task 与 Work 身份。
    ///
    /// 这是 Phase 1c 的后台入口：工作 future 通过
    /// [`BackgroundTaskManager::start_local`](crate::background::BackgroundTaskManager::start_local)
    /// 运行在调用方的单线程 `LocalSet` 上，因此可以安全地驱动 `!Send` 的
    /// `AgentSession` / 运行时。预检（执行所有权、store 选择、id 分配、请求校验、
    /// staged 边界）同步完成：非法请求在创建后台任务之前就返回错误。
    ///
    /// 取消是协作式的：`AgentSession::cancel_background_task(task_id)` 只取消 token，
    /// 不 abort Work 生命周期、也不抢写后台记录终态；Work 账本写出自己的终态后，
    /// 后台记录由该终态映射而来。宿主传入的 `cancel` token 也会转发到后台任务。
    ///
    /// 跨进程恢复由两条记录协作完成：`WorkRecord` 是权威状态，后台 task 记录是本次
    /// attempt 的输出/通知载体。启动时 [`Self::recover_work`] 先落定 Work，再把权威
    /// 终态对账回后台记录。后台 attempt 在 journal 里带有 `workBacked` 标记，通用
    /// background sweep 不替它判定终态（否则会在所属会话对账前误写 `process_lost`）。
    /// `recovery=resume` 的后台 Work 崩溃后不会被自动重放，宿主仍通过显式
    /// [`Self::resume_work`] 恢复（恢复是新的前台 Work）。
    ///
    /// 后台 Work 必须落在 durable Work 账本上：对账的输入就是账本记录，没有账本就
    /// 没有可恢复的权威终态。未显式提供 `store` 时会注入会话的 durable store；
    /// 会话没有 durable work 存储时直接拒绝。
    #[allow(clippy::too_many_arguments)]
    pub async fn spawn_subagent_with_work_in_background(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
        work_options: crate::subagent::WorkOptions,
    ) -> Result<crate::subagent::BackgroundWorkHandle, crate::subagent::SubagentError> {
        let Some(manager) = self.background_task_manager().cloned() else {
            return Err(crate::subagent::SubagentError::Agent {
                message: "background work requires continuity.background".to_string(),
            });
        };
        let Some(durable_store) = self.durable_work_store() else {
            return Err(crate::subagent::SubagentError::Agent {
                message: "background work requires a durable work store".to_string(),
            });
        };
        let mut work_options = work_options;
        // 恢复只读会话的 durable 账本：begin 写进别的 store 会让 Work 在崩溃后
        // 既不能被 recover_work 终态化，也不能被 reconcile 对账。
        if let Some(injected) = &work_options.store {
            let injected = std::sync::Arc::as_ptr(injected) as *const ();
            let session_store = std::sync::Arc::as_ptr(&durable_store) as *const ();
            if injected != session_store {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "background work requires the session's durable work store; remove the injected WorkOptions.store".to_string(),
                });
            }
        }
        let store: std::sync::Arc<dyn crate::subagent::WorkStore> = durable_store;
        work_options.store = Some(store);
        let prepared = self
            .prepare_work(definition, runtime_options, prompt, work_options)
            .await?;
        let work_id = prepared.request.work_id;
        let run_id = prepared.request.run_id.clone();
        let parent_session_id = prepared.record.parent_session_id.clone();
        // begin 在后台任务里异步执行；常见冲突（同一 WorkId 已被占用）在创建任务
        // 之前同步返回，避免 handle 先宣告一个不会开始的 Work。并发窗口里的冲突仍
        // 由生命周期里的 `begin` 兜底。
        if let Some(store) = &prepared.work_options.store
            && let Some(existing) = store
                .load(&parent_session_id, work_id)
                .await
                .map_err(work_store_subagent_error)?
            && !existing.is_terminal()
        {
            // 终态的 Work 可以追加新 Run（多 Run 委派）；仍在运行的同一 Work
            // 不能并发追加（activeRunId 唯一）。
            return Err(crate::subagent::SubagentError::WorkAlreadyExists {
                work_id: existing.work_id.0,
                status: existing.status().to_string(),
                run_id: existing.run_id.0.clone(),
            });
        }
        let description = prepared
            .request
            .prompt
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        let description = if description.is_empty() {
            prepared.request.profile.clone()
        } else {
            description
        };
        let spec = crate::background::BackgroundTaskSpec::new(
            parent_session_id.clone(),
            format!("work:{}", work_id.0),
            "agent",
        )
        .with_description(description)
        // Work 驱动的 attempt：通用 sweep 不得替 Work 账本宣告终态。
        .with_work_backed(true)
        // 崩溃可能发生在 journal Running 之后、begin 之前：对账需要 Work 身份。
        .with_work_identity(work_id.0, run_id.0.clone());

        let session = self.clone();
        let handle = manager
            .start_local(spec, move |context| async move {
                // `begin` 前把 task id 写进 Work 记录：崩溃后启动恢复才能把两条账对齐。
                let mut prepared = prepared;
                prepared.record = prepared
                    .record
                    .with_background_task_id(context.task_id.clone());
                // `store_error` 意味着 Work 终态可能没有落账。映射前重新读一次账本，
                // 只有账本里确实是本 run 的终态时才发布它；否则 task 记录不能宣称
                // Completed（那会让两条账永久分叉，终态 CAS 也无法再被修正）。
                let store = prepared.work_options.store.clone();
                let work_id = prepared.request.work_id;
                let run_id = prepared.request.run_id.clone();
                let parent_session_id = prepared.record.parent_session_id.clone();
                // 宿主 token 可能在启动前就已取消：先同步置位，避免 Work 已经开始跑
                // 第一条消息后才观察到取消。
                if cancel.as_ref().is_some_and(|token| token.is_cancelled()) {
                    context.cancel.cancel();
                }
                let forwarder = cancel.map(|host| {
                    let target = context.cancel.clone();
                    tokio::task::spawn_local(async move {
                        host.cancelled().await;
                        target.cancel();
                    })
                });
                let run = session
                    .run_work_lifecycle(
                        prepared.request,
                        prepared.record,
                        prepared.prompt,
                        Some(context.cancel.clone()),
                        prepared.work_options,
                        prepared.launch,
                    )
                    .await;
                if let Some(forwarder) = forwarder {
                    forwarder.abort();
                }
                match run {
                    Ok(outcome) => match &outcome.store_error {
                        None => Self::background_task_outcome(&outcome.result),
                        Some(store_error) => {
                            let persisted = match &store {
                                Some(store) => store
                                    .load(&parent_session_id, work_id)
                                    .await
                                    .ok()
                                    .flatten()
                                    .filter(|record| record.run_id == run_id)
                                    .and_then(|record| record.terminal_result().cloned()),
                                None => None,
                            };
                            match persisted {
                                Some(result) => Self::background_task_outcome(&result),
                                None => {
                                    session.record_continuity_diagnostic(format!(
                                        "background work terminal was not persisted: {store_error}"
                                    ));
                                    crate::background::TaskOutcome::failed(format!(
                                        "work terminal was not persisted: {store_error}"
                                    ))
                                }
                            }
                        }
                    },
                    Err(error) => crate::background::TaskOutcome::failed(error.to_string()),
                }
            })
            .await
            .map_err(|error| crate::subagent::SubagentError::Agent {
                message: format!("cannot start background work: {error}"),
            })?;
        Ok(crate::subagent::BackgroundWorkHandle {
            task_id: handle.task_id,
            work_id,
            run_id,
            output_path: handle.output_path,
        })
    }

    /// `spawn_subagent_with_work` 与后台入口共用的预检。
    ///
    /// 这里只做“能否开始”的判定与记录构造，不运行任何子代理：执行所有权、store
    /// 回退、id 分配、请求校验、staged 边界都必须在创建后台任务之前同步失败。
    async fn prepare_work(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        mut runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        work_options: crate::subagent::WorkOptions,
    ) -> Result<PreparedWork, crate::subagent::SubagentError> {
        use crate::subagent::work::build_work_request;

        // 没有执行所有权时不能开新的 Work：`start_run` 会拒绝，durable 目录也可能
        // 属于另一个存活进程，claim 它会把对方正在使用的存储抢过来。
        if let Some(refusal) = self.execution_refusal() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("Cannot start a run: {refusal}"),
            });
        }
        let prompt = prompt.into();
        let parent_session_id = self.session_id();
        let mut work_options = work_options;
        // `recovery=resume` 的 Work 必须记在与 `resume_work` 默认读取的同一本账上：
        // 否则这里用进程内计数器发号、账本里却根本没有这条记录，后续 `resume_work`
        // 会拿着同一个数字去 durable 账本里恢复另一个 Work。显式注入的 store 仍然
        // 优先；默认 `recovery=fail` 路径保持 Phase 0 行为（没有显式 store 就不落账）。
        if work_options.recovery == crate::subagent::WorkRecovery::Resume
            && work_options.store.is_none()
        {
            work_options.store = self
                .durable_work_store()
                .map(|store| store as std::sync::Arc<dyn crate::subagent::WorkStore>);
            if work_options.store.is_none() {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "work resume requires a durable work store".to_string(),
                });
            }
        }
        let mut request_options = work_options.clone();
        if let Some(store) = &work_options.store
            && request_options.work_id.is_none()
        {
            request_options.work_id = Some(
                store
                    .allocate_work_id(&parent_session_id)
                    .await
                    .map_err(work_store_subagent_error)?,
            );
        }
        let request = build_work_request(
            &definition,
            &runtime_options,
            &prompt,
            std::path::Path::new(&self.core.cwd),
            &request_options,
        );
        request
            .validate()
            .map_err(|error| crate::subagent::SubagentError::Agent {
                message: error.to_string(),
            })?;
        // P3：Work 声明 Interactive 时才注入 Broker；Headless 保持 Ask→Deny。
        match request.approval {
            crate::subagent::WorkApproval::Interactive => {
                runtime_options.approval = crate::subagent::SubagentApprovalMode::Interactive;
                runtime_options.approval_broker = Some(self.core.approval_broker_handle());
                runtime_options.approval_binding = Some(crate::approval_broker::ApprovalBinding {
                    work_uid: None,
                    work_id: request.work_id.0,
                    run_id: request.run_id.0.clone(),
                    profile_hash: request.profile_hash.clone(),
                });
            }
            crate::subagent::WorkApproval::Headless => {
                runtime_options.approval = crate::subagent::SubagentApprovalMode::Headless;
                runtime_options.approval_broker = None;
                runtime_options.approval_binding = None;
            }
        }
        if request.resumable && runtime_options.session_dir.is_none() {
            return Err(crate::subagent::SubagentError::Agent {
                message: "resumable work requires a persistent subagent session directory"
                    .to_string(),
            });
        }
        // Phase 2 的边界：staged Work 没有单一 transcript，无法把“恢复到第几个
        // stage”表达成一条记录；worktree 会为每个 stage 各建一份工作区，改动无法
        // 跨 stage 累积。这些约束在启动前拒绝，而不是运行到一半才发现。
        if let Some(stages) = &definition.stages {
            // 程序化构造的 `AgentDefinition` 不经过 `DefinitionBuilder::finish`：非法
            // stage 图（consume 未产出、produces 为空、重名）会带进运行。启动前按
            // 同一套规则校验，错误文本与定义加载路径一致。
            if let Err(message) = crate::agent_definition::validate_stages(stages) {
                return Err(crate::subagent::SubagentError::Agent { message });
            }
            if request.resumable {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "staged work is not resumable; use recovery=fail".to_string(),
                });
            }
            let isolation = runtime_options.isolation.unwrap_or(definition.isolation);
            if isolation != crate::subagent::IsolationMode::Shared {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "staged work requires isolation=shared".to_string(),
                });
            }
            if runtime_options.fork {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "staged work does not support fork".to_string(),
                });
            }
            if runtime_options.session_id.is_some() || runtime_options.sidechain_id.is_some() {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "staged work creates one session per stage; fixed session ids are not supported"
                        .to_string(),
                });
            }
            if runtime_options.yield_contract.is_some() {
                return Err(crate::subagent::SubagentError::Agent {
                    message: "staged work derives yield contracts from stages".to_string(),
                });
            }
        }
        let clock: std::sync::Arc<dyn crate::subagent::WorkClock> = work_options
            .clock
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(crate::subagent::SystemWorkClock));
        // 记录先于生命周期构造：`createdAtMs` 必须与 `begin`、事件共用同一个时钟。
        let mut record = crate::subagent::WorkRecord::new(
            request.clone(),
            parent_session_id,
            Some(self.current_turn_id()),
            Some(std::process::id()),
            clock.now_ms(),
        );
        // 自定义隔离状态目录要在 `begin` 之前记进账本：子会话 header 要等首条消息
        // 才落盘，崩溃在这个窗口时 sweep 只能靠记录本身找到该目录。
        if let Some(state_dir) = &runtime_options.isolation_options.state_dir {
            record = record.with_isolation_state_dir(
                std::path::absolute(state_dir).unwrap_or_else(|_| state_dir.clone()),
            );
        }
        let launch = if definition.stages.is_some() {
            WorkLaunch::Stages {
                definition,
                runtime_options,
            }
        } else {
            WorkLaunch::Fresh {
                definition,
                runtime_options,
            }
        };
        Ok(PreparedWork {
            request,
            record,
            prompt,
            work_options,
            launch,
        })
    }

    /// 把 Work 账本的权威终态映射成后台 attempt 的 `TaskOutcome`。
    ///
    /// 后台 task 记录不是权威状态：它只承载本次 attempt 的输出与通知。映射必须
    /// 覆盖 `WorkTerminal` 的全部变体，`Suspended`/`Skipped` 没有对应的 task 状态，
    /// 按失败上报并保留原因。
    fn background_task_outcome(
        result: &crate::subagent::WorkResult,
    ) -> crate::background::TaskOutcome {
        use crate::background::{BackgroundTaskStatus, TaskOutcome, TaskUsage};
        use crate::subagent::WorkTerminal;

        let (status, reason, exit_code) = match &result.terminal {
            WorkTerminal::Success { .. } => (BackgroundTaskStatus::Completed, None, Some(0)),
            // 崩溃恢复落定的 Work 与 `recovery=fail` 共用 `Failed` 变体，靠
            // `stopReason=interrupted` 区分。后台 attempt 应报 Interrupted，而不是
            // 普通 Failed——两者在面板与通知里的恢复语义不同。
            WorkTerminal::Failed {
                stop_reason: Some(reason),
                ..
            } if reason == "interrupted" => (
                BackgroundTaskStatus::Interrupted,
                Some("process_lost".to_string()),
                None,
            ),
            WorkTerminal::Failed { error, .. } => {
                (BackgroundTaskStatus::Failed, Some(error.clone()), None)
            }
            WorkTerminal::Cancelled { reason } => (
                BackgroundTaskStatus::Cancelled,
                Some(reason.clone().unwrap_or_else(|| "cancelled".to_string())),
                None,
            ),
            WorkTerminal::TimedOut { reason } => {
                (BackgroundTaskStatus::TimedOut, reason.clone(), None)
            }
            WorkTerminal::Suspended { reason } => {
                (BackgroundTaskStatus::Failed, Some(reason.clone()), None)
            }
            WorkTerminal::Skipped { reason } => {
                (BackgroundTaskStatus::Failed, Some(reason.clone()), None)
            }
        };
        let output = match &result.terminal {
            WorkTerminal::Success {
                output: Some(value),
            } => format!(
                "{}\n",
                kiana_json::stringify(&kiana_json::normalize_numbers(value.clone()))
            ),
            _ => String::new(),
        };
        TaskOutcome {
            status,
            reason,
            exit_code,
            output,
            usage: TaskUsage {
                input_tokens: result.usage.input_tokens,
                output_tokens: result.usage.output_tokens,
                total_tokens: result.usage.total_tokens,
            },
            acceptance: result
                .acceptance
                .as_ref()
                .map(|acceptance| acceptance.report.clone()),
        }
    }

    /// 后台 attempt 已随进程丢失、但 Work 仍可能被显式恢复时写入的 task 终态。
    fn background_attempt_never_started() -> crate::background::TaskOutcome {
        crate::background::TaskOutcome {
            status: crate::background::BackgroundTaskStatus::Interrupted,
            reason: Some("never_started".to_string()),
            exit_code: None,
            output: String::new(),
            usage: crate::background::TaskUsage::default(),
            acceptance: None,
        }
    }

    fn background_attempt_interrupted() -> crate::background::TaskOutcome {
        crate::background::TaskOutcome {
            status: crate::background::BackgroundTaskStatus::Interrupted,
            reason: Some("process_lost".to_string()),
            exit_code: None,
            output: String::new(),
            usage: crate::background::TaskUsage::default(),
            acceptance: None,
        }
    }

    /// Work 生命周期：登记 → `begin`（Running）→ 事件 → 准备运行时 →
    /// `attach_session` → 运行 → `finish`（Terminal）。
    ///
    /// 新建与显式恢复只在“如何得到运行时”上不同；写前记录、超时映射、失败落定与
    /// store 错误上报必须完全一致，因此共用这一条路径。声明式 stage 流水线
    /// （`WorkLaunch::Stages`）在同一生命周期里执行，只是“运行”由多个 stage 组成。
    async fn run_work_lifecycle(
        &self,
        request: crate::subagent::WorkRequest,
        record: crate::subagent::WorkRecord,
        prompt: String,
        cancel: Option<tokio_util::sync::CancellationToken>,
        work_options: crate::subagent::WorkOptions,
        launch: WorkLaunch,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        use crate::subagent::work::{SystemWorkClock, WorkClock, WorkEventKind, emit_work_event};
        use crate::subagent::work_store::{WorkBegin, WorkLiveGuard};

        let parent_session_id = record.parent_session_id.clone();
        let started_at_ms = record.created_at_ms;
        let clock: std::sync::Arc<dyn WorkClock> = work_options
            .clock
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(SystemWorkClock));
        let mut seq = 0u64;

        // 先登记活 Work，再写 Running 记录：否则并发的 `recover_work` 可能在 begin
        // 与登记之间看到“pid 属于本进程、登记表却没有”的记录，把它误判为崩溃遗留。
        let _work_live = work_options
            .store
            .as_ref()
            .map(|_| WorkLiveGuard::register(&parent_session_id, request.work_id, &request.run_id));
        let resumed_from = record.resumed_from;
        if let Some(store) = &work_options.store {
            match store
                .begin(record)
                .await
                .map_err(work_store_subagent_error)?
            {
                WorkBegin::Started(_) => {}
                WorkBegin::Existing(existing) => {
                    return Err(crate::subagent::SubagentError::WorkAlreadyExists {
                        work_id: existing.work_id.0,
                        status: existing.status().to_string(),
                        run_id: existing.run_id.0.clone(),
                    });
                }
                WorkBegin::AlreadyResumed(existing) => {
                    return Err(crate::subagent::SubagentError::WorkAlreadyResumed {
                        resumed_from: resumed_from.map(|work_id| work_id.0).unwrap_or_default(),
                        existing_work_id: existing.work_id.0,
                    });
                }
            }
        }

        emit_work_event(
            &work_options.event_sink,
            &clock,
            &request,
            &mut seq,
            WorkEventKind::Created,
        );
        emit_work_event(
            &work_options.event_sink,
            &clock,
            &request,
            &mut seq,
            WorkEventKind::Started {
                profile: request.profile.clone(),
            },
        );

        // 超时只取消子代理的 `CancellationToken`，不 drop future；这样 run 仍能写出
        // 终态与 transcript，WorkResult 可以把 Cancelled 映射为 TimedOut。
        //
        // 计时从进入生命周期开始：`prepare`（worktree / reflink / transcript 打开）
        // 是不可取消的同步调用，无法被打断，但它的耗时会从剩余预算里扣除，不能让
        // `timeoutSeconds` 被准备阶段绕过。
        let timed_out = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let child_cancel = cancel.clone().unwrap_or_default().child_token();
        // `timeoutSeconds` 是宿主给的值，可能是任意大的数；`Instant + Duration`
        // 溢出会 panic。溢出时按“没有截止时间”处理并留下诊断，Work 仍会启动。
        let now = std::time::Instant::now();
        let deadline = work_options.timeout_seconds.and_then(|seconds| {
            let deadline = now.checked_add(std::time::Duration::from_secs(seconds));
            if deadline.is_none() {
                self.record_continuity_diagnostic(format!(
                    "work {} timeout {}s exceeds the clock range; running without a deadline",
                    request.work_id.0, seconds
                ));
            }
            deadline
        });

        // 声明式流水线没有单个运行时：每个 stage 自己准备、运行。所有 stage 结束后
        // 统一走 `finish_work_outcome`，终态、事件与 store 错误语义与单运行时一致。
        if let WorkLaunch::Stages {
            definition,
            runtime_options,
        } = launch
        {
            // Work 级超时对 staged 同样有效：它取消 `child_cancel`，stage 的子 token
            // 随之取消。没有这个定时器，未声明 stage 预算的流水线可以无限超期。
            let timer = deadline.map(|deadline| {
                let timed_out = std::sync::Arc::clone(&timed_out);
                let token = child_cancel.clone();
                tokio::spawn(async move {
                    tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
                    timed_out.store(true, std::sync::atomic::Ordering::SeqCst);
                    token.cancel();
                })
            });
            let run = self
                .run_staged_work(
                    &request,
                    definition,
                    runtime_options,
                    prompt,
                    child_cancel.clone(),
                    deadline,
                    &clock,
                    started_at_ms,
                )
                .await;
            if let Some(timer) = timer {
                timer.abort();
            }
            return Self::finish_work_outcome(
                &work_options,
                &request,
                &parent_session_id,
                started_at_ms,
                &clock,
                &mut seq,
                run,
                &timed_out,
                cancel.as_ref(),
                None,
                resumed_from,
            )
            .await;
        }

        let model = match self.resolve_subagent_model(launch.definition()) {
            Ok(model) => model,
            Err(error) => {
                return Self::finish_work_outcome(
                    &work_options,
                    &request,
                    &parent_session_id,
                    started_at_ms,
                    &clock,
                    &mut seq,
                    Err(error),
                    &timed_out,
                    cancel.as_ref(),
                    None,
                    resumed_from,
                )
                .await;
            }
        };
        let runtime = match launch.prepare(self) {
            Ok(runtime) => std::sync::Arc::new(runtime),
            Err(error) => {
                return Self::finish_work_outcome(
                    &work_options,
                    &request,
                    &parent_session_id,
                    started_at_ms,
                    &clock,
                    &mut seq,
                    Err(error),
                    &timed_out,
                    cancel.as_ref(),
                    None,
                    resumed_from,
                )
                .await;
            }
        };
        let timer = deadline.map(|deadline| {
            let timed_out = std::sync::Arc::clone(&timed_out);
            let token = child_cancel.clone();
            tokio::spawn(async move {
                // 截止时间在 `prepare` 之前就已确定；已经过期时立即触发。
                tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
                timed_out.store(true, std::sync::atomic::Ordering::SeqCst);
                token.cancel();
            })
        });
        let session_file = runtime.session_file();
        if let (Some(store), Some(file)) = (&work_options.store, session_file.clone())
            && let Err(error) = store
                .attach_session(&parent_session_id, request.work_id, &request.run_id, &file)
                .await
        {
            if let Some(timer) = timer {
                timer.abort();
            }
            let error = crate::subagent::SubagentError::Agent {
                message: format!("work store error: {error}"),
            };
            return Self::finish_work_outcome(
                &work_options,
                &request,
                &parent_session_id,
                started_at_ms,
                &clock,
                &mut seq,
                Err(error),
                &timed_out,
                cancel.as_ref(),
                Some(file),
                resumed_from,
            )
            .await;
        }

        let run = self
            .run_prepared_subagent(runtime, model, prompt, Some(child_cancel))
            .await;
        if let Some(timer) = timer {
            timer.abort();
        }
        Self::finish_work_outcome(
            &work_options,
            &request,
            &parent_session_id,
            started_at_ms,
            &clock,
            &mut seq,
            run,
            &timed_out,
            cancel.as_ref(),
            session_file,
            resumed_from,
        )
        .await
    }

    /// 顺序执行声明式 stage 流水线。
    ///
    /// 每个 stage 都是一次独立子代理运行（owner 定义、独立会话），共享父 cwd；
    /// artifact 通过提示词传递，`yield` 契约由 `stages` 派生。最后一个 stage 的
    /// transcript 与全部 usage/receipt/执行记录汇总成 Work 的 outcome。
    ///
    /// 所有失败路径都**合成**终态返回而不是抛错：已完成 stage 的 usage、receipt、
    /// 执行记录与 transcript 必须保留，Work 级 acceptance 也必须在每条路径上用
    /// 宿主声明的 criteria 判定（stage 自己的 exit-criteria 报告不能进 WorkResult）。
    #[allow(clippy::too_many_arguments)]
    async fn run_staged_work(
        &self,
        request: &crate::subagent::WorkRequest,
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: String,
        cancel: tokio_util::sync::CancellationToken,
        deadline: Option<std::time::Instant>,
        clock: &std::sync::Arc<dyn crate::subagent::WorkClock>,
        started_at_ms: u64,
    ) -> Result<crate::subagent::SubagentRunOutcome, crate::subagent::SubagentError> {
        use crate::agent_definition::StageArtifact;
        use crate::subagent::{SubagentTerminal, SubagentTerminalState, SubagentUsage};

        let Some(stages) = definition
            .stages
            .clone()
            .filter(|stages| !stages.is_empty())
        else {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("agent `{}` has no stages", definition.name),
            });
        };
        let total = stages.len();
        let mut artifacts: std::collections::BTreeMap<StageArtifact, kiana_ai::types::JsonValue> =
            std::collections::BTreeMap::new();
        let mut usage = SubagentUsage::default();
        let mut receipts: Vec<crate::subagent::ToolReceipt> = Vec::new();
        let mut executions: Vec<crate::acceptance::ExecutionRecord> = Vec::new();
        // 每个 stage runtime 的 receipt.seq 都从 1 开始；直接串联会让 `tests_passed`
        // 的“最新一次匹配”选中前一个 stage 的旧执行。跨 stage 重新编号成单调序列。
        let mut next_execution_seq = 1u64;
        // 证据（receipts）与执行记录是两套独立视图，同样必须跨 stage 单调。
        let mut next_receipt_seq = 1u64;
        // Work 级 token 预算跨 stage 共享；记录前面 stage 已消耗的可计费 token。
        let mut work_budget_used = 0u64;
        let mut last_outcome: Option<crate::subagent::SubagentRunOutcome> = None;
        let mut last_session_file: Option<String> = None;
        // staged review 的严重度门禁（ADR-009）：跨 stage 累积，收尾时统一应用。
        let mut review_gate = crate::subagent::stages::ReviewGateSummary::default();

        for (index, stage) in stages.iter().enumerate() {
            // 取消/超时后不再为后续 stage 解析 owner、准备运行时。准备失败会被合成
            // 为 Failed，把已经发生的取消/超时改写成失败终态；这里直接按取消收尾，
            // 由 `finish_work_outcome` 决定最终是 Cancelled 还是 TimedOut。
            if cancel.is_cancelled() {
                let terminal =
                    SubagentTerminalState::with_terminal(SubagentTerminal::Cancelled, None);
                return Ok(self.finalize_staged_outcome(
                    request,
                    last_outcome.take(),
                    Some(terminal),
                    usage,
                    receipts,
                    &executions,
                    last_session_file,
                    &review_gate,
                ));
            }
            // owner 定义不递归执行自己的 `stages`；owner 名不存在时由加载器报错。
            // 未显式指定 owner 的 review stage 缺省使用只读内建 reviewer（ADR-009），
            // 不能落回可能带写/执行工具的声明者。
            let owner_name = stage
                .owner
                .as_deref()
                .or_else(|| crate::subagent::stages::default_stage_owner(stage));
            let mut owner = match match owner_name {
                Some(owner) if owner != definition.name => self.load_subagent_definition(owner),
                _ => Ok(definition.clone()),
            } {
                Ok(owner) => owner,
                Err(error) => {
                    let terminal = SubagentTerminalState::failed(
                        Self::stage_run_error(&stage.name, error).to_string(),
                    );
                    return Ok(self.finalize_staged_outcome(
                        request,
                        last_outcome.take(),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            };
            owner.stages = None;
            // 与启动前预检使用同一个有效隔离值：运行时 override 优先于 owner 声明。
            // staged 流水线无法为单个 stage 建工作区，因此有效值必须是 shared；只看
            // `owner.isolation` 会让 `isolation=worktree` 的定义 + 运行时 shared
            // override 通过预检后在第一个 stage 才失败。
            let effective_isolation = runtime_options.isolation.unwrap_or(owner.isolation);
            if effective_isolation != crate::subagent::IsolationMode::Shared {
                let terminal = SubagentTerminalState::failed(format!(
                    "stage `{}` owner `{}` requires isolation={}; staged workflows require shared isolation",
                    stage.name, owner.name, effective_isolation
                ));
                return Ok(self.finalize_staged_outcome(
                    request,
                    last_outcome.take(),
                    Some(terminal),
                    usage,
                    receipts,
                    &executions,
                    last_session_file,
                    &review_gate,
                ));
            }
            if let Some(max_turns) = stage.budget.max_turns {
                owner.max_turns = Some(max_turns);
            }
            let model = match self.resolve_subagent_model(&owner) {
                Ok(model) => model,
                Err(error) => {
                    let terminal = SubagentTerminalState::failed(
                        Self::stage_run_error(&stage.name, error).to_string(),
                    );
                    return Ok(self.finalize_staged_outcome(
                        request,
                        last_outcome.take(),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            };
            let mut options = runtime_options.clone();
            // 每个 stage 独立会话；调用方固定的 id 会在 stage 之间冲突。
            options.session_id = None;
            options.sidechain_id = None;
            // stage 共享父 cwd（owner 的隔离声明已在上方校验为 shared）。
            options.isolation = Some(crate::subagent::IsolationMode::Shared);
            options.token_budget = Self::staged_stage_token_budget(
                stage.budget.token_budget,
                runtime_options.token_budget,
                work_budget_used,
            );
            options.acceptance_criteria = stage.exit_criteria.clone();
            options.yield_contract = Some(crate::subagent::stages::stage_yield_contract(stage));
            let runtime = match self.prepare_subagent(owner, options) {
                Ok(runtime) => std::sync::Arc::new(runtime),
                Err(error) => {
                    let terminal = SubagentTerminalState::failed(
                        Self::stage_run_error(&stage.name, error).to_string(),
                    );
                    return Ok(self.finalize_staged_outcome(
                        request,
                        last_outcome.take(),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            };
            let execution_runtime = std::sync::Arc::clone(&runtime);
            let stage_cancel = cancel.child_token();
            let stage_timed_out = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stage_timer = match stage.budget.timeout_seconds {
                Some(seconds) => {
                    let now = std::time::Instant::now();
                    match now.checked_add(std::time::Duration::from_secs(seconds)) {
                        // 只有严格早于 Work 截止时间的 stage deadline 才单独 arm：
                        // 两个定时器落在同一 Instant 时，谁先被调度谁就把终态改写成
                        // 自己的 reason/预算归属。Work 截止时间不晚于 stage 时，超时
                        // 归 Work 级，由 `finish_work_outcome` 统一映射。
                        Some(stage_deadline)
                            if Self::stage_deadline_precedes_work(stage_deadline, deadline) =>
                        {
                            let timed_out = std::sync::Arc::clone(&stage_timed_out);
                            let token = stage_cancel.clone();
                            Some(tokio::spawn(async move {
                                tokio::time::sleep_until(tokio::time::Instant::from_std(
                                    stage_deadline,
                                ))
                                .await;
                                timed_out.store(true, std::sync::atomic::Ordering::SeqCst);
                                token.cancel();
                            }))
                        }
                        Some(_) => None,
                        None => {
                            self.record_continuity_diagnostic(format!(
                                "stage `{}` timeout {}s exceeds the clock range; \
                                 running without a stage deadline",
                                stage.name, seconds
                            ));
                            None
                        }
                    }
                }
                None => None,
            };
            let stage_prompt = crate::subagent::stages::build_stage_prompt(
                &prompt, stage, index, total, &artifacts,
            );
            let run = self
                .run_prepared_subagent(runtime, model, stage_prompt, Some(stage_cancel))
                .await;
            if let Some(timer) = stage_timer {
                timer.abort();
            }
            let mut outcome = match run {
                Ok(outcome) => outcome,
                Err(error) => {
                    let terminal = SubagentTerminalState::failed(
                        Self::stage_run_error(&stage.name, error).to_string(),
                    );
                    return Ok(self.finalize_staged_outcome(
                        request,
                        last_outcome.take(),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            };
            work_budget_used = work_budget_used.saturating_add(
                outcome
                    .usage
                    .input_tokens
                    .saturating_add(outcome.usage.output_tokens)
                    .saturating_add(outcome.usage.cache_read_tokens)
                    .saturating_add(outcome.usage.cache_write_tokens),
            );
            usage.add_snapshot(&outcome.usage);
            // 每个 stage 的 receipt.seq 也从 1 开始；直接拼接会让 Work evidence 出现
            // 重复序号，审计无法排序/去重。与 execution seq 一样跨 stage 重新编号。
            for receipt in &mut outcome.receipts {
                receipt.seq = next_receipt_seq;
                next_receipt_seq = next_receipt_seq.saturating_add(1);
                receipts.push(receipt.clone());
            }
            let mut stage_executions = execution_runtime.execution_records();
            for execution in &mut stage_executions {
                execution.receipt.seq = next_execution_seq;
                next_execution_seq = next_execution_seq.saturating_add(1);
            }
            executions.extend(stage_executions);
            if let Some(file) = outcome.session_file.clone() {
                last_session_file = Some(file);
            }

            // Review gate：产出即持久化，不等 stage 终态或 exit-criteria 判定。stage
            // 已经 yield 的 findings 不能因为自身随后失败、取消或超时而丢失；写入后
            // 严格回读，缺失/非法/陈旧都按 reject。
            match crate::subagent::stages::review_findings_from_output(
                stage,
                outcome.output.as_ref(),
            ) {
                Ok(None) => {}
                Ok(Some(findings)) => {
                    // 即使随后 persist 失败，finding 也已经进入门禁汇总：Work 本来
                    // 就会因 persist 失败而失败，汇总保证审计视图不丢。
                    review_gate.observe(&findings);
                    if let Err(message) = crate::subagent::stages::persist_review(
                        std::path::Path::new(&self.core.cwd),
                        &self.session_id(),
                        request.work_id,
                        &request.run_id,
                        stage,
                        &findings,
                        started_at_ms,
                        clock.now_ms(),
                    ) {
                        outcome.output =
                            Some(crate::subagent::stages::artifacts_to_json(&artifacts));
                        let terminal =
                            SubagentTerminalState::failed(format!("review rejected: {message}"));
                        return Ok(self.finalize_staged_outcome(
                            request,
                            Some(outcome),
                            Some(terminal),
                            usage,
                            receipts,
                            &executions,
                            last_session_file,
                            &review_gate,
                        ));
                    }
                }
                Err(message) => {
                    let terminal = SubagentTerminalState::failed(message);
                    return Ok(self.finalize_staged_outcome(
                        request,
                        Some(outcome),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            }

            // stage 预算超时：把这次运行标成 TimedOut（Work 级取消/超时保持原终态）。
            if Self::stage_deadline_won(
                stage_timed_out.load(std::sync::atomic::Ordering::SeqCst),
                cancel.is_cancelled(),
                outcome.terminal.terminal,
            ) {
                let terminal = SubagentTerminalState::with_terminal(
                    SubagentTerminal::TimedOut,
                    Some(format!(
                        "stage `{}` timed out after {}s",
                        stage.name,
                        stage.budget.timeout_seconds.unwrap_or_default()
                    )),
                );
                return Ok(self.finalize_staged_outcome(
                    request,
                    Some(outcome),
                    Some(terminal),
                    usage,
                    receipts,
                    &executions,
                    last_session_file,
                    &review_gate,
                ));
            }
            match outcome.terminal.terminal {
                SubagentTerminal::Cancelled
                | SubagentTerminal::TimedOut
                | SubagentTerminal::PollingTimedOut => {
                    // Work 级取消或超时：保留原始终态，后续 stage 不再执行。
                    return Ok(self.finalize_staged_outcome(
                        request,
                        Some(outcome),
                        None,
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
                SubagentTerminal::Failed => {
                    let error = outcome
                        .terminal
                        .error
                        .clone()
                        .unwrap_or_else(|| "subagent failed".to_string());
                    outcome.terminal.error = Some(format!("stage `{}`: {error}", stage.name));
                    return Ok(self.finalize_staged_outcome(
                        request,
                        Some(outcome),
                        None,
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
                SubagentTerminal::Completed => {}
            }
            // exit criteria 是硬门禁：声明了 criteria 时 `Passed` 才算通过；`Unverified`
            // 表示无法确定性判定，不能静默放行。
            if !stage.exit_criteria.is_empty() {
                let status = outcome.acceptance.as_ref().map(|report| report.status);
                if status != Some(crate::acceptance::AcceptanceStatus::Passed) {
                    let (label, details) = match (status, outcome.acceptance.as_ref()) {
                        (Some(crate::acceptance::AcceptanceStatus::Failed), Some(report)) => (
                            "failed",
                            report
                                .leaves
                                .iter()
                                .filter(|leaf| leaf.checked && !leaf.holds)
                                .map(|leaf| leaf.criterion.clone())
                                .collect::<Vec<_>>(),
                        ),
                        (Some(_), Some(report)) => ("unverified", report.unchecked.clone()),
                        _ => ("unverified", stage.exit_criteria.clone()),
                    };
                    let terminal = SubagentTerminalState::failed(format!(
                        "stage `{}` exit criteria {label}: {}",
                        stage.name,
                        if details.is_empty() {
                            "no criterion could be evaluated".to_string()
                        } else {
                            details.join("; ")
                        }
                    ));
                    return Ok(self.finalize_staged_outcome(
                        request,
                        Some(outcome),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            }
            let produced = match crate::subagent::stages::collect_stage_artifacts(
                stage,
                outcome.output.as_ref(),
            ) {
                Ok(produced) => produced,
                Err(message) => {
                    let terminal = SubagentTerminalState::failed(message);
                    return Ok(self.finalize_staged_outcome(
                        request,
                        Some(outcome),
                        Some(terminal),
                        usage,
                        receipts,
                        &executions,
                        last_session_file,
                        &review_gate,
                    ));
                }
            };
            for (artifact, value) in produced {
                artifacts.insert(artifact, value);
            }
            // review.json 已在 stage 收尾时持久化（见上面的产出即持久化）。
            last_outcome = Some(outcome);
        }

        let Some(outcome) = last_outcome else {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("agent `{}` has no stages", definition.name),
            });
        };
        let mut outcome = self.finalize_staged_outcome(
            request,
            Some(outcome),
            None,
            usage,
            receipts,
            &executions,
            last_session_file,
            &review_gate,
        );
        outcome.output = Some(crate::subagent::stages::artifacts_to_json(&artifacts));
        Ok(outcome)
    }

    /// stage 循环的早退收尾：保留已累积的 usage / receipt / 执行记录与最后一个
    /// stage 的 transcript，并用 Work 级 criteria 重新判定 acceptance。
    ///
    /// `terminal` 为 `Some` 时替换终态；为 `None` 时保留 outcome 原终态（取消/超时/
    /// stage 自身失败）。stage 自己的 exit-criteria 报告不能进 WorkResult：宿主没有
    /// 声明那些 criteria。
    #[allow(clippy::too_many_arguments)]
    fn finalize_staged_outcome(
        &self,
        request: &crate::subagent::WorkRequest,
        outcome: Option<crate::subagent::SubagentRunOutcome>,
        terminal: Option<crate::subagent::SubagentTerminalState>,
        usage: crate::subagent::SubagentUsage,
        receipts: Vec<crate::subagent::ToolReceipt>,
        executions: &[crate::acceptance::ExecutionRecord],
        session_file: Option<String>,
        review_gate: &crate::subagent::stages::ReviewGateSummary,
    ) -> crate::subagent::SubagentRunOutcome {
        let acceptance = crate::acceptance::evaluate_acceptance(
            &request.acceptance_criteria,
            &crate::acceptance::AcceptanceContext::new(
                std::path::Path::new(&self.core.cwd),
                executions,
            ),
        );
        let mut outcome = outcome.unwrap_or_else(|| crate::subagent::SubagentRunOutcome {
            terminal: crate::subagent::SubagentTerminalState::failed("staged workflow failed"),
            messages: Vec::new(),
            usage,
            receipts: Vec::new(),
            output: None,
            acceptance: None,
            session_file: None,
            isolation: None,
            link: crate::subagent::SubagentLink::new(
                self.session_id(),
                format!("work:{}", request.work_id.0),
                format!("work:{}-sidechain", request.work_id.0),
                request.profile.clone(),
                request.depth,
            ),
            review_gate: None,
        });
        match terminal {
            Some(terminal) => outcome.terminal = terminal.with_usage(usage),
            None => outcome.terminal.usage = usage,
        }
        outcome.usage = usage;
        outcome.receipts = receipts;
        outcome.acceptance = Some(acceptance);
        outcome.session_file = session_file;
        outcome.review_gate = (!review_gate.is_empty()).then(|| review_gate.clone());
        // ADR-009：review 的 error finding 是阻断级。Cancelled / TimedOut / Failed
        // 是更高优先级的运行事实，只有“本来成功”的 Work 会被改写成 Failed。
        if review_gate.blocks()
            && outcome.terminal.terminal == crate::subagent::SubagentTerminal::Completed
        {
            let usage = outcome.terminal.usage;
            outcome.terminal =
                crate::subagent::SubagentTerminalState::failed(review_gate.blocking_message())
                    .with_usage(usage);
        }
        outcome
    }

    /// Work 运行的统一收尾：成功映射为 `WorkResult` 并落定；失败先归还恢复锚点，
    /// 再落一条失败记录。新建、恢复与 staged 流水线共用这条路径。
    #[allow(clippy::too_many_arguments)]
    async fn finish_work_outcome(
        work_options: &crate::subagent::WorkOptions,
        request: &crate::subagent::WorkRequest,
        parent_session_id: &str,
        started_at_ms: u64,
        clock: &std::sync::Arc<dyn crate::subagent::WorkClock>,
        seq: &mut u64,
        run: Result<crate::subagent::SubagentRunOutcome, crate::subagent::SubagentError>,
        timed_out: &std::sync::atomic::AtomicBool,
        cancel: Option<&tokio_util::sync::CancellationToken>,
        session_file: Option<String>,
        resumed_from: Option<crate::subagent::WorkId>,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        use crate::subagent::work::{WorkEventKind, WorkResult, emit_work_event};

        let outcome = match run {
            Ok(outcome) => outcome,
            Err(error) => {
                // 先落定终态、再归还锚点。反过来会出现“Running 且已经没有锚点”
                // 的记录：它在 recovery=resume 下与原记录同时可恢复，两个 runtime
                // 会追加同一个 child JSONL。落定失败时保留锚点（交给启动恢复），
                // 终态写成功后才释放；释放失败会留下一个非 Success 终态，
                // `recover_work` 的修复会按同一策略再次归还。
                let finish_error = Self::finish_failed_work(
                    work_options,
                    request,
                    parent_session_id,
                    started_at_ms,
                    clock,
                    seq,
                    error.to_string(),
                    session_file,
                )
                .await;
                if finish_error.is_some() {
                    return Err(attach_work_store_error(error, finish_error));
                }
                let release_error = Self::release_resume_claim(
                    work_options,
                    request,
                    parent_session_id,
                    resumed_from,
                )
                .await;
                return Err(attach_work_store_error(error, release_error));
            }
        };
        let finished_at_ms = clock.now_ms();
        let mut result = WorkResult::from_outcome(request, &outcome, started_at_ms, finished_at_ms);
        // 外部取消优先于超时：两者同时触发时保留 Cancelled，不能把调用方
        // 主动取消伪装成超时。
        let parent_cancelled = cancel.is_some_and(|token| token.is_cancelled());
        result.terminal = apply_work_timeout(
            result.terminal,
            timed_out.load(std::sync::atomic::Ordering::SeqCst),
            parent_cancelled,
        );
        // 事件是提交的投影（Phase 3）：先做终态 CAS，只有真的写入（或没有账本）
        // 才投影 Acceptance/Terminal。CAS 失败时 Work 仍是 Running，投影 Terminal
        // 会让事件流与权威记录分叉。
        let (finish_error, release_error) = match &work_options.store {
            Some(store) => {
                let finish_error =
                    work_finish_store_error(store.finish(parent_session_id, &result).await);
                // Success 与“仍可恢复的 interrupted tip”保留锚点；其余终态归还，
                // 否则 `recovery=resume` 的后继失败/取消/超时后原记录永久不可重试。
                let release_error = if finish_error.is_none()
                    && resumed_from.is_some()
                    && !terminal_keeps_resume_anchor(
                        &result.terminal,
                        request.resumable,
                        result.session_file.as_deref(),
                    ) {
                    store
                        .release_resume(parent_session_id, request.work_id, &request.run_id)
                        .await
                        .err()
                } else {
                    None
                };
                (finish_error, release_error)
            }
            None => (None, None),
        };
        if finish_error.is_none() {
            emit_work_event(
                &work_options.event_sink,
                clock,
                request,
                seq,
                WorkEventKind::AcceptanceEvaluated {
                    status: result
                        .acceptance
                        .as_ref()
                        .map(|acceptance| acceptance.report.status.as_str().to_string())
                        .unwrap_or_else(|| "unverified".to_string()),
                },
            );
            emit_work_event(
                &work_options.event_sink,
                clock,
                request,
                seq,
                WorkEventKind::Terminal {
                    status: result.terminal.status().to_string(),
                },
            );
        }
        let store_error = match (finish_error.map(|error| error.to_string()), release_error) {
            (None, None) => None,
            (Some(finish), None) => Some(finish),
            (None, Some(release)) => Some(release.to_string()),
            (Some(finish), Some(release)) => Some(format!("{finish}; {release}")),
        };
        Ok(crate::subagent::WorkRunOutcome {
            request: request.clone(),
            result,
            outcome,
            store_error,
        })
    }

    /// 给准备阶段的错误加上 stage 前缀（成功运行的失败走合成终态，不经过这里）。
    fn stage_run_error(
        stage: &str,
        error: crate::subagent::SubagentError,
    ) -> crate::subagent::SubagentError {
        crate::subagent::SubagentError::Agent {
            message: format!("stage `{stage}`: {error}"),
        }
    }

    /// stage 实际可用的 token 预算。
    ///
    /// 调用方声明的 Work 级预算跨 stage 共享：每个 stage 只能拿到扣除前面 stage
    /// 已消耗后的余额；stage 自己的预算只能进一步收紧，不能放大。
    fn staged_stage_token_budget(
        stage_budget: Option<u64>,
        work_budget: Option<u64>,
        work_budget_used: u64,
    ) -> Option<u64> {
        let remaining = work_budget.map(|limit| limit.saturating_sub(work_budget_used));
        match (stage_budget, remaining) {
            (Some(stage), Some(remaining)) => Some(stage.min(remaining)),
            (Some(stage), None) => Some(stage),
            (None, Some(remaining)) => Some(remaining),
            (None, None) => None,
        }
    }

    /// stage 预算定时器是否真的决定了终态。
    ///
    /// stage 定时器只为**严格早于** Work 截止时间的预算 arm（见 `run_staged_work`），
    /// 因此两个定时器落在同一 Instant 时不会互相改写终态归属。定时器取消与 stage
    /// 收尾仍会竞争：已经 `Completed` 的运行（取消生效前已收尾）与 Work 级取消
    /// （host cancel / Work deadline）都优先于 stage 超时，否则会把成功结果或宿主
    /// 主动取消改写成 `TimedOut`，并丢掉已产出的 artifact。
    fn stage_deadline_won(
        stage_timed_out: bool,
        work_cancelled: bool,
        terminal: crate::subagent::SubagentTerminal,
    ) -> bool {
        stage_timed_out
            && !work_cancelled
            && terminal != crate::subagent::SubagentTerminal::Completed
    }

    /// stage 预算是否严格早于 Work 截止时间（没有 Work 截止时间时总是由 stage 决定）。
    ///
    /// 相等也不行：两个定时器在同一 Instant 到期时谁先被调度取决于运行时，stage
    /// 先跑会把 Work 级超时改写成 stage 的 reason 与预算归属。
    fn stage_deadline_precedes_work(
        stage_deadline: std::time::Instant,
        work_deadline: Option<std::time::Instant>,
    ) -> bool {
        work_deadline.is_none_or(|work| stage_deadline < work)
    }

    /// 后继在真正开始运行前失败时，把 `begin` 占用的恢复锚点还回去。
    ///
    /// `begin` 先于 `prepare` 是为了在账本事务里原子占用锚点（并发恢复只有一个
    /// 赢家）；但打开 transcript / 准备隔离工作区失败时这次后继从未执行，锚点若继续
    /// 被它占着，宿主就永远无法重试同一个原记录。
    async fn release_resume_claim(
        work_options: &crate::subagent::WorkOptions,
        request: &crate::subagent::WorkRequest,
        parent_session_id: &str,
        resumed_from: Option<crate::subagent::WorkId>,
    ) -> Option<crate::subagent::WorkStoreError> {
        resumed_from?;
        work_options
            .store
            .as_ref()?
            .release_resume(parent_session_id, request.work_id, &request.run_id)
            .await
            .err()
    }

    /// 在运行前失败时落定 Work 记录并发 Terminal 事件。
    #[allow(clippy::too_many_arguments)]
    async fn finish_failed_work(
        work_options: &crate::subagent::WorkOptions,
        request: &crate::subagent::WorkRequest,
        parent_session_id: &str,
        started_at_ms: u64,
        clock: &std::sync::Arc<dyn crate::subagent::WorkClock>,
        seq: &mut u64,
        message: String,
        session_file: Option<String>,
    ) -> Option<crate::subagent::WorkStoreError> {
        let mut result =
            crate::subagent::WorkResult::failure(request, message, started_at_ms, clock.now_ms());
        result.session_file = session_file;
        let finish_error = match &work_options.store {
            Some(store) => work_finish_store_error(store.finish(parent_session_id, &result).await),
            None => None,
        };
        // 与成功路径一致：只有终态 CAS 成功（或没有账本）才投影 Terminal。
        if finish_error.is_none() {
            crate::subagent::work::emit_work_event(
                &work_options.event_sink,
                clock,
                request,
                seq,
                crate::subagent::WorkEventKind::Terminal {
                    status: result.terminal.status().to_string(),
                },
            );
        }
        finish_error
    }

    /// 按名字加载定义并启动带 Work envelope 的子代理。
    pub async fn spawn_named_subagent_with_work(
        &self,
        name: &str,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
        work_options: crate::subagent::WorkOptions,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        let definition = self.load_subagent_definition(name)?;
        self.spawn_subagent_with_work(definition, runtime_options, prompt, cancel, work_options)
            .await
    }

    /// 按名字加载定义并在后台启动带 Work envelope 的子代理。
    ///
    /// 与 [`Self::spawn_named_subagent_with_work`] 相同，只是立即返回 task/Work 身份；
    /// 预检（定义加载、执行所有权、请求校验、staged 边界）仍在创建后台任务之前完成。
    pub async fn spawn_named_subagent_with_work_in_background(
        &self,
        name: &str,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
        work_options: crate::subagent::WorkOptions,
    ) -> Result<crate::subagent::BackgroundWorkHandle, crate::subagent::SubagentError> {
        let definition = self.load_subagent_definition(name)?;
        self.spawn_subagent_with_work_in_background(
            definition,
            runtime_options,
            prompt,
            cancel,
            work_options,
        )
        .await
    }

    /// 显式恢复一个中断的 Work。
    ///
    /// 不自动恢复：工具调用可能有副作用，必须由宿主确认。要求原记录
    /// `request.resumable == true` 且有 `sessionFile`，并且没有仍存活的执行者。
    /// 崩溃遗留的 Running 记录先以 CAS 落定为 `interrupted`（并发恢复的输家会在这里
    /// 失败），然后创建一条新记录（新 `workId` / `runId`，`resumedFrom` 指向原记录，
    /// `attempts + 1`），复用原 transcript 继续运行。
    pub async fn resume_work(
        &self,
        work_id: crate::subagent::WorkId,
        continuation_prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        self.resume_work_with_options(
            work_id,
            continuation_prompt,
            cancel,
            crate::subagent::WorkOptions::default(),
        )
        .await
    }

    /// 与 [`Self::resume_work`] 相同，但允许宿主提供事件接收器与时钟。
    ///
    /// 恢复**复用原 `WorkId`**，只追加新的 Run；没有 `event_sink` 时宿主收不到任何
    /// `WorkEvent`，因此需要事件流的宿主应使用本方法。请求快照、`timeoutSeconds`
    /// 与审批语义以原记录为准，`work_options` 的同名字段被忽略。
    pub async fn resume_work_with_options(
        &self,
        work_id: crate::subagent::WorkId,
        continuation_prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
        work_options: crate::subagent::WorkOptions,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        use crate::subagent::work::{SystemWorkClock, WorkClock, WorkResult, new_run_id};
        use crate::subagent::work_store::{WorkFinish, WorkRecord, WorkState};

        if let Some(refusal) = self.execution_refusal() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("Cannot start a run: {refusal}"),
            });
        }
        // 与 `spawn_subagent_with_work` 一致：宿主显式注入的 store 优先，没有时才回退
        // 到会话的 durable 账本。读取锚点、占用与整条生命周期必须用同一个 store。
        let store: std::sync::Arc<dyn crate::subagent::WorkStore> = match work_options.store.clone()
        {
            Some(store) => store,
            None => match self.durable_work_store() {
                Some(store) => store as std::sync::Arc<dyn crate::subagent::WorkStore>,
                None => {
                    return Err(crate::subagent::SubagentError::Agent {
                        message: "work resume requires a durable work store".to_string(),
                    });
                }
            },
        };
        let parent_session_id = self.session_id();
        let original = store
            .load(&parent_session_id, work_id)
            .await
            .map_err(work_store_subagent_error)?
            .ok_or_else(|| crate::subagent::SubagentError::Agent {
                message: format!("work {} does not exist", work_id.0),
            })?;
        // P3：审批未决的 Run 不能通过 resume 绕过决定（否则会终结原 Run 并新建
        // continuation Run，违反“同一 Run”不变量）。
        let now_approval = crate::approval_broker::now_ms();
        if let Some(view) =
            crate::approval_broker::fold_approvals(&self.core.branch(), now_approval)
                .into_iter()
                .find(|view| {
                    view.record.work_id == work_id.0
                        && view.record.run_id == original.run_id.0
                        && matches!(
                            view.status,
                            crate::approval_broker::ApprovalStatus::Pending
                                | crate::approval_broker::ApprovalStatus::ApprovedPendingExecution
                        )
                })
        {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "work {} run {} is awaiting approval ({}); approve or deny it before resuming",
                    work_id.0, original.run_id.0, view.record.approval_id
                ),
            });
        }
        if !original.request.resumable {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("work {} is not resumable", work_id.0),
            });
        }
        let Some(session_file) = original.session_file().map(str::to_string) else {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("work {} has no session file to resume", work_id.0),
            });
        };
        // 仍在运行的 Work 不能恢复：两个执行者会并发写同一 transcript。能否打开本会话
        // 的 durable 目录已经证明“另一个进程没有持有目录租约”，所以只有本进程的登记表
        // 命中才算活的。
        let alive = original.pid == Some(std::process::id())
            && crate::subagent::work_store::work_is_live(
                &parent_session_id,
                original.work_id,
                &original.run_id,
            );
        if alive {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!("work {} is still running", work_id.0),
            });
        }
        // 定义在恢复时重新加载；如果它现在声明了 stages，旧 transcript 无法表达
        // “从第几个 stage 继续”，在改动账本之前拒绝。
        let definition = self.load_subagent_definition(&original.request.profile)?;
        if definition.stages.is_some() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "work {} cannot be resumed: agent `{}` declares stages",
                    work_id.0, original.request.profile
                ),
            });
        }

        // ADR-006：profile 行为字段变化后不能把旧 transcript 当作同一位 Worker 续跑。
        // 旧记录没有 hash 时允许恢复（兼容已发出的 Work 账本）。
        if let Some(expected) = &original.request.profile_hash {
            let actual = crate::subagent::work::compute_profile_hash(&definition);
            if &actual != expected {
                return Err(crate::subagent::SubagentError::Agent {
                    message: format!(
                        "work {} cannot be resumed: agent profile `{}` changed since the work was created",
                        work_id.0, original.request.profile
                    ),
                });
            }
        }

        // 先校验宿主给出的续跑输入，再改动账本：空 prompt 不该让原记录先被落定。
        let mut request = original.request.clone();
        request.prompt = continuation_prompt.into();
        request
            .validate()
            .map_err(|error| crate::subagent::SubagentError::Agent {
                message: error.to_string(),
            })?;

        let clock: std::sync::Arc<dyn WorkClock> = work_options
            .clock
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(SystemWorkClock));
        let now = clock.now_ms();
        match &original.state {
            WorkState::Running { .. } => {
                // 宿主已确认恢复：先把崩溃遗留的 Running 落定为 interrupted，闭合原记录
                // 的生命周期，也把“谁有权恢复”交给 CAS 的赢家。
                let interrupted = WorkResult::interrupted(
                    &original.request,
                    "work interrupted: resumed by host",
                    Some(session_file.clone()),
                    original.created_at_ms,
                    now,
                );
                match store
                    .finish(&parent_session_id, &interrupted)
                    .await
                    .map_err(work_store_subagent_error)?
                {
                    WorkFinish::Finished(_) => {}
                    WorkFinish::NotApplied(existing) => {
                        return Err(crate::subagent::SubagentError::Agent {
                            message: format!(
                                "work {} is no longer resumable (status {})",
                                work_id.0,
                                existing.status()
                            ),
                        });
                    }
                    WorkFinish::Missing => {
                        return Err(crate::subagent::SubagentError::Agent {
                            message: format!("work {} disappeared during resume", work_id.0),
                        });
                    }
                }
            }
            WorkState::Terminal { result, .. } => {
                let interrupted = matches!(
                    &result.terminal,
                    crate::subagent::WorkTerminal::Failed { stop_reason, .. }
                        if stop_reason.as_deref() == Some("interrupted")
                );
                if !interrupted {
                    return Err(crate::subagent::SubagentError::Agent {
                        message: format!(
                            "work {} is not interrupted (status {}); refusing to resume",
                            work_id.0,
                            result.terminal.status()
                        ),
                    });
                }
            }
        }

        // v2：WorkId 在恢复时保持不变，只追加 Run（WORK-DOMAIN-MODEL §1/§3）。
        request.work_id = original.work_id;
        request.run_id = new_run_id();
        let mut record = WorkRecord::new(
            request.clone(),
            parent_session_id,
            original.parent_turn_id.clone(),
            Some(std::process::id()),
            now,
        )
        .with_resumed_from(original.work_id);
        record.attempts = original.attempts.saturating_add(1);

        let session_path = std::path::PathBuf::from(&session_file);
        let mut runtime_options = crate::subagent::SubagentRuntimeOptions {
            // resume 只按 `session_path` 打开 transcript；`session_dir` 保持与记录一致，
            // 供运行时的会话文件链接使用。
            session_dir: session_path
                .parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .map(std::path::Path::to_path_buf),
            depth: request.depth,
            token_budget: request.token_budget,
            isolation: request.isolation,
            acceptance_criteria: request.acceptance_criteria.clone(),
            ..Default::default()
        };
        // P3：恢复的 Work 仍按原审批模式；Interactive 继续走 Broker。
        if request.approval == crate::subagent::WorkApproval::Interactive {
            runtime_options.approval = crate::subagent::SubagentApprovalMode::Interactive;
            runtime_options.approval_broker = Some(self.core.approval_broker_handle());
            runtime_options.approval_binding = Some(crate::approval_broker::ApprovalBinding {
                work_uid: None,
                work_id: request.work_id.0,
                run_id: request.run_id.0.clone(),
                profile_hash: request.profile_hash.clone(),
            });
        }
        // `attach_session` 在 `prepare` 之后立刻把路径写进账本，但子会话文件要等首条
        // 消息落盘才真正创建。崩溃在这个窗口里时记录指向一个不存在的文件：没有历史
        // 可复用，按新建运行时继续（`resume` 打开空文件会因缺少 link 条目失败）。
        let launch = if session_path.exists() {
            WorkLaunch::Resume {
                definition,
                runtime_options,
                session_path,
            }
        } else {
            self.record_continuity_diagnostic(format!(
                "work {} resume: session file {} is missing; starting a fresh session",
                work_id.0, session_file
            ));
            WorkLaunch::Fresh {
                definition,
                runtime_options,
            }
        };
        let prompt = request.prompt.clone();
        // 保留宿主传入的事件接收器：恢复出来的新 WorkId 也要发 WorkEvent。
        let mut lifecycle_options = work_options;
        lifecycle_options.work_id = Some(request.work_id);
        lifecycle_options.run_id = Some(request.run_id.clone());
        lifecycle_options.timeout_seconds = request.timeout_seconds;
        lifecycle_options.store = Some(store);
        lifecycle_options.clock = Some(clock);
        self.run_work_lifecycle(request, record, prompt, cancel, lifecycle_options, launch)
            .await
    }

    /// 恢复一个子代理会话并继续运行（transcript 复用，不重复初始 prompt）。
    pub async fn resume_and_run_subagent(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        session_path: impl AsRef<std::path::Path>,
        prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<crate::subagent::SubagentRunOutcome, crate::subagent::SubagentError> {
        if definition.stages.is_some() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "agent `{}` declares stages; staged work is not resumable",
                    definition.name
                ),
            });
        }
        let model = self.resolve_subagent_model(&definition)?;
        let runtime =
            std::sync::Arc::new(self.resume_subagent(definition, runtime_options, session_path)?);
        self.run_prepared_subagent(runtime, model, prompt.into(), cancel)
            .await
    }
}

/// 一次 Work 运行如何得到运行时：全新准备，或复用已有 transcript。
/// `spawn_subagent_with_work` 与后台入口共用的预检结果。
struct PreparedWork {
    request: crate::subagent::WorkRequest,
    record: crate::subagent::WorkRecord,
    prompt: String,
    work_options: crate::subagent::WorkOptions,
    launch: WorkLaunch,
}

enum WorkLaunch {
    /// 新建子代理会话。
    Fresh {
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
    },
    /// 复用已有子代理 transcript（显式恢复）。
    Resume {
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
        session_path: std::path::PathBuf,
    },
    /// 声明式 stage 流水线（Phase 2）。
    Stages {
        definition: crate::agent_definition::AgentDefinition,
        runtime_options: crate::subagent::SubagentRuntimeOptions,
    },
}

impl WorkLaunch {
    fn definition(&self) -> &crate::agent_definition::AgentDefinition {
        match self {
            WorkLaunch::Fresh { definition, .. } => definition,
            WorkLaunch::Resume { definition, .. } => definition,
            WorkLaunch::Stages { definition, .. } => definition,
        }
    }

    fn prepare(
        self,
        session: &AgentSession,
    ) -> Result<crate::subagent::SubagentRuntime, crate::subagent::SubagentError> {
        match self {
            WorkLaunch::Fresh {
                definition,
                runtime_options,
            } => session.prepare_subagent(definition, runtime_options),
            WorkLaunch::Resume {
                definition,
                runtime_options,
                session_path,
            } => session.resume_subagent(definition, runtime_options, session_path),
            // staged 启动在生命周期里直接进入 `run_staged_work`，不会走到这里。
            WorkLaunch::Stages { .. } => Err(crate::subagent::SubagentError::Agent {
                message: "staged work cannot prepare a single runtime".to_string(),
            }),
        }
    }
}

/// 只保留属于当前 Work 作用域的读取快照（CTX-02）。
///
/// `ReadStateRegistry` 是会话级/进程级共享表；压缩时直接取最近 N 个快照会把其它
/// Work（甚至其它会话）读过的文件正文带进当前 Work 的恢复附件。这里按 scoped
/// entries 中实际出现过的工具路径过滤，路径先按 cwd 解析并尽量 realpath，和
/// snapshot 的 `real_path` 对齐。无法解析的路径不会获得快照（fail-closed）。
fn filter_snapshots_to_entries(
    snapshots: Vec<FileReadSnapshot>,
    entries: &[kiana_session_core::session_manager::SessionEntry],
    include: &std::collections::HashSet<String>,
    cwd: &str,
) -> Vec<FileReadSnapshot> {
    let mut allowed: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for entry in entries {
        if !include.contains(entry.id()) {
            continue;
        }
        let kiana_session_core::session_manager::SessionEntry::Message(message_entry) = entry else {
            continue;
        };
        let AgentMessage::Standard(Message::Assistant(assistant)) = &message_entry.message else {
            continue;
        };
        for block in &assistant.content {
            let AssistantContentBlock::ToolCall(call) = block else {
                continue;
            };
            for key in ["path", "file_path", "filePath"] {
                let Some(raw) = call.arguments.get(key).and_then(JsonValue::as_str) else {
                    continue;
                };
                let candidate = if Path::new(raw).is_absolute() {
                    PathBuf::from(raw)
                } else {
                    Path::new(cwd).join(raw)
                };
                let resolved = std::fs::canonicalize(&candidate).unwrap_or(candidate);
                allowed.insert(resolved);
            }
        }
    }
    snapshots
        .into_iter()
        .filter(|snapshot| allowed.contains(&snapshot.path))
        .collect()
}

/// 压缩恢复输入只能来自当前 Work 的 scoped entries；无 Work 作用域时保持完整历史。
fn scoped_recovery_entries(
    entries: &[kiana_session_core::session_manager::SessionEntry],
    include: Option<&std::collections::HashSet<String>>,
) -> Vec<kiana_session_core::session_manager::SessionEntry> {
    match include {
        Some(include) => entries
            .iter()
            .filter(|entry| include.contains(entry.id()))
            .cloned()
            .collect(),
        None => entries.to_vec(),
    }
}

/// 实际工作区的 revision：`git:<sha>`，有未提交改动时追加 `+dirty`。
/// 无法读取 git（非仓库、git 不可用）时返回 `None`；调用方据此拒绝 Accepted。
fn git_workspace_revision(workdir: &Path) -> Option<String> {
    let head = std::process::Command::new("git")
        .arg("-C")
        .arg(workdir)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !head.status.success() {
        return None;
    }
    let commit = String::from_utf8_lossy(&head.stdout).trim().to_string();
    if commit.is_empty() {
        return None;
    }
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(workdir)
        .args(["status", "--porcelain"])
        .output()
        .ok()?;
    let dirty = status.status.success() && !status.stdout.is_empty();
    Some(if dirty {
        format!("git:{commit}+dirty")
    } else {
        format!("git:{commit}")
    })
}

/// 把已复核的持久化证据转成验收执行记录。
///
/// 只使用原始参数与原始输出都在、且 digest 已复核的条目；缺失的条目不会被“估算”。
fn evidence_as_execution(
    evidence: &crate::subagent::WorkEvidence,
) -> Option<crate::acceptance::ExecutionRecord> {
    let arguments = evidence.arguments.clone()?;
    let output = evidence.output.as_ref()?;
    let output_text = match output {
        kiana_ai::types::JsonValue::String(text) => text.clone(),
        other => kiana_json::stringify(other),
    };
    let status = if evidence.status == "succeeded" {
        crate::subagent::result::ReceiptStatus::Succeeded
    } else {
        crate::subagent::result::ReceiptStatus::Failed
    };
    Some(crate::acceptance::ExecutionRecord::record(
        &evidence.tool,
        arguments,
        output_text,
        status,
        evidence.seq,
    ))
}

fn work_store_subagent_error(
    error: crate::subagent::WorkStoreError,
) -> crate::subagent::SubagentError {
    crate::subagent::SubagentError::Agent {
        message: format!("work store error: {error}"),
    }
}

/// 把 `finish` 的结果映射成需要上报的 store 错误。
///
/// 只有真正写入终态（`Finished`）才算成功：`NotApplied`（记录已终态或 run 不匹配）
/// 与 `Missing` 都意味着本次终态没有落账，必须像 `Err` 一样上报，否则失败路径会
/// 把“没有写进去”当成成功。
fn work_finish_store_error(
    outcome: Result<crate::subagent::WorkFinish, crate::subagent::WorkStoreError>,
) -> Option<crate::subagent::WorkStoreError> {
    use crate::subagent::WorkFinish;
    match outcome {
        Ok(WorkFinish::Finished(_)) => None,
        Ok(WorkFinish::NotApplied(existing)) => {
            Some(crate::subagent::WorkStoreError::new(format!(
                "work finish was not applied; record is {}",
                existing.status()
            )))
        }
        Ok(WorkFinish::Missing) => Some(crate::subagent::WorkStoreError::new(
            "work record missing during finish",
        )),
        Err(error) => Some(error),
    }
}

/// 终态后继是否继续占用恢复锚点。
///
/// 只有两类记录保留占用：
/// - `Success`：一个锚点只成功恢复一次；
/// - 仍可被 `resume_work` 接受的 interrupted 记录（`resumable` 且有 `sessionFile`）：
///   它是 lineage 的 tip。保留占用才能保证同一时刻只有一个记录可恢复；否则原记录
///   与后继会同时可恢复，两个 runtime 会追加同一个 child JSONL。
///
/// 其它终态（`Cancelled` / `TimedOut` / 非 interrupted 的 `Failed` / 不可恢复的
/// interrupted）都不能作为下一次恢复目标，必须归还锚点，否则 lineage 永久不可重试。
fn terminal_keeps_resume_anchor(
    terminal: &crate::subagent::WorkTerminal,
    resumable: bool,
    session_file: Option<&str>,
) -> bool {
    use crate::subagent::WorkTerminal;

    match terminal {
        WorkTerminal::Success { .. } => true,
        WorkTerminal::Failed { stop_reason, .. }
            if stop_reason.as_deref() == Some("interrupted") =>
        {
            resumable && session_file.is_some()
        }
        _ => false,
    }
}

/// 记录是否应保留它的锚点占用；非终态记录不参与归还。
fn record_keeps_resume_anchor(record: &crate::subagent::WorkRecord) -> bool {
    let Some(result) = record.terminal_result() else {
        return true;
    };
    terminal_keeps_resume_anchor(
        &result.terminal,
        record.request.resumable,
        record.session_file(),
    )
}

/// 把失败落定时的 store 错误并入返回给宿主的原始错误，而不是静默丢弃。
fn attach_work_store_error(
    error: crate::subagent::SubagentError,
    store_error: Option<crate::subagent::WorkStoreError>,
) -> crate::subagent::SubagentError {
    match store_error {
        Some(store_error) => crate::subagent::SubagentError::Agent {
            message: format!("{error}; work store error: {store_error}"),
        },
        None => error,
    }
}

/// 超时只在没有外部取消时改写 Cancelled；外部取消优先。
fn apply_work_timeout(
    terminal: crate::subagent::WorkTerminal,
    timed_out: bool,
    parent_cancelled: bool,
) -> crate::subagent::WorkTerminal {
    if timed_out
        && !parent_cancelled
        && matches!(terminal, crate::subagent::WorkTerminal::Cancelled { .. })
    {
        crate::subagent::WorkTerminal::TimedOut {
            reason: Some("work timeout".to_string()),
        }
    } else {
        terminal
    }
}

/// `execute_bash` 的 `bash_abort` 条目守卫：future 在任意 await 点被取消/丢弃时
/// 也要注销，否则 `is_bash_running()` 永远为真、`abort_bash` 一直取消死 token。
struct BashAbortRegistration {
    core: Arc<Core>,
    bash_id: u64,
}

impl Drop for BashAbortRegistration {
    fn drop(&mut self) {
        lock(&self.core.bash_abort).retain(|(id, _)| *id != self.bash_id);
    }
}

/// 扩展 / SDK 工具的执行桥：把执行送回会话线程的常驻 `LocalSet`。
///
/// `Agent::begin_run` 用 `tokio::spawn` 驱动模型循环，任务不带 `LocalSet` 上下文；
/// 扩展工具的 JavaScript 回调内部使用 `spawn_local`，直接在 agent 任务里执行会 panic
/// （`spawn_local called from outside of a task::LocalSet`）。会话线程同时也是扩展
/// 引擎所在线程，因此桥回会话 `LocalSet` 是唯一安全的位置。
///
/// task-local 不跨 `spawn_local` 传播：派生点必须捕获子代理的 cwd 覆盖与嵌套工具
/// 作用域，并在桥内部重新安装。否则 `ctx.executeTool` 会退回父会话工具表，绕过
/// SEC-01 的子代理授权边界。
struct SessionThreadToolExecute {
    inner: Arc<dyn kiana_agent_core::types::AgentToolExecute>,
}

impl kiana_agent_core::types::AgentToolExecute for SessionThreadToolExecute {
    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: kiana_ai::types::JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
    ) -> kiana_agent_core::types::BoxFuture<
        'a,
        Result<
            kiana_agent_core::types::AgentToolResult<kiana_ai::types::JsonValue>,
            kiana_agent_core::types::AgentToolError,
        >,
    > {
        let inner = Arc::clone(&self.inner);
        let tool_call_id = tool_call_id.to_string();
        let signal = signal.cloned();
        Box::pin(async move {
            // 作用域必须在 future 被 poll 时读取：调用方通常先构造 future、再用
            // `with_nested_tool_scope` 包住它；在这里过早捕获只会拿到 None，嵌套调用
            // 就会退回父会话工具表。
            let cwd = kiana_extensions::current_cwd_override();
            let nested_scope = kiana_extensions::current_nested_tool_scope();
            let dispatch = async move {
                // `execute()` 必须在作用域内**构造并轮询**：部分实现会在返回 future
                // 之前同步读取 cwd/scope，先构造再包作用域会让它们看到 None。
                let run = async move {
                    inner
                        .execute(&tool_call_id, params, signal.as_ref(), on_update)
                        .await
                };
                let run = kiana_extensions::with_optional_nested_tool_scope(nested_scope, run);
                match cwd {
                    Some(cwd) => kiana_extensions::with_cwd_override(cwd, run).await,
                    None => run.await,
                }
            };
            match dispatch_local_abortable(dispatch).await {
                Some(result) => result,
                None => Err(kiana_agent_core::types::AgentToolError {
                    message: "the session LocalSet is not running; cannot execute the custom tool"
                        .to_string(),
                    name: Some("SessionThreadToolError".to_string()),
                    stack: None,
                }),
            }
        })
    }
}

fn bridge_custom_tool_execute(
    mut tool: kiana_agent_core::types::AgentTool,
) -> kiana_agent_core::types::AgentTool {
    let inner = tool.execute.clone();
    tool.execute = Arc::new(SessionThreadToolExecute { inner });
    tool
}

/// `task` 工具的会话线程桥。
struct SessionTaskDelegator {
    core: std::sync::Weak<Core>,
    resource_loader_id: usize,
}

impl crate::subagent::task_tool::TaskDelegator for SessionTaskDelegator {
    fn delegate(
        &self,
        request: crate::subagent::task_tool::TaskRequest,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> kiana_agent_core::types::BoxFuture<
        'static,
        Result<crate::subagent::task_tool::TaskOutcome, kiana_agent_core::types::AgentToolError>,
    > {
        let core = self.core.upgrade();
        let resource_loader_id = self.resource_loader_id;
        Box::pin(async move {
            let Some(core) = core else {
                return Err(kiana_agent_core::types::AgentToolError {
                    message: "the parent session has been dropped".to_string(),
                    name: None,
                    stack: None,
                });
            };
            let session = AgentSession {
                core,
                resource_loader_id,
            };
            match run_on_session_thread(async move {
                crate::subagent::task_tool::run_delegation(&session, request, cancel).await
            })
            .await
            {
                Some(result) => result,
                None => Err(kiana_agent_core::types::AgentToolError {
                    message: "the session LocalSet is not running; cannot delegate a task"
                        .to_string(),
                    name: None,
                    stack: None,
                }),
            }
        })
    }
}

impl AgentSession {
    /// `new AgentSession(config)`。
    pub fn new(config: AgentSessionConfig) -> Self {
        // 在宿主线程的 `LocalSet` 上下文里安装扩展派发桥（ARCHITECTURE §4.2）。构造期
        // 安装失败（调用方没有 `LocalSet`）时桥退化为同步轮询。
        let _ = bridge_local();
        let resource_loader = Arc::clone(&config.resource_loader);
        let resource_loader_id = register_loader(&resource_loader);
        let core = Arc::new(Core::new(config, resource_loader_id));
        core.install_agent_hooks();
        core.initialize_memory_runtime();
        // 子代理工作区回收统一延迟到 `recover_work` 之后由 sdk 带着完整 keep-set
        // 扫描（`AgentSession::sweep_subagent_workspaces`）。没有 Work 账本时不能用
        // 空 keep-set 扫描共享目录：别的会话里崩溃遗留的可恢复 worktree 会被误删。
        // 恢复的 canonical 修复（InterruptedTurn 的合成结果）写进了 session manager；
        // Agent 的历史是构造前由 SDK 从旧投影装入的，这里重建一次消息视图。其余分类
        // 只修请求视图（孤儿 tool result 从本次请求移除，但会话文件保留）。
        if core.recovery_needs_refresh() {
            core.refresh_finalized_context_with_recovery();
        }
        let session = AgentSession {
            core: Arc::clone(&core),
            resource_loader_id,
        };
        // task 工具的执行桥：持有 Core 的 Weak，避免 Core → delegator → AgentSession
        // 的循环引用；真正的执行在 `run_on_session_thread` 上驱动。
        *lock(&core.task_delegator) = Some(Arc::new(SessionTaskDelegator {
            core: Arc::downgrade(&core),
            resource_loader_id,
        }));
        if let Some(warmer) = &core.cache_warmer {
            let weak = Arc::downgrade(&core);
            warmer.set_on_warmed(Some(Arc::new(move |entry| {
                if let Some(core) = weak.upgrade() {
                    core.emit(AgentSessionEvent::EntryAppended {
                        entry: SessionEntry::Usage(entry),
                    });
                }
            })));
        }
        session.refresh_command_sources();
        session.build_runtime(core.initial_active_tool_names.clone(), None, true);
        if core.uses_default_tools {
            session.restore_tools_from_transcript(&core.default_tool_modifiers);
        }
        session
    }

    fn loader(&self) -> Arc<dyn ResourceLoader> {
        lookup_loader(self.resource_loader_id).expect("resource loader is registered")
    }

    /// 采集资源加载器里扩展命令/prompt/技能所需的数据（转调 [`Core`]）。
    fn refresh_command_sources(&self) {
        self.core.refresh_command_sources_from_loader();
    }

    /// `_buildRuntime`：组装一轮扩展运行时 —— 重建内建（或 override）工具定义，用快照
    /// 创建 [`ExtensionRunner`]，应用绑定时已保存的 UI 上下文/模式/错误监听，绑定会话
    /// 动作，最后以初始激活名单刷新工具注册表。`reload` 也会走这里（复用旧 flag 值）。
    fn build_runtime(
        &self,
        active_tool_names: Option<Vec<String>>,
        flag_values: Option<IndexMap<String, kiana_ext_api::types::FlagValue>>,
        include_all_extension_tools: bool,
    ) {
        // 资源 reload 后强制重新读取技能正文（`refresh_command_sources` 的按需缓存
        // 只比较路径/名字，正文变更需要显式刷新）。
        self.core
            .sync_skill_definitions(&self.loader().get_skills().skills, true);
        let base_tool_definitions: Vec<(String, ToolDefinition)> =
            match &self.core.base_tools_override {
                Some(overrides) => overrides
                    .iter()
                    .map(|(name, tool)| {
                        (
                            name.clone(),
                            create_tool_definition_from_agent_tool(tool.clone()),
                        )
                    })
                    .collect(),
                // 会话级读记录表与执行策略在这里注入：read/write/edit 共用同一份
                // `ReadStateRegistry`，write/edit/bash 共用同一份 `ExecutionPolicy`；
                // 权限模式/addDirs 变化后由 `Core::rebuild_builtin_tool_definitions`
                // 走同一条构造路径。
                None => {
                    let mut definitions: Vec<(String, ToolDefinition)> = self
                        .core
                        .builtin_tool_definitions()
                        .into_iter()
                        .map(|(name, definition)| (name.as_str().to_string(), definition))
                        .collect();
                    if let Some(task) = self.core.task_tool_definition() {
                        definitions.push(task);
                    }
                    definitions
                }
            };
        {
            let mut definitions = lock(&self.core.base_tool_definitions);
            definitions.clear();
            for (name, definition) in base_tool_definitions {
                definitions.insert(name, definition);
            }
        }

        let extensions = self.loader().get_extensions();
        let model_registry = Arc::new(ModelRegistry::new(Arc::new(
            self.core.model_runtime.clone(),
        )));
        let runner = Arc::new(ExtensionRunner::new(
            extensions.extensions,
            extensions.runtime,
            std::path::PathBuf::from(&self.core.cwd),
            self.core.snapshot.clone(),
            model_registry,
        ));
        if let Some(flag_values) = flag_values {
            for (name, value) in flag_values {
                runner.set_flag_value(&name, value);
            }
        }
        *lock(&self.core.extension_runner) = Some(Arc::clone(&runner));
        if let Some(runner_ref) = &self.core.extension_runner_ref {
            *lock(runner_ref) = Some(Arc::clone(&runner));
        }
        // 扩展直接执行工具（`ctx.tools[i].execute` / `create*Tool().execute`）绕过
        // `before_tool_call`；把权限检查装到扩展 JS 所在的线程上。闭包只持有 `Weak`，
        // 会话销毁后自然失效（此时扩展也不应再执行）。
        let permission_core = Arc::downgrade(&self.core);
        kiana_extensions::runner::set_tool_permission_check(Some(Rc::new(move |name, args| {
            let core = permission_core.clone();
            Box::pin(async move {
                match core.upgrade() {
                    Some(core) => core.tool_permission_refusal(name, args).await,
                    None => Some("permission context is no longer available".to_string()),
                }
            })
        })));
        self.bind_extension_core(&runner);
        self.apply_extension_bindings(&runner);

        let default_active_tool_names: Vec<String> = match &self.core.base_tools_override {
            Some(overrides) => overrides.keys().cloned().collect(),
            None => kiana_config::settings::tools::DEFAULT_TOOL_NAMES
                .iter()
                .map(|name| name.to_string())
                .collect(),
        };
        let base_active = active_tool_names.unwrap_or(default_active_tool_names);
        self.core
            .refresh_tool_registry(Some(base_active), include_all_extension_tools);
    }

    fn apply_extension_bindings(&self, runner: &Arc<ExtensionRunner>) {
        runner.set_ui_context(
            lock(&self.core.extension_ui_context).clone(),
            *lock(&self.core.extension_mode),
        );
        runner.bind_command_context(lock(&self.core.extension_command_context_actions).clone());
        if let Some(unsubscribe) = lock(&self.core.extension_error_unsubscriber).take() {
            unsubscribe();
        }
        if let Some(listener) = lock(&self.core.extension_error_listener).clone() {
            let unsubscribe = runner.on_error(listener);
            *lock(&self.core.extension_error_unsubscriber) = Some(unsubscribe);
        }
    }

    /// `_bindExtensionCore`：把会话的各个动作（`ExtensionActions` /
    /// `ExtensionContextActions` / `ProviderActions`）绑定到 runner。所有动作闭包只捕获
    /// 注册 id，运行时经 `lookup_core` 升级；会话已释放时静默返回缺省值。与 TS 的语义
    /// 差异点都以行内注释标出（错误通道缺失的动作记录到 `persistence_error`，注册
    /// provider 失败用 panic 复刻同步抛出）。
    fn bind_extension_core(&self, runner: &Arc<ExtensionRunner>) {
        let session_id = self.core.registry_id.load(Ordering::SeqCst) as usize;

        // -- ExtensionActions --
        let send_id = session_id;
        let send_message: kiana_ext_api::types::SendMessageHandler = Arc::new(move |options| {
            let Some(core) = lookup_core(send_id) else {
                return;
            };
            let message = CustomMessage {
                role: kiana_session_core::messages::CustomRole::Custom,
                custom_type: options.message.custom_type,
                content: serde_json::to_value(&options.message.content)
                    .unwrap_or(serde_json::Value::Null),
                display: options.message.display,
                details: options.message.details,
                timestamp: now_ms() as f64,
            };
            // TS: `this.sendCustomMessage(...).catch(err => runner.emitError(...))`：不阻塞
            // 调用方，但失败必须走扩展错误通道。
            let error_runner = core.runner();
            spawn_local_dispatch(async move {
                if let Err(error) = core
                    .send_custom_message(message, options.trigger_turn, options.deliver_as)
                    .await
                    && let Some(runner) = error_runner
                {
                    runner.emit_error(ExtensionError {
                        extension_path: "<runtime>".to_string(),
                        event: "send_message".to_string(),
                        error: error.to_string(),
                        stack: None,
                    });
                }
            });
        });
        let send_user_id = session_id;
        let send_user_message: kiana_ext_api::types::SendUserMessageHandler =
            Arc::new(move |content, options| {
                let Some(core) = lookup_core(send_user_id) else {
                    return;
                };
                let error_runner = core.runner();
                spawn_local_dispatch(async move {
                    if let Err(error) = core.send_user_message(content, options).await
                        && let Some(runner) = error_runner
                    {
                        runner.emit_error(ExtensionError {
                            extension_path: "<runtime>".to_string(),
                            event: "send_user_message".to_string(),
                            error: error.to_string(),
                            stack: None,
                        });
                    }
                });
            });
        let append_id = session_id;
        let append_entry: kiana_ext_api::types::AppendEntryHandler =
            Arc::new(move |custom_type, data| {
                let Some(core) = lookup_core(append_id) else {
                    return;
                };
                // plan-mode 扩展通过自定义条目持久化状态；同步进会话级 plan 状态，
                // pruning 保护与压缩恢复都读取它。
                core.observe_plan_custom_entry(&custom_type, data.as_ref());
                let entry_id = core
                    .with_session_mut(|manager| manager.append_custom_entry(&custom_type, data));
                match entry_id {
                    Ok(entry_id) => {
                        if let Some(entry) =
                            core.with_session(|manager| manager.get_entry(&entry_id).cloned())
                        {
                            core.emit(AgentSessionEvent::EntryAppended { entry });
                        }
                    }
                    // TS 的 `appendEntry` 同步抛出到扩展；动作签名返回 ()（冻结契约），
                    // 记录后由下一次 run 结束点暴露。
                    Err(error) => core.record_persistence_error(error),
                }
            });
        let name_id = session_id;
        let set_session_name: kiana_ext_api::types::SetSessionNameHandler = Arc::new(move |name| {
            if let Some(core) = lookup_core(name_id) {
                core.set_session_name_inner(&name);
            }
        });
        let get_name_id = session_id;
        let get_session_name: kiana_ext_api::types::GetSessionNameHandler =
            Arc::new(move || lookup_core(get_name_id).and_then(|core| core.session_name()));
        let label_id = session_id;
        let set_label: kiana_ext_api::types::SetLabelHandler = Arc::new(move |entry_id, label| {
            let Some(core) = lookup_core(label_id) else {
                return;
            };
            if let Err(error) = core.with_session_mut(|manager| {
                manager.append_label_change(&entry_id, label.as_deref())
            }) {
                core.record_persistence_error(error);
            }
        });
        let tools_id = session_id;
        let get_active_tools: kiana_ext_api::types::GetActiveToolsHandler = Arc::new(move || {
            lookup_core(tools_id)
                .map(|core| core.get_active_tool_names())
                .unwrap_or_default()
        });
        let all_tools_id = session_id;
        let get_all_tools: kiana_ext_api::types::GetAllToolsHandler = Arc::new(move || {
            lookup_core(all_tools_id)
                .map(|core| core.get_all_tools())
                .unwrap_or_default()
        });
        let settings_id = session_id;
        let get_settings: kiana_ext_api::types::GetSettingsHandler = Arc::new(move || {
            lookup_core(settings_id)
                .map(|core| core.settings_manager.get_settings())
                .unwrap_or_default()
        });
        let set_active_id = session_id;
        let set_active_tools: kiana_ext_api::types::SetActiveToolsHandler =
            Arc::new(move |names| {
                if let Some(core) = lookup_core(set_active_id) {
                    core.set_active_tools_by_name(&names);
                }
            });
        let refresh_id = session_id;
        let refresh_tools: kiana_ext_api::types::RefreshToolsHandler = Arc::new(move || {
            if let Some(core) = lookup_core(refresh_id) {
                core.pending_tool_refresh.store(true, Ordering::SeqCst);
            }
        });
        let commands_id = session_id;
        let runner_commands = Arc::clone(runner);
        let get_commands: kiana_ext_api::types::GetCommandsHandler = Arc::new(move || {
            let Some(core) = lookup_core(commands_id) else {
                return Vec::new();
            };
            let mut commands: Vec<SlashCommandInfo> = runner_commands
                .get_registered_commands()
                .into_iter()
                .map(|command| SlashCommandInfo {
                    name: command.invocation_name,
                    description: command.description,
                    source: SlashCommandSource::Extension,
                    source_info: command.source_info,
                })
                .collect();
            for template in core.prompt_templates_snapshot() {
                commands.push(SlashCommandInfo {
                    name: template.name,
                    description: Some(template.description),
                    source: SlashCommandSource::Prompt,
                    source_info: template.source_info,
                });
            }
            // TS 的 `getCommands` 每次读 live loader 的技能列表。
            core.refresh_command_sources_from_loader();
            for skill in lock(&core.commands).skills.iter() {
                commands.push(SlashCommandInfo {
                    name: format!("skill:{}", skill.name),
                    description: Some(skill.description.clone()),
                    source: SlashCommandSource::Skill,
                    source_info: skill.source_info.clone(),
                });
            }
            commands
        });
        let set_model_id = session_id;
        let set_model: kiana_ext_api::types::SetModelHandler = Arc::new(move |model| {
            let core = lookup_core(set_model_id);
            Box::pin(async move {
                let Some(core) = core else {
                    return false;
                };
                if !core.model_runtime.has_configured_auth(&model.provider) {
                    return false;
                }
                core.set_model_impl(model, None, ModelMutationOptions::default())
                    .await
                    .is_ok()
            })
        });
        let get_thinking_id = session_id;
        let get_thinking_level: kiana_ext_api::types::GetThinkingLevelHandler =
            Arc::new(move || {
                lookup_core(get_thinking_id)
                    .map(|core| core.agent.thinking_level())
                    .unwrap_or(ModelThinkingLevel::Off)
            });
        let set_thinking_id = session_id;
        let set_thinking_level: kiana_ext_api::types::SetThinkingLevelHandler =
            Arc::new(move |level| {
                if let Some(core) = lookup_core(set_thinking_id) {
                    // TS 的 setThinkingLevel 在 appendThinkingLevelChange 失败时同步抛出；
                    // `kiana-ext-api` 的这个动作签名没有错误通道（冻结契约），因此只能忽略。
                    let _ = core.set_thinking_level_impl(level, ModelMutationOptions::default());
                }
            });

        let actions = kiana_ext_api::types::ExtensionActions {
            send_message,
            send_user_message,
            append_entry,
            set_session_name,
            get_session_name,
            set_label,
            get_active_tools,
            get_all_tools,
            get_settings,
            set_active_tools,
            refresh_tools,
            get_commands,
            set_model,
            get_thinking_level,
            set_thinking_level,
        };

        // -- ExtensionContextActions --
        let get_model_id = session_id;
        let context_get_model: Arc<dyn Fn() -> Option<Model> + Send + Sync> =
            Arc::new(move || lookup_core(get_model_id).and_then(|core| core.current_model()));
        let scoped_id = session_id;
        let get_scoped_models: Arc<
            dyn Fn() -> Vec<kiana_config::models::resolver::ScopedModel> + Send + Sync,
        > = Arc::new(move || {
            lookup_core(scoped_id)
                .map(|core| {
                    lock(&core.scoped_models)
                        .iter()
                        .map(|entry| kiana_config::models::resolver::ScopedModel {
                            model: entry.model.clone(),
                            thinking_level: entry.thinking_level,
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
        let idle_id = session_id;
        let is_idle: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
            lookup_core(idle_id)
                .map(|core| core.is_idle())
                .unwrap_or(true)
        });
        let trust_id = session_id;
        let is_project_trusted: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
            lookup_core(trust_id)
                .map(|core| core.settings_manager.is_project_trusted())
                .unwrap_or(false)
        });
        let signal_id = session_id;
        let get_signal: Arc<dyn Fn() -> Option<CancellationToken> + Send + Sync> =
            Arc::new(move || lookup_core(signal_id).and_then(|core| core.agent.signal()));
        let abort_id = session_id;
        let abort: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let Some(core) = lookup_core(abort_id) else {
                return;
            };
            // TS：绑定 abortHandler 时由它接管（交互模式会先恢复队列到编辑器）；否则 abort()。
            if let Some(handler) = lock(&core.extension_abort_handler).clone() {
                handler();
                return;
            }
            core.request_abort();
        });
        let pending_id = session_id;
        let has_pending_messages: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
            lookup_core(pending_id)
                .map(|core| core.agent.tracked_message_count() > 0)
                .unwrap_or(false)
        });
        let shutdown_id = session_id;
        let shutdown: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(core) = lookup_core(shutdown_id)
                && let Some(handler) = lock(&core.extension_shutdown_handler).clone()
            {
                handler();
            }
        });
        let usage_id = session_id;
        let get_context_usage: Arc<
            dyn Fn() -> Option<kiana_ext_api::types::ContextUsage> + Send + Sync,
        > = Arc::new(move || lookup_core(usage_id).and_then(|core| core.get_context_usage_inner()));
        let compact_id = session_id;
        let compact: Arc<dyn Fn(Option<CompactOptions>) + Send + Sync> = Arc::new(move |options| {
            let Some(core) = lookup_core(compact_id) else {
                return;
            };
            let options = options.unwrap_or_default();
            // TS: `void this.compact(...).then(onComplete, onError)`。派发到常驻派发表，
            // 这样即使调用点在另一次扩展派发内部也不会被丢弃。
            spawn_local_dispatch(async move {
                match core.compact(options.custom_instructions, None).await {
                    Ok(result) => {
                        if let Some(on_complete) = options.on_complete {
                            on_complete(result);
                        }
                    }
                    Err(error) => {
                        if let Some(on_error) = options.on_error {
                            on_error(Box::new(error));
                        }
                    }
                }
            });
        });
        let prompt_id = session_id;
        let get_system_prompt: Arc<dyn Fn() -> String + Send + Sync> = Arc::new(move || {
            lookup_core(prompt_id)
                .map(|core| core.system_prompt_inner())
                .unwrap_or_default()
        });
        let system_options_id = session_id;
        let get_system_prompt_options: Option<GetSystemPromptOptionsAction> =
            Some(Arc::new(move || {
                // TS: `getSystemPromptOptions: () => this._baseSystemPromptOptions` —— 始终是
                // 会话的基础选项对象，即使当前有 run 进行中（不使用 `_runSystemPromptOptions`）。
                lookup_core(system_options_id)
                    .and_then(|core| lock(&core.base_system_prompt_options).clone())
                    .map(|options| normalized_to_build_options(&options))
                    .unwrap_or_else(|| BuildSystemPromptOptions {
                        cwd: lookup_core(system_options_id)
                            .map(|core| core.cwd.clone())
                            .unwrap_or_default(),
                        ..Default::default()
                    })
            }));
        let execute_id = session_id;
        let execute_tool: Option<ExecuteToolAction> =
            Some(Arc::new(move |caller_id, name, args, options| {
                // SEC-01-06：dispatch_local 会 spawn_local，任务局部作用域不会自动
                // 传播；在派生点捕获并在子任务里恢复，嵌套执行仍使用发起者作用域。
                let nested_scope = kiana_extensions::runner::current_nested_tool_scope();
                Box::pin(async move {
                    dispatch_local(kiana_extensions::with_optional_nested_tool_scope(
                        nested_scope,
                        async move {
                            match lookup_core(execute_id) {
                                Some(core) => {
                                    core.execute_nested_tool_call(caller_id, name, args, options)
                                        .await
                                }
                                None => AgentToolCallOutcome {
                                    tool_call: AgentToolCall {
                                        kind_tool_call: kiana_ai::types::ToolCallKind::ToolCall,
                                        id: caller_id,
                                        name,
                                        arguments: Default::default(),
                                        thought_signature: None,
                                        namespace: None,
                                        arguments_error: None,
                                    },
                                    result: kiana_agent_core::AgentToolResult {
                                        content: vec![text_content("Session is disposed")],
                                        details: serde_json::Value::Null,
                                        structured_content: None,
                                        usage: None,
                                        is_error: None,
                                        terminate: None,
                                    },
                                    is_error: true,
                                    duration_ms: None,
                                },
                            }
                        },
                    ))
                    .await
                    .unwrap_or_else(|| AgentToolCallOutcome {
                        tool_call: AgentToolCall {
                            kind_tool_call: kiana_ai::types::ToolCallKind::ToolCall,
                            id: String::new(),
                            name: String::new(),
                            arguments: Default::default(),
                            thought_signature: None,
                            namespace: None,
                            arguments_error: None,
                        },
                        result: kiana_agent_core::AgentToolResult {
                            content: vec![text_content("Session is disposed")],
                            details: serde_json::Value::Null,
                            structured_content: None,
                            usage: None,
                            is_error: None,
                            terminate: None,
                        },
                        is_error: true,
                        duration_ms: None,
                    })
                })
            }));
        let callable_id = session_id;
        let get_callable_tools: Option<GetCallableToolsAction> = Some(Arc::new(move || {
            lookup_core(callable_id)
                .map(|core| core.get_callable_tools())
                .unwrap_or_default()
        }));

        let context_actions = kiana_ext_api::types::ExtensionContextActions {
            get_model: context_get_model,
            get_scoped_models,
            is_idle,
            is_project_trusted,
            get_signal,
            abort,
            has_pending_messages,
            shutdown,
            get_context_usage,
            compact,
            get_system_prompt,
            get_system_prompt_options,
            execute_tool,
            get_callable_tools,
        };

        // -- ProviderActions --
        let register_id = session_id;
        let register_provider: Option<
            Arc<dyn Fn(String, kiana_ext_api::types::ProviderConfig) + Send + Sync>,
        > = Some(Arc::new(move |name, config| {
            if let Some(core) = lookup_core(register_id) {
                match core
                    .model_runtime
                    .register_provider(&name, provider_config_to_input(config))
                {
                    Ok(()) => core.refresh_current_model_from_registry(),
                    // TS: `this._modelRuntime.registerProvider(...)` 同步抛出到扩展的
                    // `kiana.registerProvider(...)` 调用点。注入的 Rust 闭包用 panic 形态
                    // “抛出”，由 kiana-extensions runner 的 `catch_item` 转成 JS 异常。
                    Err(error) => throw_provider_error(error),
                }
            }
        }));
        let register_native_id = session_id;
        let register_native_provider: Option<RegisterNativeProviderAction> =
            Some(Arc::new(move |provider| {
                if let Some(core) = lookup_core(register_native_id) {
                    match core.model_runtime.register_native_provider(provider) {
                        Ok(()) => core.refresh_current_model_from_registry(),
                        Err(error) => throw_provider_error(error),
                    }
                }
            }));
        let unregister_id = session_id;
        let unregister_provider: Option<Arc<dyn Fn(String) + Send + Sync>> =
            Some(Arc::new(move |name| {
                if let Some(core) = lookup_core(unregister_id) {
                    core.model_runtime.unregister_provider(&name);
                    core.refresh_current_model_from_registry();
                }
            }));
        let register_virtual_id = session_id;
        let register_virtual_model: Option<
            Arc<dyn Fn(kiana_session_core::virtual_models::VirtualModelDefinition) + Send + Sync>,
        > = Some(Arc::new(move |definition| {
            if let Some(core) = lookup_core(register_virtual_id) {
                match core.model_runtime.register_virtual_model(definition) {
                    Ok(()) => core.refresh_current_model_from_registry(),
                    Err(error) => throw_provider_error(error),
                }
            }
        }));
        let unregister_virtual_id = session_id;
        let unregister_virtual_model: Option<Arc<dyn Fn(String, String) + Send + Sync>> =
            Some(Arc::new(move |provider, id| {
                if let Some(core) = lookup_core(unregister_virtual_id) {
                    core.model_runtime.unregister_virtual_model(&provider, &id);
                    core.refresh_current_model_from_registry();
                }
            }));
        let provider_actions = kiana_extensions::runner::ProviderActions {
            register_provider,
            register_native_provider,
            unregister_provider,
            register_virtual_model,
            unregister_virtual_model,
        };

        runner.bind_core(actions, context_actions, Some(provider_actions));
    }

    /// `_restoreToolsFromTranscript`：会话从持久化恢复时重建激活工具集 —— 收集全部
    /// system 消息提到过的工具名，从注册表补上「注册即激活」且未被提到的新工具，再按
    /// modifiers 与 allowlist 过滤后激活。
    fn restore_tools_from_transcript(&self, modifiers: &[String]) {
        lock(&self.core.pending_tool_names).clear();
        let system_messages: Vec<AgentMessage> = self
            .core
            .branch()
            .into_iter()
            .filter_map(|entry| match entry {
                SessionEntry::Message(entry) if entry.message.role() == "system" => {
                    Some(entry.message)
                }
                _ => None,
            })
            .collect();
        if system_messages.is_empty() {
            return;
        }
        let mut mentioned: HashSet<String> = HashSet::new();
        for message in &system_messages {
            if let AgentMessage::Standard(Message::System(system)) = message {
                if let Some(tools) = &system.tools_added {
                    mentioned.extend(tools.iter().map(|tool| tool.name.clone()));
                }
                if let Some(tools) = &system.tools_removed {
                    mentioned.extend(tools.iter().map(|tool| tool.name.clone()));
                }
            }
        }
        let new_tools: Vec<String> = lock(&self.core.tool_registry)
            .keys()
            .filter(|name| {
                !mentioned.contains(*name)
                    && !lock(&self.core.base_tool_definitions).contains_key(*name)
                    && self.core.is_activated_on_registration(name)
            })
            .cloned()
            .collect();
        let llm: Vec<Message> = convert_to_llm(&system_messages);
        let mut base: Vec<String> = get_current_tools(&llm)
            .into_iter()
            .map(|tool| tool.name)
            .collect();
        base.extend(new_tools);
        let names = kiana_config::settings::tools::apply_tool_modifiers(&base, modifiers);
        *lock(&self.core.pending_tool_names) = names
            .iter()
            .filter(|name| self.core.is_allowed_tool(name))
            .cloned()
            .collect();
        self.core.set_active_tools(&names);
    }

    // -- 公开访问器 ---------------------------------------------------------

    /// `modelRuntime`。
    pub fn model_runtime(&self) -> &ModelRuntime {
        &self.core.model_runtime
    }

    /// TS 的公开 `agent` 字段（`session.agent`）。
    ///
    /// `modes/rpc/rpc-mode.ts` 与 `modes/print-mode.ts` 额外订阅 `session.agent`，在每个
    /// agent 事件后 `await waitForRawStdoutBackpressure()`（stdout 背压）；没有这个访问器
    /// 时 `kiana-rpc-print` 无法复刻该订阅。
    pub fn agent(&self) -> Agent {
        self.core.agent.clone()
    }

    /// TS 的公开 `settingsManager` 字段（交互模式的 `/bug`、`/share` 等读取设置）。
    pub fn settings_manager(&self) -> SettingsManager {
        self.core.settings_manager.clone()
    }

    /// `subscribe(listener)`。
    pub fn subscribe(&self, listener: AgentSessionEventListener) -> AgentSessionUnsubscribe {
        let id = self.core.next_listener_id.fetch_add(1, Ordering::SeqCst);
        lock(&self.core.event_listeners).push((id, Arc::clone(&listener)));
        let listeners = Arc::downgrade(&self.core);
        Box::new(move || {
            if let Some(core) = listeners.upgrade() {
                let mut entries = lock(&core.event_listeners);
                if let Some(index) = entries.iter().position(|(candidate_id, candidate)| {
                    *candidate_id == id && Arc::ptr_eq(candidate, &listener)
                }) {
                    entries.remove(index);
                }
            }
        })
    }

    /// `dispose()`。
    /// 第 9 周：把内存遥测交给 OTLP exporter；没有 exporter 时 no-op。
    ///
    /// 应在 tokio runtime 退出前调用（`AgentSessionRuntime::dispose` 已接线）。
    pub async fn flush_telemetry(&self) {
        let _ = self.core.telemetry.flush().await;
    }

    /// 当前（或最近一次）run 的汇总；TUI 状态栏/评测使用。
    pub fn run_summary(&self) -> Option<kiana_agent_core::AgentRunSummary> {
        lock(&self.core.run_collector)
            .as_ref()
            .map(|collector| collector.summary())
    }

    /// 当前（或最近一次）run 的覆盖率（注册工具 vs 实际调用）。
    pub fn run_coverage(&self) -> Option<kiana_agent_core::AgentRunCoverage> {
        lock(&self.core.run_collector)
            .as_ref()
            .map(|collector| collector.coverage())
    }

    pub fn dispose(&self) {
        // 技能激活只在会话内有效；销毁时全部撤销（`allowed-tools` 不会泄漏到后续会话）。
        self.core.end_skill_session();
        self.core.abort_retry();
        self.core.abort_compaction();
        self.core.abort_branch_summary();
        for (_id, token) in lock(&self.core.bash_abort).iter() {
            token.cancel();
        }
        self.core.agent.abort();
        // 第 11 周后半：正常销毁时标记 clean shutdown（保留 claim、不消耗 attempt）。
        if let Some(continuity) = &self.core.continuity {
            continuity.shutdown();
        }
        if let Some(runner) = self.core.runner() {
            runner.invalidate(Some(
                "This extension ctx is stale after session replacement or reload. Do not use a captured kiana or command ctx after ctx.newSession(), ctx.fork(), ctx.switchSession(), or ctx.reload(). For newSession, fork, and switchSession, move post-replacement work into withSession and use the ctx passed to withSession. For reload, do not use the old ctx after await ctx.reload().".to_string(),
            ));
        }
        if let Some(subscription) = lock(&self.core.subscription).take() {
            subscription.unsubscribe();
        }
        lock(&self.core.event_listeners).clear();
        if let Some(warmer) = &self.core.cache_warmer {
            warmer.set_on_warmed(None);
            warmer.cancel();
        }
        let session_id = self.core.session_id();
        let _ = kiana_ai::session_resources::cleanup_session_resources(Some(session_id.as_str()));
        let registry_id = self.core.registry_id.load(Ordering::SeqCst) as usize;
        if registry_id != 0 {
            unregister_core(registry_id);
        }
        unregister_loader(self.resource_loader_id);
    }

    /// `refreshContext()`。
    pub fn refresh_context(&self) {
        self.core.refresh_finalized_context();
    }

    /// `get state()`。
    pub fn state(&self) -> kiana_agent_core::types::AgentState {
        self.core.agent.state()
    }

    /// `cacheWarmingStatus`。
    pub fn cache_warming_status(&self) -> Option<CacheWarmingStatus> {
        self.core.cache_warmer.as_ref().map(CacheWarmer::status)
    }

    /// `setCacheWarmingMode(mode)`。
    pub fn set_cache_warming_mode(&self, mode: kiana_config::settings::schema::CacheWarmingMode) {
        self.core.settings_manager.set_cache_warming_mode(mode);
        if let Some(warmer) = &self.core.cache_warmer {
            warmer.on_mode_changed();
        }
    }

    /// `get model()`。
    pub fn model(&self) -> Option<Model> {
        self.core.current_model()
    }

    /// `get thinkingLevel()`。
    pub fn thinking_level(&self) -> ModelThinkingLevel {
        self.core.agent.thinking_level()
    }

    /// `get routedModel()`。
    pub fn routed_model(&self) -> Option<RoutedModel> {
        self.core.routed_model()
    }

    /// `get isStreaming()`。
    pub fn is_streaming(&self) -> bool {
        self.core.is_streaming_active()
    }

    /// `get isIdle()`。
    pub fn is_idle(&self) -> bool {
        self.core.is_idle()
    }

    /// `get systemPrompt()`。
    pub fn system_prompt(&self) -> String {
        self.core.system_prompt_inner()
    }

    /// `get retryAttempt()`。
    pub fn retry_attempt(&self) -> u64 {
        self.core.retry_attempt.load(Ordering::SeqCst)
    }

    /// `getActiveToolNames()`。
    pub fn get_active_tool_names(&self) -> Vec<String> {
        self.core.get_active_tool_names()
    }

    /// 设置 plan / plan-mode 状态（宿主或 plan-mode 扩展的显式入口）。
    ///
    /// 下一次 pruning / 压缩恢复读取新值；不写会话文件（扩展用 `appendEntry("plan-mode")`
    /// 持久化，会话启动时会自动恢复）。
    pub fn set_plan_state(&self, state: SessionPlanState) {
        *lock(&self.core.plan_state) = state;
    }

    /// 当前 plan 状态（`content` 缺失时按 `path` 读取）。
    pub fn plan_state(&self) -> SessionPlanState {
        self.core.plan_state_snapshot()
    }

    /// 激活一个技能（宿主入口，例如 cron turn 的 `skills` 列表）。
    ///
    /// 等价于用户 `/skill:<name>`：校验 `user-invocable` 并登记激活，`allowed-tools`
    /// 立即生效。没有加载技能或名字未知时返回可操作错误。
    pub fn activate_skill(&self, name: &str) -> Result<(), String> {
        let guard = lock(&self.core.skill_tool);
        let Some(tool) = guard.as_ref() else {
            return Err("no skills are loaded for this session".to_string());
        };
        tool.activate_user(name, "")
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// 撤销一个技能的激活（`allowed-tools` 立即失效，同一请求重新回到 `Ask`）。
    ///
    /// 返回是否找到并撤销。用户入口是 `/skill:deactivate <name>`；宿主也可以直接调用。
    pub fn deactivate_skill(&self, name: &str) -> bool {
        lock(&self.core.skill_tool)
            .as_ref()
            .is_some_and(|tool| tool.deactivate(name))
    }

    /// 设置技能激活 TTL（`None` 表示直到显式撤销/会话结束）。
    ///
    /// 生产配置入口是 settings 的 `skills.activationTtlSeconds`（构造/刷新时应用）；
    /// 这里供宿主运行期覆盖。
    pub fn set_skill_activation_ttl(&self, ttl: Option<std::time::Duration>) {
        if let Some(tool) = lock(&self.core.skill_tool).as_ref() {
            tool.set_ttl(ttl);
        }
    }

    /// 当前有效技能激活（诊断/UI）。
    pub fn active_skill_activations(
        &self,
    ) -> Vec<kiana_resources::skills::activation::SkillActivation> {
        lock(&self.core.skill_tool)
            .as_ref()
            .map(|tool| tool.active_activations(kiana_resources::skills::activation::now_utc()))
            .unwrap_or_default()
    }

    /// 当前 run 的 W3C `traceparent`（bash 子进程注入/诊断；没有活动 run 时为 `None`）。
    pub fn current_traceparent(&self) -> Option<String> {
        self.core
            .telemetry
            .current_trace_context()
            .map(|trace| trace.traceparent.to_header())
    }

    /// `getCallableToolNames()`。
    pub fn get_callable_tool_names(&self) -> Vec<String> {
        self.core
            .get_callable_tools()
            .into_iter()
            .map(|tool| tool.name)
            .collect()
    }

    /// `getAllTools()`。
    pub fn get_all_tools(&self) -> Vec<ToolInfo> {
        self.core.get_all_tools()
    }

    /// `getToolDefinition(name)`。
    pub fn get_tool_definition(&self, name: &str) -> Option<ToolDefinition> {
        // TS 的 `refreshTools()` 立即重建注册表；Rust 的刷新推迟到读取点（避开扩展派发期
        // 的重入），因此这里与 `getAllTools`/`getActiveToolNames` 一样先冲刷。
        self.core.flush_pending_tool_refresh();
        lock(&self.core.tool_definitions)
            .get(name)
            .map(|entry| entry.definition.clone())
    }

    /// `setActiveToolsByName(toolNames)`。
    pub fn set_active_tools_by_name(&self, tool_names: Vec<String>) {
        self.core.set_active_tools_by_name(&tool_names);
    }

    /// `get isCompacting()`。
    pub fn is_compacting(&self) -> bool {
        self.core.is_compacting()
    }

    /// `get messages()`。
    pub fn messages(&self) -> Vec<AgentMessage> {
        self.core.agent.messages()
    }

    /// `messages.length`（O(1)，不克隆 transcript）。
    pub fn message_count(&self) -> usize {
        self.core.agent.message_count()
    }

    /// `get steeringMode()`。
    pub fn steering_mode(&self) -> QueueMode {
        self.core.agent.steering_mode()
    }

    /// `get followUpMode()`。
    pub fn follow_up_mode(&self) -> QueueMode {
        self.core.agent.follow_up_mode()
    }

    /// `get sessionFile()`。
    pub fn session_file(&self) -> Option<String> {
        self.core.session_file()
    }

    /// `get sessionId()`。
    pub fn session_id(&self) -> String {
        self.core.session_id()
    }

    /// `get sessionName()`。
    pub fn session_name(&self) -> Option<String> {
        self.core.session_name()
    }

    /// `get scopedModels()`。
    pub fn scoped_models(&self) -> Vec<ScopedModel> {
        lock(&self.core.scoped_models).clone()
    }

    /// `setScopedModels(scopedModels)`。
    pub fn set_scoped_models(&self, scoped_models: Vec<ScopedModel>) {
        *lock(&self.core.scoped_models) = scoped_models;
    }

    /// `get promptTemplates()`。
    pub fn prompt_templates(&self) -> Vec<PromptTemplate> {
        self.core.prompt_templates_snapshot()
    }

    /// `get resourceLoader()`。
    pub fn resource_loader(&self) -> Arc<dyn ResourceLoader> {
        self.loader()
    }

    /// `get extensionRunner()`。
    pub fn extension_runner(&self) -> Arc<ExtensionRunner> {
        self.core.runner_required()
    }

    /// `get sessionManager()`（返回当前状态的快照管理器）。
    pub fn session_manager(&self) -> Arc<dyn ReadonlySessionManager> {
        Arc::clone(&self.core.snapshot) as Arc<dyn ReadonlySessionManager>
    }

    /// TS 的 `sessionManager` 是公开的可变字段（测试/嵌入方直接调用 `appendMessage` 等）。
    /// Rust 的变更方法需要 `&mut self`，因此用闭包暴露同一对象；快照视图在调用后刷新。
    pub fn with_session_manager_mut<R>(&self, f: impl FnOnce(&mut SessionManager) -> R) -> R {
        self.core.with_session_mut(f)
    }

    /// `newSession({ setup })` 期间把 Core 的会话读写重定向到 setup 持有的共享管理器。
    pub(crate) fn set_session_override(&self, manager: Option<Arc<Mutex<SessionManager>>>) {
        *lock(&self.core.session_override) = manager;
    }

    /// `hasExtensionHandlers(eventType)`。
    pub fn has_extension_handlers(&self, event_type: &str) -> bool {
        self.core
            .runner()
            .is_some_and(|runner| runner.has_handlers(event_type))
    }

    // -- 队列 ---------------------------------------------------------------

    /// `steer(text, images?, options?)`。
    pub async fn steer(
        &self,
        text: String,
        images: Option<Vec<ImageContent>>,
        source: Option<InputSource>,
    ) -> Result<QueuedInputDisposition, AgentSessionError> {
        self.core
            .queue_user_input(
                text,
                images,
                DeliverMode::Steer,
                source.unwrap_or(InputSource::Interactive),
            )
            .await
    }

    /// `followUp(text, images?, options?)`。
    pub async fn follow_up(
        &self,
        text: String,
        images: Option<Vec<ImageContent>>,
        source: Option<InputSource>,
    ) -> Result<QueuedInputDisposition, AgentSessionError> {
        self.core
            .queue_user_input(
                text,
                images,
                DeliverMode::FollowUp,
                source.unwrap_or(InputSource::Interactive),
            )
            .await
    }

    /// `sendCustomMessage(message, options?)`。
    pub async fn send_custom_message(
        &self,
        message: CustomMessage,
        trigger_turn: Option<bool>,
        deliver_as: Option<DeliverAs>,
    ) -> Result<(), AgentSessionError> {
        self.core
            .send_custom_message(message, trigger_turn, deliver_as)
            .await
    }

    /// `sendUserMessage(content, options?)`。
    pub async fn send_user_message(
        &self,
        content: UserContent,
        options: Option<SendUserMessageOptions>,
    ) -> Result<(), AgentSessionError> {
        self.core.send_user_message(content, options).await
    }

    /// `clearQueue()`。
    pub fn clear_queue(&self) -> (Vec<String>, Vec<String>) {
        self.core.clear_queue()
    }

    /// `get pendingMessageCount()`。
    pub fn pending_message_count(&self) -> usize {
        self.core.agent.tracked_message_count()
    }

    /// `getSteeringMessages()`。
    pub fn get_steering_messages(&self) -> Vec<String> {
        self.core
            .agent
            .tracked_messages(|_, message| agent_message_text(message))
            .0
    }

    /// `getFollowUpMessages()`。
    pub fn get_follow_up_messages(&self) -> Vec<String> {
        self.core
            .agent
            .tracked_messages(|_, message| agent_message_text(message))
            .1
    }

    /// Returns stable IDs and the text of pending steering and follow-up user messages.
    pub fn queued_user_messages(&self) -> (Vec<QueuedUserMessage>, Vec<QueuedUserMessage>) {
        self.core
            .agent
            .tracked_messages(|id, message| QueuedUserMessage {
                id,
                text: agent_message_text(message),
            })
    }

    /// Replaces the text in place while retaining the delivery mode and attachments.
    /// Returns false if the queue has already handed the selected message to the agent.
    pub fn edit_queued_user_message(
        &self,
        kind: PendingMessageKind,
        id: PendingMessageId,
        text: String,
    ) -> Result<bool, AgentSessionError> {
        if text.trim().is_empty() {
            return Err(AgentSessionError::other(
                "A queued message cannot be empty.",
            ));
        }
        if text.starts_with('/') {
            self.core.throw_if_extension_command(&text)?;
        }
        let edited = self.core.agent.edit_tracked_message(kind, id, |message| {
            let AgentMessage::Standard(Message::User(user)) = message else {
                unreachable!("only session user messages are tracked");
            };
            match &mut user.content {
                UserContent::Blocks(blocks) => blocks[0] = text_content(text),
                UserContent::Text(content) => *content = text,
            }
        });
        if edited {
            self.core.emit_queue_update();
        }
        Ok(edited)
    }

    /// Deletes a specific pending user message without affecting other entries.
    pub fn remove_queued_user_message(
        &self,
        kind: PendingMessageKind,
        id: PendingMessageId,
    ) -> bool {
        let removed = self.core.agent.remove_tracked_message(kind, id);
        if removed {
            self.core.emit_queue_update();
        }
        removed
    }

    /// `prompt(text, options?)`。
    pub async fn prompt(
        &self,
        text: String,
        options: PromptOptions,
    ) -> Result<(), AgentSessionError> {
        self.core.prompt(text, options).await
    }

    /// Replays a pending compaction message only in the session that queued it.
    ///
    /// If extensions or preflight checks yield, re-evaluate whether the session
    /// can receive a streaming message before handing it to the agent queue.
    pub async fn replay_compaction_prompt(
        &self,
        session_id: String,
        text: String,
        options: PromptOptions,
    ) -> Result<(), AgentSessionError> {
        self.core
            .prompt_with_replay_session(text, options, Some(session_id))
            .await
    }

    // -- 第 11 周后半：恢复 / 连续性 ----------------------------------------

    /// 会话打开时的恢复分类（`None` 表示没有可用的分类结果）。
    pub fn recovery_classification(&self) -> Option<RecoveryClass> {
        lock(&self.core.initial_recovery)
            .as_ref()
            .map(|plan| plan.classification.class)
    }

    /// 会话打开时的完整恢复计划（只读快照）。
    pub fn recovery_plan(&self) -> Option<RecoveryPlan> {
        lock(&self.core.initial_recovery).clone()
    }

    /// 取走恢复 continuation（`InterruptedPrompt` 的尾部 user 重放 / `InterruptedTurn`
    /// 的合成结果）。
    ///
    /// `InterruptedTurn` 的合成结果已经写进 canonical transcript；`InterruptedPrompt`
    /// 的 `ReplayUser` 由宿主负责用 `entry_id` 去重后发送一次。本方法只交付一次。
    pub fn take_recovery_continuation(&self) -> Option<RecoveryContinuation> {
        lock(&self.core.pending_recovery).take()
    }

    /// 消费恢复 continuation 并在会话内执行一次（SDK/CLI 启动路径调用）。
    ///
    /// - `InterruptedPrompt::ReplayUser`：按 `entry_id` 去重（canonical 里的
    ///   `kiana.recovery-replay` 标记），用原 user 消息启动一次 run，不新增 user entry；
    /// - `InterruptedTurn::SyntheticToolResults`：合成结果已经由构造期修复写进
    ///   canonical，下一次正常 prompt 会带上它们，因此这里返回 `Ok(false)`（不额外发请求）。
    ///
    /// 返回 `true` 表示确实重放了一次。continuation 只交付一次：调用后
    /// [`Self::take_recovery_continuation`] 为 `None`。
    pub async fn resume_recovery_continuation(&self) -> Result<bool, AgentSessionError> {
        // I-02：执行权被拒（另一个 writer/执行者）时不得重放；否则会在别人的会话上
        // 追加 canonical 条目。
        if self.execution_refusal().is_some() {
            return Ok(false);
        }
        let Some(continuation) = self.take_recovery_continuation() else {
            return Ok(false);
        };
        match continuation {
            RecoveryContinuation::ReplayUser { entry_id, message } => {
                if self.core.recovery_replay_recorded(&entry_id) {
                    return Ok(false);
                }
                // 两阶段：先写 intent（计划重放），成功启动并完成后再写 dispatched。
                // 若 `start_run` 失败，只剩 intent；下次启动仍可重试，不会被永久抑制。
                // 反过来，若进程在 run 中途被杀，canonical 里的 assistant/tool_call 会让
                // 分类变成 InterruptedTurn，走合成结果而不是再次重放 user。
                if !self.core.recovery_replay_intent_recorded(&entry_id) {
                    self.core.record_recovery_replay_intent(&entry_id)?;
                }
                self.core
                    .start_recovery_replay(message, entry_id.clone())
                    .await?;
                self.core.record_recovery_replay(&entry_id)?;
                Ok(true)
            }
            RecoveryContinuation::SyntheticToolResults { .. } => Ok(false),
        }
    }

    /// 连续性接线是否启用。
    pub fn continuity_enabled(&self) -> bool {
        self.core.continuity.is_some()
    }

    /// 连续性接线的诊断（执行所有权拒绝、checkpoint/ledger 失败）。
    pub fn continuity_diagnostics(&self) -> Vec<String> {
        self.core
            .continuity
            .as_ref()
            .map(|continuity| {
                let mut diagnostics = self.core.config_diagnostics.clone();
                diagnostics.extend(continuity.diagnostics());
                diagnostics
            })
            .unwrap_or_default()
    }

    /// 当前采集的验收执行记录。
    pub fn acceptance_records(&self) -> Vec<crate::acceptance::ExecutionRecord> {
        self.core
            .continuity
            .as_ref()
            .map(|continuity| continuity.execution_records())
            .unwrap_or_default()
    }

    /// 用当前采集的执行记录判定 acceptance criteria。
    ///
    /// 未启用连续性接线时返回一个空上下文：所有 criteria 都是 `Unverified`（绝不静默
    /// 通过）。
    pub fn evaluate_acceptance(&self, criteria: &[String]) -> crate::acceptance::AcceptanceReport {
        let workdir = PathBuf::from(&self.core.cwd);
        match &self.core.continuity {
            Some(continuity) => continuity.evaluate(criteria, &workdir),
            None => crate::acceptance::evaluate_acceptance(
                criteria,
                &crate::acceptance::AcceptanceContext::new(&workdir, &[]),
            ),
        }
    }

    /// checkpoint manager（restore / prune 入口）；连续性关闭或 checkpoint 未启用时
    /// 返回 `None`。
    pub fn checkpoint_manager(&self) -> Option<&crate::checkpoint::CheckpointManager> {
        self.core
            .continuity
            .as_ref()
            .and_then(|continuity| continuity.checkpoint_manager())
    }

    /// 恢复最新 checkpoint。只还原“当前内容 == agent 最后一次写入”的文件；用户手改
    /// 过的文件进入 `skipped_user_edits`（调用方必须展示）。
    pub fn restore_checkpoint(
        &self,
    ) -> Result<Option<crate::checkpoint::RestoreReport>, crate::checkpoint::CheckpointError> {
        let Some(continuity) = &self.core.continuity else {
            return Ok(None);
        };
        let Some(manager) = continuity.checkpoint_manager() else {
            return Ok(None);
        };
        let workdir = Path::new(&self.core.cwd);
        let ledger = manager.ledger(workdir)?;
        manager.restore(workdir, None, &ledger).map(Some)
    }

    /// 后台任务管理器；连续性关闭或后台任务未启用时返回 `None`。
    pub fn background_task_manager(
        &self,
    ) -> Option<&Arc<crate::background::BackgroundTaskManager>> {
        self.core
            .continuity
            .as_ref()
            .and_then(|continuity| continuity.background_manager())
    }

    /// 启动一次后台任务；立即返回 task id，任务在 manager 拥有的 tokio task 中继续。
    ///
    /// 工作闭包必须是 `Send + 'static`（tokio::spawn 的约束）；会话本身是 `!Send`，
    /// 因此这个入口面向外部命令/网络工作，而不是递归驱动同一个 AgentSession。
    pub async fn start_background_task<F, Fut>(
        &self,
        spec: crate::background::BackgroundTaskSpec,
        work: F,
    ) -> Result<crate::background::BackgroundTaskHandle, crate::background::BackgroundTaskError>
    where
        F: FnOnce(crate::background::BackgroundTaskContext) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = crate::background::TaskOutcome> + Send + 'static,
    {
        let Some(manager) = self.background_task_manager() else {
            return Err(crate::background::BackgroundTaskError::NoRuntime);
        };
        manager.start(spec, work).await
    }

    /// 当前待投递的后台任务 terminal 通知数量（下一轮 run 开始时自动注入）。
    pub fn pending_background_notifications(&self) -> usize {
        self.core
            .continuity
            .as_ref()
            .map(|continuity| continuity.pending_background_notifications())
            .unwrap_or(0)
    }

    /// 启动时 sweep 后台任务（恢复或 terminalize 崩溃遗留记录）。
    pub async fn sweep_background_tasks(
        &self,
    ) -> Result<Option<crate::background::SweepReport>, crate::background::BackgroundTaskError>
    {
        match self.background_task_manager() {
            Some(manager) => manager
                .sweep_for_session(Some(self.session_id().as_str()))
                .await
                .map(Some),
            None => Ok(None),
        }
    }

    /// 执行所有权拒绝原因（另一个存活进程持有本会话的执行 claim）。
    ///
    /// `Some` 时本会话不能执行 run，也不应该接管 durable 目录：另一个进程可能仍在
    /// 使用这些存储，`sweep`/`recover` 连目录租约都不该拿。
    pub fn execution_refusal(&self) -> Option<&str> {
        self.core.execution_refusal.as_deref()
    }

    /// 启动阶段 `recover_work` 的结果（由 `sdk::create_agent_session` 写入）。
    ///
    /// `None` 表示没有 durable Work 账本或尚未执行恢复；`Some(Ok(report))` 是成功
    /// （空报告表示没有遗留 Work）；`Some(Err(_))` 是恢复失败。
    pub fn work_recovery(
        &self,
    ) -> Option<Result<Option<crate::subagent::WorkRecoveryReport>, String>> {
        lock(&self.core.work_recovery).clone()
    }

    /// 记录启动恢复结果（`sdk` 启动阶段使用）。
    pub(crate) fn record_work_recovery(
        &self,
        outcome: Result<Option<crate::subagent::WorkRecoveryReport>, String>,
    ) {
        *lock(&self.core.work_recovery) = Some(outcome);
    }

    /// 追加一条连续性诊断（启动 sweep 失败等），与 `continuity_diagnostics()` 同源。
    pub(crate) fn record_continuity_diagnostic(&self, message: String) {
        if let Some(continuity) = &self.core.continuity {
            continuity.push_diagnostic(message);
        }
    }

    /// 会话级 Work 账本；连续性或 `continuity.work` 关闭时返回 `None`。
    pub fn durable_work_store(&self) -> Option<Arc<crate::subagent::DurableWorkStore>> {
        let store = self
            .core
            .continuity
            .as_ref()
            .and_then(|continuity| continuity.work_store().cloned())?;
        // 编排层 telemetry：每次取账本时把会话的 context 注入 store。span 是诊断，
        // 失败不影响账本提交；重复设置只是覆盖同一个 Arc。
        store.set_telemetry(self.core.telemetry.context());
        Some(store)
    }

    /// 当前会话的 Work 图视图；没有 durable 账本时返回 `None`。
    ///
    /// 视图不缓存状态：`refresh()` 从权威账本重建，事件流只是 best-effort 投影。
    pub fn work_graph_view(&self) -> Option<crate::subagent::WorkGraphView> {
        self.durable_work_store()
            .map(|store| crate::subagent::WorkGraphView::for_session(store, self.session_id()))
    }

    /// 所有可读会话的 Work 图集合视图；`skipped_sessions` 非零表示图不完整。
    pub fn work_graph_set_view(&self) -> Option<crate::subagent::WorkGraphView> {
        self.durable_work_store()
            .map(crate::subagent::WorkGraphView::all_sessions)
    }

    /// 用户直接创建一个零 Run 的 Work（`/work create` 的编程入口）。
    pub async fn create_work(
        &self,
        objective: impl Into<String>,
        acceptance_criteria: Vec<String>,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        use crate::subagent::work::WorkStore as _;
        use crate::subagent::work_store::{WorkHeader, WorkLifecycle};
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let objective = objective.into();
        let objective = objective.trim();
        if objective.is_empty() {
            return Err("work objective must not be empty".to_string());
        }
        let session_id = self.session_id();
        let work_id = store
            .allocate_work_id(&session_id)
            .await
            .map_err(|error| error.to_string())?;
        let now = crate::subagent::work::WorkClock::now_ms(&crate::subagent::work::SystemWorkClock);
        let header = WorkHeader {
            work_uid: crate::subagent::work_store::new_work_uid(),
            work_id,
            conversation_id: session_id.clone(),
            owner_conversation_id: session_id,
            reference_only: false,
            forked_from: None,
            objective: objective.to_string(),
            constraints: Vec::new(),
            acceptance_criteria,
            default_profile: "general-purpose".to_string(),
            state: WorkLifecycle::Open,
            active_run_id: None,
            created_at_ms: now,
            updated_at_ms: now,
            created_by: "user".to_string(),
            legacy_resumed_from: None,
            detached: false,
            runs: std::collections::BTreeMap::new(),
        };
        let legacy_was_on = crate::work_context::legacy_mode_from_entries(&self.core.branch());
        let header = store
            .create_work(header)
            .await
            .map_err(|error| error.to_string())?;
        self.core.invalidate_work_scope();
        if legacy_was_on {
            // 新建 Work 后确定性关闭 LegacyChat（D4：legacy 仅显式且不遮蔽新 Work）。
            self.set_work_legacy(false);
        }
        Ok(header)
    }

    /// 本会话创建/拥有的 Work header 列表。
    pub async fn work_headers(
        &self,
    ) -> Result<Vec<crate::subagent::work_store::WorkHeader>, String> {
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        store
            .list_work_headers(&self.session_id())
            .await
            .map_err(|error| error.to_string())
    }

    /// 某个 Work 的全部 Run（按创建时间升序）。
    pub async fn work_runs(
        &self,
        work_id: crate::subagent::WorkId,
    ) -> Result<Vec<crate::subagent::WorkRecord>, String> {
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        store
            .list_work_runs(&self.session_id(), work_id)
            .await
            .map_err(|error| error.to_string())
    }

    /// 把零 Run / 已拒绝的 Work 标记为 `submitted`（等待验证）。
    ///
    /// 有活动 Run 时拒绝：运行中的 Work 由 Run 终态自动进入 `submitted`。
    pub async fn submit_work(
        &self,
        work_id: crate::subagent::WorkId,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        use crate::subagent::work_store::WorkLifecycle;
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let header = store
            .set_work_state(
                &self.session_id(),
                work_id,
                &[WorkLifecycle::Open, WorkLifecycle::Rejected],
                WorkLifecycle::Submitted,
            )
            .await
            .map_err(|error| error.to_string())?;
        self.core.invalidate_work_scope();
        Ok(header)
    }

    /// 独立验证结论：通过 → `accepted`，失败 → `rejected`。
    pub async fn finish_work_verification(
        &self,
        work_id: crate::subagent::WorkId,
        accepted: bool,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        use crate::subagent::work_store::WorkLifecycle;
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let next = if accepted {
            WorkLifecycle::Accepted
        } else {
            WorkLifecycle::Rejected
        };
        let header = store
            .set_work_state(
                &self.session_id(),
                work_id,
                &[WorkLifecycle::Submitted],
                next,
            )
            .await
            .map_err(|error| error.to_string())?;
        self.core.invalidate_work_scope();
        Ok(header)
    }

    /// 统一 Verification Gate（VER-01 / VER-02）。
    ///
    /// 与 `finish_work_verification` 的裸状态转换不同，本方法必须：
    /// 1. 只验证 `Submitted` 的 Work；
    /// 2. 使用创建时冻结的 `acceptance_criteria`；
    /// 3. 重算持久化证据的 digest（`verify_work`），至少一条 Verified 且无 Mismatch；
    /// 4. 用实际工作区的 `git` revision 绑定结论；
    /// 5. 把结论写入 `kiana.work.verification` 审计条目后才改变状态。
    ///
    /// 任一条件无法满足时返回 `Unverified` 并保持 `Submitted`：没有证据就不能
    /// 产生 Verified Acceptance。
    pub async fn verify_work(
        &self,
        work_id: crate::subagent::WorkId,
    ) -> Result<crate::subagent::WorkAcceptanceDecision, String> {
        use crate::acceptance::{AcceptanceContext, AcceptanceStatus, evaluate_acceptance};
        use crate::subagent::work_store::WorkLifecycle;
        use crate::subagent::{
            EvidenceVerdict, WorkAcceptanceDecision, WorkState, WorkTerminal, WorkVerdict,
        };

        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let session_id = self.session_id();
        let Some(header) = store
            .load_work(&session_id, work_id)
            .await
            .map_err(|error| error.to_string())?
        else {
            return Err(format!("Work {} was not found in this session.", work_id.0));
        };
        if header.state != WorkLifecycle::Submitted {
            return Err(format!(
                "Work {} is {}; verification requires submitted",
                work_id.0,
                header.state.as_str()
            ));
        }
        let criteria = header.acceptance_criteria.clone();
        let criteria_hash = crate::subagent::result::sha256_json(&serde_json::json!(criteria));
        let mut reasons: Vec<String> = Vec::new();

        let Some(record) = header.runs.values().max_by_key(|run| run.updated_at_ms) else {
            reasons.push("work has no runs; a claim without execution cannot be verified".into());
            return Ok(WorkAcceptanceDecision {
                work_id,
                run_id: None,
                verdict: WorkVerdict::Unverified,
                criteria,
                criteria_hash,
                workspace_revision: None,
                evidence_verified: 0,
                evidence_mismatches: 0,
                evidence_unverifiable: 0,
                reasons,
            });
        };
        let WorkState::Terminal { result, .. } = &record.state else {
            reasons.push("the latest run is not terminal".into());
            return Ok(WorkAcceptanceDecision {
                work_id,
                run_id: Some(record.run_id.0.clone()),
                verdict: WorkVerdict::Unverified,
                criteria,
                criteria_hash,
                workspace_revision: None,
                evidence_verified: 0,
                evidence_mismatches: 0,
                evidence_unverifiable: 0,
                reasons,
            });
        };

        let evidence = crate::subagent::verify_work(result);
        let evidence_verified = evidence
            .evidence
            .iter()
            .filter(|item| item.verdict == EvidenceVerdict::Verified)
            .count();
        let workspace_revision = git_workspace_revision(
            &record
                .request
                .workdir
                .as_deref()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(&self.core.cwd)),
        );

        let base = WorkAcceptanceDecision {
            work_id,
            run_id: Some(record.run_id.0.clone()),
            verdict: WorkVerdict::Unverified,
            criteria: criteria.clone(),
            criteria_hash: criteria_hash.clone(),
            workspace_revision: workspace_revision.clone(),
            evidence_verified,
            evidence_mismatches: evidence.mismatches,
            evidence_unverifiable: evidence.unverifiable,
            reasons: Vec::new(),
        };

        if criteria.is_empty() {
            reasons.push("work has no frozen acceptance criteria".into());
            return Ok(WorkAcceptanceDecision { reasons, ..base });
        }
        if !matches!(result.terminal, WorkTerminal::Success { .. }) {
            reasons.push(format!(
                "the latest run did not succeed ({})",
                result.terminal.status()
            ));
            let decision = WorkAcceptanceDecision {
                verdict: WorkVerdict::Rejected,
                reasons,
                ..base
            };
            self.record_work_verification_audit(&header, &decision)?;
            store
                .set_work_state(
                    &session_id,
                    work_id,
                    &[WorkLifecycle::Submitted],
                    WorkLifecycle::Rejected,
                )
                .await
                .map_err(|error| error.to_string())?;
            self.core.invalidate_work_scope();
            return Ok(decision);
        }
        if evidence.mismatches > 0 {
            reasons.push(format!(
                "{} persisted evidence receipt(s) failed digest re-checking",
                evidence.mismatches
            ));
            let decision = WorkAcceptanceDecision {
                verdict: WorkVerdict::Rejected,
                reasons,
                ..base
            };
            self.record_work_verification_audit(&header, &decision)?;
            store
                .set_work_state(
                    &session_id,
                    work_id,
                    &[WorkLifecycle::Submitted],
                    WorkLifecycle::Rejected,
                )
                .await
                .map_err(|error| error.to_string())?;
            self.core.invalidate_work_scope();
            return Ok(decision);
        }
        if evidence_verified == 0 || !evidence.verified {
            reasons.push(
                "no complete, re-checkable tool evidence; a digest alone is not verification"
                    .to_string(),
            );
            return Ok(WorkAcceptanceDecision { reasons, ..base });
        }
        let Some(revision) = workspace_revision else {
            reasons.push("the workspace revision is unknown; the result cannot be bound".into());
            return Ok(WorkAcceptanceDecision { reasons, ..base });
        };
        let executions: Vec<crate::acceptance::ExecutionRecord> = result
            .evidence
            .iter()
            .filter(|item| {
                evidence
                    .evidence
                    .iter()
                    .any(|checked| checked.seq == item.seq && checked.verdict == EvidenceVerdict::Verified)
            })
            .filter_map(evidence_as_execution)
            .collect();
        let workdir = record
            .request
            .workdir
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(&self.core.cwd));
        let report = evaluate_acceptance(&criteria, &AcceptanceContext::new(&workdir, &executions));
        let verdict = match report.status {
            AcceptanceStatus::Passed => WorkVerdict::Accepted,
            AcceptanceStatus::Failed => WorkVerdict::Rejected,
            AcceptanceStatus::Unverified => WorkVerdict::Unverified,
        };
        if verdict == WorkVerdict::Unverified {
            reasons.push("acceptance criteria could not be decided from independent evidence".into());
        }
        let decision = WorkAcceptanceDecision {
            verdict,
            workspace_revision: Some(revision),
            reasons,
            ..base
        };
        self.record_work_verification_audit(&header, &decision)?;
        if verdict != WorkVerdict::Unverified {
            let next = if verdict == WorkVerdict::Accepted {
                WorkLifecycle::Accepted
            } else {
                WorkLifecycle::Rejected
            };
            store
                .set_work_state(&session_id, work_id, &[WorkLifecycle::Submitted], next)
                .await
                .map_err(|error| error.to_string())?;
            self.core.invalidate_work_scope();
        }
        Ok(decision)
    }

    /// 用户显式覆盖未通过的验收。
    ///
    /// 这不是验证成功：状态是 `UserAcceptedUnverified`，审计记录操作者、时间、
    /// 关联 Work/Run、冻结 criteria 哈希、workspace revision 与用户给出的理由。
    pub async fn force_accept_work(
        &self,
        work_id: crate::subagent::WorkId,
        reason: impl Into<String>,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        use crate::subagent::work_store::WorkLifecycle;
        let reason = reason.into();
        if reason.trim().is_empty() {
            return Err("a user override must record a reason".to_string());
        }
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let session_id = self.session_id();
        let Some(header) = store
            .load_work(&session_id, work_id)
            .await
            .map_err(|error| error.to_string())?
        else {
            return Err(format!("Work {} was not found in this session.", work_id.0));
        };
        // 用户覆盖可以作用于「等待验证」或「独立验证已拒绝」的 Work；不能覆盖
        // 正在运行/已接受/已关闭的状态。
        if !matches!(
            header.state,
            WorkLifecycle::Submitted | WorkLifecycle::Rejected
        ) {
            return Err(format!(
                "Work {} is {}; user acceptance requires submitted or rejected",
                work_id.0,
                header.state.as_str()
            ));
        }
        let run = header.runs.values().max_by_key(|run| run.updated_at_ms);
        let data = serde_json::json!({
            "workId": work_id.0.to_string(),
            "workUid": header.work_uid,
            "runId": run.map(|run| run.run_id.0.clone()),
            "decision": "user_accepted_unverified",
            "criteria": header.acceptance_criteria,
            "criteriaHash": crate::subagent::result::sha256_json(
                &serde_json::json!(header.acceptance_criteria)
            ),
            "workspaceRevision": run.and_then(|run| {
                let workdir = run.request.workdir.clone().map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(&self.core.cwd));
                git_workspace_revision(&workdir)
            }),
            "reason": reason,
            "operator": std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .unwrap_or_else(|_| "local-user".to_string()),
            "decidedBy": "user",
            "decidedAtMs": now_ms().max(0) as u64,
            "source": "kiana.work.user_acceptance",
        });
        self.core.with_session_mut(|manager| {
            manager.append_custom_entry("kiana.work.user_acceptance", Some(data))
        })
        .map_err(|error| format!("failed to write user-acceptance audit entry: {error}"))?;
        let header = store
            .set_work_state(
                &session_id,
                work_id,
                &[WorkLifecycle::Submitted, WorkLifecycle::Rejected],
                WorkLifecycle::UserAcceptedUnverified,
            )
            .await
            .map_err(|error| error.to_string())?;
        self.core.invalidate_work_scope();
        Ok(header)
    }

    /// 验证审计条目。状态变更前写入；写入失败则整个验证失败（fail-closed）。
    fn record_work_verification_audit(
        &self,
        header: &crate::subagent::work_store::WorkHeader,
        decision: &crate::subagent::WorkAcceptanceDecision,
    ) -> Result<(), String> {
        let data = serde_json::json!({
            "workId": decision.work_id.0.to_string(),
            "workUid": header.work_uid,
            "runId": decision.run_id,
            "verdict": decision.verdict.as_str(),
            "criteria": decision.criteria,
            "criteriaHash": decision.criteria_hash,
            "workspaceRevision": decision.workspace_revision,
            "evidenceVerified": decision.evidence_verified,
            "evidenceMismatches": decision.evidence_mismatches,
            "evidenceUnverifiable": decision.evidence_unverifiable,
            "reasons": decision.reasons,
            "decidedBy": "verifier",
            "decidedAtMs": now_ms().max(0) as u64,
            "source": "kiana.work.verification",
        });
        self.core.with_session_mut(|manager| {
            manager.append_custom_entry("kiana.work.verification", Some(data))
        })
        .map_err(|error| format!("failed to write verification audit entry: {error}"))?;
        Ok(())
    }

    /// 用户关闭一个 Work；`archive=true` 再归档。
    pub async fn close_work(
        &self,
        work_id: crate::subagent::WorkId,
        archive: bool,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        use crate::subagent::work_store::WorkLifecycle;
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let session_id = self.session_id();
        let next = if archive {
            WorkLifecycle::Archived
        } else {
            WorkLifecycle::Closed
        };
        let header = store
            .set_work_state(
                &session_id,
                work_id,
                &[
                    WorkLifecycle::Open,
                    WorkLifecycle::Submitted,
                    WorkLifecycle::Accepted,
                    WorkLifecycle::UserAcceptedUnverified,
                    WorkLifecycle::NeedsManualReconciliation,
                    WorkLifecycle::Rejected,
                    WorkLifecycle::Closed,
                ],
                next,
            )
            .await
            .map_err(|error| error.to_string())?;
        self.core.invalidate_work_scope();
        Ok(header)
    }

    /// fork_copy：复制一个已结束的 Work 到本会话（新 workUid）。
    pub async fn fork_work(
        &self,
        work_id: crate::subagent::WorkId,
    ) -> Result<crate::subagent::work_store::WorkHeader, String> {
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        let header = store
            .fork_work(&self.session_id(), work_id, None)
            .await
            .map_err(|error| error.to_string())?;
        self.core.invalidate_work_scope();
        Ok(header)
    }

    /// 当前会话 Work 图的快照。
    pub async fn work_graph(
        &self,
    ) -> Result<Option<crate::subagent::WorkGraph>, crate::subagent::WorkStoreError> {
        let Some(view) = self.work_graph_view() else {
            return Ok(None);
        };
        match view.refresh().await? {
            crate::subagent::GraphRefresh::Graph(graph) => Ok(Some(graph)),
            crate::subagent::GraphRefresh::Set(_) => Ok(None),
        }
    }

    /// 落定崩溃遗留的 Work；若它是某个恢复锚点的后继，同时把锚点还回去。
    ///
    /// 后继在 `begin` 时原子占用了锚点。进程在它运行期间崩溃、`recover_work` 把它
    /// 落定为终态后，这个后继从未完成，锚点必须释放，否则宿主永远无法重试原记录。
    /// 正常完成的后继保留占用（“一个锚点只成功恢复一次”），这里只处理恢复路径。
    async fn terminalize_recovered_work(
        store: &crate::subagent::DurableWorkStore,
        parent_session_id: &str,
        record: &crate::subagent::WorkRecord,
        result: crate::subagent::WorkResult,
    ) -> Result<bool, crate::subagent::WorkStoreError> {
        use crate::subagent::work::WorkStore as _;
        use crate::subagent::work_store::WorkFinish;

        if !matches!(
            store.finish(parent_session_id, &result).await?,
            WorkFinish::Finished(_)
        ) {
            return Ok(false);
        }
        if record.resumed_from.is_some() {
            store
                .release_resume(parent_session_id, record.work_id, &record.run_id)
                .await?;
        }
        Ok(true)
    }

    /// 启动阶段的子代理工作区回收（在 `recover_work` 之后调用）。
    ///
    /// 先从 Work 账本收集仍可能被恢复引用的进程 pid，交给 sweep 当作“仍在使用”：
    /// 崩溃遗留的可恢复 Work 的 worktree / 分支是 `resume_work` 继续运行的 cwd，
    /// 不能按“死 pid”回收。
    ///
    /// `.kiana/subagents` 工作区按仓库共享，因此扫描**所有会话**的记录，并且只在
    /// 账本完整可读时回收：没有 Work 账本，或某个会话目录被另一个存活进程持有/
    /// 打不开时，keep-set 可能漏掉其它会话仍在引用的工作区，宁可整个跳过。
    pub async fn sweep_subagent_workspaces(&self) {
        let Some(store) = self.durable_work_store() else {
            // 没有账本就无法区分“别的会话仍可恢复的工作区”和垃圾。
            return;
        };
        let (records, skipped) = match store.list_all_sessions().await {
            Ok(result) => result,
            // 账本损坏时不做回收：宁可留着工作区，也不能删掉可恢复的 worktree。
            Err(_) => return,
        };
        if skipped > 0 {
            // 部分扫描不等于完整账本：被别的进程持有的会话里可能仍有可恢复 Work。
            return;
        }
        let keep_pids = Self::sweep_keep_pids(&records);
        let state_dirs = Self::sweep_state_dirs(&records);
        self.core.sweep_subagent_workspaces(&keep_pids, &state_dirs);
    }

    /// 所有已经有过后继的 `(父会话, WorkId)`。出现后继即表示该锚点不再可恢复
    /// （“一个锚点只成功恢复一次”），除非后继又把 `resumedFrom` 还了回去。
    ///
    /// WorkId 由每个父会话的账本计数器独立分配：另一个会话里同一个数字是**另一个
    /// Work**。sweep 扫描所有会话，锚点判定必须按父会话隔离，否则别的会话的终态
    /// 后继会把本会话仍可恢复的记录误判成“已恢复”，工作区随即被当垃圾删掉。
    fn anchored_work_ids(
        records: &[crate::subagent::WorkRecord],
    ) -> std::collections::HashSet<(String, crate::subagent::WorkId)> {
        records
            .iter()
            .filter_map(|record| {
                record
                    .resumed_from
                    .map(|origin| (record.parent_session_id.clone(), origin))
            })
            .collect()
    }

    /// 记录是否仍可能被 `resume_work` 接受。
    ///
    /// Running 记录可以；崩溃落定的 `interrupted` 记录可以（前提是 `resumable`、
    /// 有 `sessionFile`，且还没有后继占用锚点）。这个条件同时给 keep-set 设了上界：
    /// 第一次恢复之后锚点不再被保留，keep 集合不会随会话寿命无限增长。
    fn work_may_be_resumed(
        record: &crate::subagent::WorkRecord,
        anchored: &std::collections::HashSet<(String, crate::subagent::WorkId)>,
    ) -> bool {
        use crate::subagent::WorkTerminal;

        if !record.is_terminal() {
            return true;
        }
        record.request.resumable
            && record.session_file().is_some()
            && !anchored.contains(&(record.parent_session_id.clone(), record.work_id))
            && matches!(
                record.terminal_result().map(|result| &result.terminal),
                Some(WorkTerminal::Failed { stop_reason, .. })
                    if stop_reason.as_deref() == Some("interrupted")
            )
    }

    /// 只读取子会话 JSONL 第一行（session header）里的 cwd。
    fn session_header_cwd(path: &std::path::Path) -> Option<String> {
        use std::io::{BufRead, BufReader, Read};

        const HEADER_LIMIT_BYTES: u64 = 64 * 1024;
        let file = std::fs::File::open(path).ok()?;
        let mut first_line = String::new();
        BufReader::new(file)
            .take(HEADER_LIMIT_BYTES)
            .read_line(&mut first_line)
            .ok()?;
        kiana_session_core::parse_session_entries(&first_line)
            .first()
            .and_then(|entry| entry.as_header())
            .and_then(|header| header.cwd.clone())
    }

    /// 记录关联的子会话若在隔离工作区里，返回其 ownership（含当前 pid/state_dir）。
    fn record_workspace_ownership(
        record: &crate::subagent::WorkRecord,
    ) -> Option<crate::subagent::IsolatedWorkspace> {
        let session_file = record.session_file()?;
        let cwd = Self::session_header_cwd(std::path::Path::new(session_file))?;
        crate::subagent::isolation::adopt_workspace(std::path::Path::new(&cwd))
    }

    /// 启动 sweep 的 keep-set：工作区仍可能被运行的或可恢复的 Work 引用。
    fn sweep_keep_pids(records: &[crate::subagent::WorkRecord]) -> Vec<u32> {
        let anchored = Self::anchored_work_ids(records);
        // 锚点只在仍有未终态后继时被引用；后继已终态的原记录不会再被恢复，
        // 排除它们，keep 集合才不会随会话寿命无界增长。
        let live_anchors: std::collections::HashSet<(&str, crate::subagent::WorkId)> = records
            .iter()
            .filter(|record| !record.is_terminal())
            .filter_map(|record| {
                record
                    .resumed_from
                    .map(|origin| (record.parent_session_id.as_str(), origin))
            })
            .collect();
        let mut keep = records
            .iter()
            .filter(|record| {
                !record.is_terminal()
                    || live_anchors.contains(&(record.parent_session_id.as_str(), record.work_id))
            })
            .filter_map(|record| record.pid)
            .collect::<Vec<_>>();
        for record in records
            .iter()
            .filter(|record| Self::work_may_be_resumed(record, &anchored))
        {
            if let Some(pid) = record.pid {
                keep.push(pid);
            }
            // 失败的 resume 已把 ownership pid 刷新成另一个（可能已死的）进程；只按
            // Work 记录里的 pid 会漏掉这个工作区。按子会话 header 的 cwd 找到实际
            // ownership 记录，保留它当前的 pid。
            if let Some(pid) = Self::record_workspace_ownership(record)
                .and_then(|workspace| workspace.ownership().pid)
            {
                keep.push(pid);
            }
        }
        keep.sort_unstable();
        keep.dedup();
        keep
    }

    /// 隔离状态目录：记录里声明的自定义 `state_dir`，加上从子会话 header 推导出的
    /// ownership 目录（两者都要 sweep）。
    ///
    /// header 要等首条消息落盘才存在；`begin`/`attach_session` 之后、首条消息之前
    /// 崩溃的 Work 只能靠记录里的 `isolationStateDir` 找到它的自定义目录。
    fn sweep_state_dirs(records: &[crate::subagent::WorkRecord]) -> Vec<std::path::PathBuf> {
        records
            .iter()
            .flat_map(|record| {
                record
                    .isolation_state_dir
                    .iter()
                    .cloned()
                    .chain(
                        Self::record_workspace_ownership(record)
                            .map(|workspace| workspace.ownership().state_dir.clone()),
                    )
                    .chain(Self::default_isolation_state_dir(record))
            })
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// 隔离工作区默认落在 `<workdir>/.kiana/subagents`。ownership 记录丢失、或崩溃
    /// 发生在子会话 header 落盘前时，`record_workspace_ownership` 找不到 cwd，sweep
    /// 必须还能按记录里声明的工作目录扫到默认状态目录，否则 worktree/clone 会一直
    /// 留在仓库里。Shared 不创建任何资源，不加入扫描集。
    fn default_isolation_state_dir(
        record: &crate::subagent::WorkRecord,
    ) -> Option<std::path::PathBuf> {
        use crate::subagent::IsolationMode;

        if !matches!(
            record.request.isolation,
            Some(IsolationMode::Worktree | IsolationMode::CowClone)
        ) {
            return None;
        }
        record.request.workdir.as_deref().map(|workdir| {
            std::path::Path::new(workdir)
                .join(".kiana")
                .join("subagents")
        })
    }

    /// 启动时 sweep 本会话遗留的 Work。
    ///
    /// - 默认 `recovery=fail`：把崩溃遗留的 Running 记录落定为
    ///   `Failed { stopReason: "interrupted" }`，保留 `sessionFile` 供审计。
    /// - `recovery=resume`：不自动重放，返回 `resumable` 列表并保持 Running；
    ///   由宿主显式决定是否继续（Phase 1b 的 `resume_work`）。
    /// - pid 仍存活或进程内活任务登记表命中的记录跳过。
    pub async fn recover_work(
        &self,
    ) -> Result<Option<crate::subagent::WorkRecoveryReport>, crate::subagent::WorkStoreError> {
        use crate::subagent::work::{SystemWorkClock, WorkClock, WorkResult, WorkStore as _};
        use crate::subagent::work_store::work_is_live;

        let Some(store) = self.durable_work_store() else {
            return Ok(None);
        };
        let parent_session_id = self.session_id();
        let records = store.list_recoverable(&parent_session_id).await?;
        let now = SystemWorkClock.now_ms();
        // P3：审批事实先于 RecoveryPlan 的终态化。未决审批保留非终态；已拒绝/过期
        // 让同一个 Run 落定；已批准未执行的保持 `awaiting_approval` 可见，不自动重放。
        let approvals = crate::approval_broker::fold_approvals(&self.core.branch(), now);
        let mut report = crate::subagent::WorkRecoveryReport::default();
        for record in records {
            // 能读到账本就证明本进程持有该会话的目录租约，另一个存活进程没有在写；
            // 因此只有本进程的活登记才算“仍在运行”。用 `kill(pid, 0)` 会因 pid 复用
            // 把崩溃的 Work 永久当成活的。
            let alive = record.pid == Some(std::process::id())
                && work_is_live(&parent_session_id, record.work_id, &record.run_id);
            if alive {
                report.skipped_live.push(record.work_id);
                continue;
            }
            if let Some(view) = approvals.iter().find(|view| {
                view.record.work_id == record.work_id.0 && view.record.run_id == record.run_id.0
            }) {
                match view.status {
                    crate::approval_broker::ApprovalStatus::Pending
                    | crate::approval_broker::ApprovalStatus::ApprovedPendingExecution => {
                        if view.status
                            == crate::approval_broker::ApprovalStatus::ApprovedPendingExecution
                        {
                            let executions = crate::approval_broker::fold_executions(
                                &self.core.branch(),
                            );
                            if let Some(facts) =
                                executions.get(&view.record.approval_id)
                            {
                                let unresolved = (facts.dispatched && !facts.result_recorded)
                                    || facts.result_recorded;
                                if unresolved && !facts.outcome_unknown {
                                    // APR-02：已批准且执行阶段事实不完整。禁止自动重放：
                                    // 写 outcome_unknown，把 Work 置为需要人工对账。
                                    let recorded = self.core.record_approval_execution(
                                        &view.record.approval_id,
                                        "outcome_unknown",
                                        serde_json::json!({
                                            "reason": "process lost around approval execution",
                                            "toolCallId": view.record.tool_call_id,
                                            "dispatched": facts.dispatched,
                                            "resultRecorded": facts.result_recorded,
                                        }),
                                    );
                                    if recorded.is_ok()
                                        && store
                                            .set_work_state(
                                                &parent_session_id,
                                                record.work_id,
                                                &[
                                                    crate::subagent::work_store::WorkLifecycle::AwaitingApproval,
                                                    crate::subagent::work_store::WorkLifecycle::Running,
                                                ],
                                                crate::subagent::work_store::WorkLifecycle::NeedsManualReconciliation,
                                            )
                                            .await
                                            .is_ok()
                                    {
                                        self.core.invalidate_work_scope();
                                        report.needs_reconciliation.push(record.work_id);
                                        continue;
                                    }
                                }
                            }
                        }
                        report.awaiting_approval.push(record.work_id);
                        continue;
                    }
                    crate::approval_broker::ApprovalStatus::Denied
                    | crate::approval_broker::ApprovalStatus::Expired => {
                        // 纯派生的过期（尚无 decision 事实）先补写 expired 决定；
                        // 已有决定（拒绝或另一进程的过期）直接对账 Run 终态。
                        if view.decision.is_none()
                            && self
                                .core
                                .expire_approval(&view.record.approval_id)
                                .await
                                .is_ok()
                        {
                            report.terminalized.push(record.work_id);
                            continue;
                        }
                        let stop_reason =
                            if view.status == crate::approval_broker::ApprovalStatus::Expired {
                                "approval_expired"
                            } else {
                                "approval_denied"
                            };
                        let result = crate::subagent::WorkResult {
                            protocol: crate::subagent::WORK_PROTOCOL_VERSION,
                            work_id: record.work_id,
                            run_id: Some(record.run_id.clone()),
                            terminal: crate::subagent::WorkTerminal::Failed {
                                error: format!(
                                    "work {} run {} failed: {stop_reason}",
                                    record.work_id.0, record.run_id.0
                                ),
                                stop_reason: Some(stop_reason.to_string()),
                            },
                            usage: crate::subagent::WorkUsage::default(),
                            acceptance: None,
                            evidence: Vec::new(),
                            session_file: record.session_file().map(str::to_string),
                            isolation: None,
                            review_gate: None,
                            started_at_ms: record.created_at_ms,
                            finished_at_ms: now,
                        };
                        if store.finish(&parent_session_id, &result).await.is_ok() {
                            report.terminalized.push(record.work_id);
                        }
                        continue;
                    }
                }
            }
            match record.request.recovery {
                crate::subagent::WorkRecovery::Fail => {
                    let result = WorkResult::interrupted(
                        &record.request,
                        "work interrupted: process lost",
                        record.session_file().map(str::to_string),
                        record.created_at_ms,
                        now,
                    );
                    if Self::terminalize_recovered_work(&store, &parent_session_id, &record, result)
                        .await?
                    {
                        report.terminalized.push(record.work_id);
                    }
                }
                crate::subagent::WorkRecovery::Resume => {
                    // Phase 1b 的显式恢复要求 `sessionFile` 存在。崩溃发生在
                    // `attach_session` 之前的记录没有 transcript，永远无法 resume；
                    // 留在账本里只会让宿主反复拿到不可执行的 id，按中断落定。
                    if record.request.resumable && record.session_file().is_some() {
                        report.resumable.push(record.work_id);
                    } else {
                        let result = WorkResult::interrupted(
                            &record.request,
                            "work interrupted: process lost and no resumable session file",
                            record.session_file().map(str::to_string),
                            record.created_at_ms,
                            now,
                        );
                        if Self::terminalize_recovered_work(
                            &store,
                            &parent_session_id,
                            &record,
                            result,
                        )
                        .await?
                        {
                            report.terminalized.push(record.work_id);
                        }
                    }
                }
            }
        }
        // 修补“finish 已提交、release_resume 尚未提交”之间崩溃留下的后继。释放放在
        // 落定 Running 记录之后：本轮刚被落定的 tip 也要能在同一轮里逐层归还整条
        // 死链，而不是等下一次启动。每一轮重新读取账本，直到没有记录可再释放。
        // `release_resume` 还会在事务内复查该记录是否仍被后继占用，并发 `begin`
        // 无法从两轮之间插入新的占用。
        //
        // 只有 `Success` 与“仍可恢复的 interrupted tip”保留锚点（见
        // `record_keeps_resume_anchor`）：前者是“一个锚点只成功恢复一次”，后者保证
        // 同一 lineage 只有一个可恢复记录。其余终态都必须归还，否则原记录永久不可
        // 重试。
        loop {
            let all_records = store.list_for_session(&parent_session_id).await?;
            let mut released_any = false;
            for record in &all_records {
                if !record.is_terminal()
                    || record.resumed_from.is_none()
                    || record_keeps_resume_anchor(record)
                {
                    continue;
                }
                if store
                    .release_resume(&parent_session_id, record.work_id, &record.run_id)
                    .await?
                {
                    released_any = true;
                }
            }
            if !released_any {
                break;
            }
        }
        // 后台 Work 的两条账在这里对齐：Work 记录是权威状态，task 记录只是本次
        // attempt 的输出/通知载体。对账必须在 background sweep 之前，否则 sweep 会
        // 把“Work 已成功、task 记录尚未 finish”的崩溃窗口误报成 interrupted。
        self.reconcile_background_work(&store, &parent_session_id)
            .await;
        Ok(Some(report))
    }

    /// 启动恢复的后台对账：把 Work 账本的权威终态写回对应的后台 attempt。
    ///
    /// 正常路径在 Work terminal 提交之后才调用 `finish_task`；进程在两次提交之间
    /// 崩溃时 task 记录会停在 Running，而 Work 记录已经是终态。这里按 Work 结果补齐
    /// （`finish_task` 幂等，task 已终态时是 no-op）。
    ///
    /// 仍在运行的记录（本进程活登记命中）不碰。`recovery=resume` 留下的可恢复
    /// Running 记录没有执行者：本次 attempt 以 `process_lost` 关闭，宿主之后仍可用
    /// `resume_work` 开一个新的前台 Work。
    async fn reconcile_background_work(
        &self,
        store: &crate::subagent::DurableWorkStore,
        parent_session_id: &str,
    ) {
        use crate::subagent::work::WorkStore as _;

        let Some(manager) = self.background_task_manager() else {
            return;
        };
        let records = match store.list_for_session(parent_session_id).await {
            Ok(records) => records,
            Err(error) => {
                self.record_continuity_diagnostic(format!(
                    "work background reconciliation failed: {error}"
                ));
                return;
            }
        };
        for record in records {
            let Some(task_id) = record.background_task_id.as_deref() else {
                continue;
            };
            let alive = record.pid == Some(std::process::id())
                && crate::subagent::work_store::work_is_live(
                    parent_session_id,
                    record.work_id,
                    &record.run_id,
                );
            if alive {
                continue;
            }
            let outcome = match record.terminal_result() {
                Some(result) => Self::background_task_outcome(result),
                None => Self::background_attempt_interrupted(),
            };
            if let Err(error) = manager.finish_task(task_id, outcome).await {
                self.record_continuity_diagnostic(format!(
                    "background task `{task_id}` reconciliation failed: {error}"
                ));
            }
        }

        // 反向对账：journal 已有 workBacked attempt，但 Work 账本没有对应的
        // `backgroundTaskId`（崩溃发生在 journal Running 之后、begin/attach 之前）。
        // 只处理 Running 且已无执行者的记录。
        let attempts = match manager.list(parent_session_id).await {
            Ok(records) => records,
            Err(error) => {
                self.record_continuity_diagnostic(format!(
                    "background attempt reconciliation failed: {error}"
                ));
                return;
            }
        };
        for attempt in attempts {
            if attempt.is_terminal() || !attempt.work_backed {
                continue;
            }
            if crate::background::record_is_live(&attempt) {
                continue;
            }
            // 旧记录没有 workId 字段：从 `work:<id>` 的 turn id 兜底解析；runId
            // 缺失时按 workId 配对（升级前写入的 attempt 只能这样恢复）。
            let parsed_work_id = attempt
                .work_id
                .or_else(|| attempt.parent_turn_id.strip_prefix("work:")?.parse().ok());
            let Some(work_id) = parsed_work_id else {
                continue;
            };
            let run_id = attempt.run_id.as_deref();
            let work = match store
                .load(parent_session_id, crate::subagent::WorkId(work_id))
                .await
            {
                Ok(work) => work,
                Err(error) => {
                    self.record_continuity_diagnostic(format!(
                        "background attempt `{}` reconciliation failed: {error}",
                        attempt.task_id
                    ));
                    continue;
                }
            };
            let outcome = match work {
                Some(work) if run_id.is_none_or(|run_id| work.run_id.0 == run_id) => {
                    if work.background_task_id.as_deref() == Some(attempt.task_id.as_str()) {
                        // 已由 Work→task 方向处理。
                        continue;
                    }
                    match work.terminal_result() {
                        Some(result) => Self::background_task_outcome(result),
                        None => {
                            let alive = work.pid == Some(std::process::id())
                                && crate::subagent::work_store::work_is_live(
                                    parent_session_id,
                                    work.work_id,
                                    &work.run_id,
                                );
                            if alive {
                                continue;
                            }
                            Self::background_attempt_interrupted()
                        }
                    }
                }
                // Work 从未 begin，或该 id 已被另一个 run 占用：这个 attempt 不会
                // 再有权威终态。Queued 与会话重开后仍无 Work 的记录标记
                // `never_started`，与执行中丢失区分，避免宿主误以为有副作用发生。
                _ if attempt.status == crate::background::BackgroundTaskStatus::Queued => {
                    Self::background_attempt_never_started()
                }
                _ => Self::background_attempt_interrupted(),
            };
            if let Err(error) = manager.finish_task(&attempt.task_id, outcome).await {
                self.record_continuity_diagnostic(format!(
                    "background attempt `{}` reconciliation failed: {error}",
                    attempt.task_id
                ));
            }
        }
    }

    /// 取消后台任务。
    pub async fn cancel_background_task(
        &self,
        task_id: &str,
    ) -> Result<bool, crate::background::BackgroundTaskError> {
        match self.background_task_manager() {
            Some(manager) => manager.cancel(task_id).await,
            None => Err(crate::background::BackgroundTaskError::TaskNotFound(
                task_id.to_string(),
            )),
        }
    }

    // -- 生命周期 -----------------------------------------------------------

    /// `abort()` 的同步前缀（设置取消标志、中止 agent，不等 idle）。
    pub fn request_abort(&self) {
        self.core.request_abort();
    }

    /// `abort()`。
    pub async fn abort(&self) {
        self.core.abort().await;
    }

    /// `waitForIdle()`。
    pub async fn wait_for_idle(&self) {
        self.core.wait_for_idle().await;
    }

    // -- 模型管理 -----------------------------------------------------------

    /// `setModel(model, options?)`。
    pub async fn set_model(
        &self,
        model: Model,
        options: ModelMutationOptions,
    ) -> Result<(), AgentSessionError> {
        self.core.set_model_impl(model, None, options).await
    }

    /// Switch the session's model and thinking effort together. With `persist`, save the model and
    /// its effective effort as defaults in the same settings update.
    pub async fn set_model_with_thinking(
        &self,
        model: Model,
        thinking: ModelThinkingLevel,
        options: ModelMutationOptions,
    ) -> Result<(), AgentSessionError> {
        self.core
            .set_model_impl(model, Some(thinking), options)
            .await
    }

    /// `cycleModel(direction?, options?)`：在 scoped 模型（`--models`，需过滤出当前可用
    /// 的）或全部可用模型中循环切换。切换动作与 `set_model_impl` 一致（写 `model_change`
    /// 条目、可选持久化默认值、按目标模型解析 thinking level、发 `model_select` 事件）；
    /// 候选不足两个时返回 `None` 表示没有切换。
    pub async fn cycle_model(
        &self,
        direction: &str,
        options: ModelMutationOptions,
    ) -> Result<Option<ModelCycleResult>, AgentSessionError> {
        let scoped = lock(&self.core.scoped_models).clone();
        if !scoped.is_empty() {
            let available: HashSet<(String, String)> = self
                .core
                .model_runtime
                .get_available_snapshot()
                .into_iter()
                .map(|model| (model.provider.clone(), model.id.clone()))
                .collect();
            let scoped: Vec<ScopedModel> = scoped
                .into_iter()
                .filter(|entry| {
                    available.contains(&(entry.model.provider.clone(), entry.model.id.clone()))
                })
                .collect();
            if scoped.len() <= 1 {
                return Ok(None);
            }
            let current = self.core.current_model();
            let mut index = scoped
                .iter()
                .position(|entry| models_equal(Some(&entry.model), current.as_ref()))
                .unwrap_or(0);
            let len = scoped.len();
            index = if direction == "forward" {
                (index + 1) % len
            } else {
                (index + len - 1) % len
            };
            let next = scoped[index].clone();
            let thinking = self
                .core
                .thinking_level_for_model_switch(Some(&next.model), next.thinking_level);
            self.core.agent.set_model(next.model.clone());
            // 模型路由的编辑工具随模型切换（见 set_model_impl）。
            self.core.rebuild_builtin_tool_definitions();
            self.core
                .with_session_mut(|manager| {
                    manager.append_model_change(&next.model.provider, &next.model.id)
                })
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
            if options.persist.unwrap_or(false) {
                self.core.settings_manager.set_default_model_and_provider(
                    next.model.provider.clone(),
                    next.model.id.clone(),
                );
                self.core
                    .add_persisted_default_to_non_empty_scope(&next.model);
            }
            self.core
                .set_thinking_level_impl(thinking, ModelMutationOptions::default())?;
            self.core
                .emit_model_select(next.model.clone(), current, ModelSelectSource::Cycle)
                .await;
            return Ok(Some(ModelCycleResult {
                model: next.model,
                thinking_level: self.core.agent.thinking_level(),
                is_scoped: true,
            }));
        }
        let available = self.core.model_runtime.get_available_snapshot();
        if available.len() <= 1 {
            return Ok(None);
        }
        let current = self.core.current_model();
        let mut index = available
            .iter()
            .position(|model| models_equal(Some(model), current.as_ref()))
            .unwrap_or(0);
        let len = available.len();
        index = if direction == "forward" {
            (index + 1) % len
        } else {
            (index + len - 1) % len
        };
        let next = available[index].clone();
        let thinking = self.core.thinking_level_for_model_switch(Some(&next), None);
        self.core.agent.set_model(next.clone());
        self.core
            .with_session_mut(|manager| manager.append_model_change(&next.provider, &next.id))
            .map_err(|error| AgentSessionError::other(error.to_string()))?;
        if options.persist.unwrap_or(false) {
            self.core
                .settings_manager
                .set_default_model_and_provider(next.provider.clone(), next.id.clone());
            self.core.add_persisted_default_to_non_empty_scope(&next);
        }
        self.core
            .set_thinking_level_impl(thinking, ModelMutationOptions::default())?;
        self.core
            .emit_model_select(next.clone(), current, ModelSelectSource::Cycle)
            .await;
        Ok(Some(ModelCycleResult {
            model: next,
            thinking_level: self.core.agent.thinking_level(),
            is_scoped: false,
        }))
    }

    // -- thinking 管理 ------------------------------------------------------

    /// `setThinkingLevel(level, options?)`。
    pub fn set_thinking_level(&self, level: ModelThinkingLevel, options: ModelMutationOptions) {
        // TS 的同步方法在写会话文件失败时抛异常；Rust 这个公开签名返回 ()（跨 crate 调用方
        // 依赖它），因此持久化错误在这里不可见（见交付报告 deviations）。
        let _ = self.core.set_thinking_level_impl(level, options);
    }

    /// `cycleThinkingLevel(options?)`。
    pub fn cycle_thinking_level(
        &self,
        options: ModelMutationOptions,
    ) -> Option<ModelThinkingLevel> {
        if !self.core.supports_thinking() {
            return None;
        }
        let levels = self.core.available_thinking_levels();
        if levels.is_empty() {
            return None;
        }
        let current = self.core.agent.thinking_level();
        let index = levels
            .iter()
            .position(|level| *level == current)
            .map(|index| (index + 1) % levels.len())
            .unwrap_or(0);
        let next = levels[index];
        let _ = self.core.set_thinking_level_impl(next, options);
        Some(next)
    }

    /// `getAvailableThinkingLevels()`。
    pub fn get_available_thinking_levels(&self) -> Vec<ModelThinkingLevel> {
        self.core.available_thinking_levels()
    }

    /// `supportsThinking()`。
    pub fn supports_thinking(&self) -> bool {
        self.core.supports_thinking()
    }

    // -- 队列模式 -----------------------------------------------------------

    /// `setSteeringMode(mode)`。
    pub fn set_steering_mode(&self, mode: QueueMode) {
        self.core.agent.set_steering_mode(mode);
        self.core
            .settings_manager
            .set_steering_mode(steering_mode_from_queue(mode));
    }

    /// `setFollowUpMode(mode)`。
    pub fn set_follow_up_mode(&self, mode: QueueMode) {
        self.core.agent.set_follow_up_mode(mode);
        self.core
            .settings_manager
            .set_follow_up_mode(steering_mode_from_queue(mode));
    }

    // -- 压缩 ---------------------------------------------------------------

    /// 测试接缝：跑一次压缩检查（TS 测试直接访问私有 `_checkCompaction`）。
    #[doc(hidden)]
    pub async fn check_compaction_for_test(&self, assistant: &AssistantMessage) -> bool {
        self.core
            .check_compaction(assistant, true)
            .await
            .unwrap_or(false)
    }

    /// 测试接缝：触发一次自动压缩（TS 测试直接访问私有 `_runAutoCompaction`）。
    #[doc(hidden)]
    pub async fn run_auto_compaction(&self, reason: CompactionReason, will_retry: bool) -> bool {
        self.core.run_auto_compaction(reason, will_retry).await
    }

    /// `compact(customInstructions?)`。
    ///
    /// 成功后按默认收敛配置（2.5s settle、90s timeout）等待 token 下降并稳定，发出
    /// [`AgentSessionEvent::Condensation`]；失败/取消也发出 `phase: failed` 的观测事件。
    pub async fn compact(
        &self,
        custom_instructions: Option<String>,
    ) -> Result<CompactionResult, AgentSessionError> {
        self.core.compact(custom_instructions, None).await
    }

    /// 与 [`Self::compact`] 相同，但允许调用方覆盖收敛观测参数。
    ///
    /// 测试和交互式命令可以传更短的 settle/timeout；传 `None` 等价于默认配置。
    pub async fn compact_with_condensation_options(
        &self,
        custom_instructions: Option<String>,
        condensation: Option<CondensationConfig>,
    ) -> Result<CompactionResult, AgentSessionError> {
        self.core.compact(custom_instructions, condensation).await
    }

    /// 当前会话（压缩后的 projection）的 token 估算。
    ///
    /// 与手动压缩基线使用同一个估算器；`CondensationEvent.before_tokens/after_tokens`
    /// 就是压缩前后两次调用本方法的值。
    pub fn context_tokens(&self) -> u64 {
        self.core.estimate_messages_tokens()
    }

    /// 最近一次手动压缩的收敛观测（没有手动压缩时为 `None`）。
    pub fn last_condensation(&self) -> Option<CondensationEvent> {
        lock(&self.core.last_condensation).clone()
    }

    /// 用当前上下文与模型构建下一次请求的上下文报告。
    ///
    /// stand-in prompt 模拟用户的下一条输入；报告按 tool/prompt/turn-context/segment
    /// 分类统计 token 与预览。没有选中模型时返回
    /// [`AgentSessionError::NoModelSelected`]。
    pub fn context_report(
        &self,
        options: ContextReportOptions,
    ) -> Result<ContextReport, AgentSessionError> {
        let model = self
            .core
            .current_model()
            .ok_or(AgentSessionError::NoModelSelected)?;
        let context = AgentContext {
            messages: self.core.projection().messages,
            tools: Some(self.core.agent.tools()),
        };
        // 用 agent 的真实 `convert_to_llm`：会话会把 compactionSummary /
        // bashExecution 等自定义消息投影成 user 文本，缺省投影会漏算它们。
        let convert = self.core.agent.convert_to_llm();
        Ok(build_context_report_with(
            &context,
            &model,
            &options,
            |message| convert(vec![message.clone()]).into_iter().next(),
        ))
    }

    /// 捕获一次只读 Context Shadow（Phase 4）。
    ///
    /// 复用 [`Self::context_report`]；不修改消息、工具或压缩状态。Enforce 未实现：
    /// 影子只是预览，`ContextShadow::is_enforced()` 恒为 `false`。
    pub fn context_shadow(
        &self,
        options: ContextReportOptions,
    ) -> Result<crate::context_shadow::ContextShadow, AgentSessionError> {
        self.context_report(options)
            .map(crate::context_shadow::ContextShadow::capture)
    }

    /// `abortCompaction()`。
    pub fn abort_compaction(&self) {
        self.core.abort_compaction();
    }

    /// `abortBranchSummary()`。
    pub fn abort_branch_summary(&self) {
        self.core.abort_branch_summary();
    }

    /// `setAutoCompactionEnabled(enabled)`。
    pub fn set_auto_compaction_enabled(&self, enabled: bool) {
        let _ = self.core.settings_manager.set_compaction_enabled(enabled);
    }

    /// `get autoCompactionEnabled()`。
    pub fn auto_compaction_enabled(&self) -> bool {
        self.core.settings_manager.get_compaction_enabled()
    }

    // -- 扩展绑定 -----------------------------------------------------------

    /// 执行 `SessionStart` hooks（best-effort）。`additionalContext` 暂存到下一次
    /// provider 请求的 hidden context；其他输出经 `hook_notification` 呈现。
    #[doc(hidden)]
    pub async fn run_session_start_hook(&self, source: &str) {
        self.core.run_session_start_hook(source).await;
    }

    /// 执行 `SessionEnd` hooks（best-effort，忽略决策）。
    #[doc(hidden)]
    pub async fn run_session_end_hook(&self, reason: &str) {
        self.core.run_session_end_hook(reason).await;
    }

    /// 最近的 hook 审计记录（有界环形缓冲，最旧的在前）。
    pub fn hook_audit_records(&self) -> Vec<HookAuditRecord> {
        self.core.hook_audit_records()
    }

    /// `bindExtensions(bindings)`。
    pub async fn bind_extensions(&self, bindings: ExtensionBindings) {
        if let Some(ui) = bindings.ui_context {
            *lock(&self.core.extension_ui_context) = Some(ui);
        }
        if let Some(mode) = bindings.mode {
            *lock(&self.core.extension_mode) = mode;
        }
        if let Some(actions) = bindings.command_context_actions {
            *lock(&self.core.extension_command_context_actions) = Some(actions);
        }
        if let Some(handler) = bindings.abort_handler {
            *lock(&self.core.extension_abort_handler) = Some(handler);
        }
        if let Some(handler) = bindings.shutdown_handler {
            *lock(&self.core.extension_shutdown_handler) = Some(handler);
        }
        if let Some(listener) = bindings.on_error {
            *lock(&self.core.extension_error_listener) = Some(listener);
        }
        if let Some(runner) = self.core.runner() {
            self.apply_extension_bindings(&runner);
            let _ = runner
                .emit(ExtensionEvent::Session(SessionEvent::Start(
                    self.core.session_start_event.clone(),
                )))
                .await;
            runner.report_unhandled_mcp_servers();
        }
        let hook_source = match self.core.session_start_event.reason {
            kiana_ext_api::events::SessionStartReason::Startup => "startup",
            kiana_ext_api::events::SessionStartReason::Reload => "reload",
            kiana_ext_api::events::SessionStartReason::New => "new",
            kiana_ext_api::events::SessionStartReason::Resume => "resume",
            kiana_ext_api::events::SessionStartReason::Fork => "fork",
        };
        self.core.run_session_start_hook(hook_source).await;
        let reason = match self.core.session_start_event.reason {
            kiana_ext_api::events::SessionStartReason::Reload => ResourcesDiscoverReason::Reload,
            _ => ResourcesDiscoverReason::Startup,
        };
        self.extend_resources_from_extensions(reason).await;
    }

    async fn extend_resources_from_extensions(&self, reason: ResourcesDiscoverReason) {
        let Some(runner) = self.core.runner() else {
            return;
        };
        if !runner.has_handlers("resources_discover") {
            return;
        }
        let paths = match runner.emit_resources_discover(&self.core.cwd, reason).await {
            Ok(paths) => paths,
            Err(_) => return,
        };
        if paths.skill_paths.is_empty()
            && paths.prompt_paths.is_empty()
            && paths.theme_paths.is_empty()
        {
            return;
        }
        let extension_paths = ResourceExtensionPaths {
            skill_paths: build_extension_resource_paths(&paths.skill_paths),
            prompt_paths: build_extension_resource_paths(&paths.prompt_paths),
            theme_paths: build_extension_resource_paths(&paths.theme_paths),
        };
        if self.loader().extend_resources(extension_paths).is_ok() {
            self.refresh_command_sources();
            let names = self.core.get_active_tool_names();
            let _ = self.core.rebuild_system_prompt(&names);
        }
    }

    /// `reload(options?)`：重建扩展运行时。阶段：向旧 runner 发 `session_shutdown` 并
    /// 失效 → 记录默认工具集（重载前后对比用于补激活）→ 重载设置与 API provider 注册
    /// 表、重载资源加载器 → 以「旧激活工具 + 新增默认工具 + 旧 flag 值」重建运行时 →
    /// 有绑定时回调 `before_session_start` 并重发 `session_start`（reason = reload）与
    /// `resources_discover`。
    pub async fn reload(
        &self,
        before_session_start: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Result<(), AgentSessionError> {
        let Some(old_runner) = self.core.runner() else {
            return Ok(());
        };
        let previous_flag_values = old_runner.get_flag_values();
        kiana_extensions::runner::emit_session_shutdown_event(
            &old_runner,
            kiana_ext_api::events::SessionShutdownEvent {
                event_type: kiana_ext_api::events::SessionShutdownEventType::SessionShutdown,
                reason: kiana_ext_api::events::SessionShutdownReason::Reload,
                target_session_file: None,
            },
        )
        .await;
        old_runner.invalidate(None);
        let uses_default = self.core.uses_default_tools;
        let modifiers = self.core.default_tool_modifiers.clone();
        let get_default_tools = |core: &Core| -> Vec<String> {
            if uses_default {
                let base = core
                    .settings_manager
                    .get_default_tools()
                    .unwrap_or_else(|| {
                        kiana_config::settings::tools::DEFAULT_TOOL_NAMES
                            .iter()
                            .map(|name| name.to_string())
                            .collect()
                    });
                kiana_config::settings::tools::apply_tool_modifiers(&base, &modifiers)
            } else {
                Vec::new()
            }
        };
        let previous_default_tools: HashSet<String> =
            get_default_tools(&self.core).into_iter().collect();
        self.core.settings_manager.reload().await;
        self.core.sync_queue_modes_from_settings();
        kiana_ai::compat::reset_api_providers();
        let _ = self.loader().reload(None).await;
        let added_default_tools: Vec<String> = get_default_tools(&self.core)
            .into_iter()
            .filter(|name| !previous_default_tools.contains(name))
            .collect();
        {
            let active = self.core.get_active_tool_names();
            let mut pending = lock(&self.core.pending_tool_names);
            for name in active {
                pending.insert(name);
            }
        }
        self.refresh_command_sources();
        let mut active = self.core.get_active_tool_names();
        active.extend(added_default_tools);
        self.build_runtime(Some(active), Some(previous_flag_values), true);
        let has_bindings = lock(&self.core.extension_ui_context).is_some()
            || lock(&self.core.extension_command_context_actions).is_some()
            || lock(&self.core.extension_shutdown_handler).is_some()
            || lock(&self.core.extension_error_listener).is_some();
        if has_bindings {
            if let Some(callback) = before_session_start {
                callback();
            }
            if let Some(runner) = self.core.runner() {
                let _ = runner
                    .emit(ExtensionEvent::Session(SessionEvent::Start(
                        SessionStartEvent {
                            event_type: kiana_ext_api::events::SessionStartEventType::SessionStart,
                            reason: kiana_ext_api::events::SessionStartReason::Reload,
                            previous_session_file: None,
                        },
                    )))
                    .await;
                runner.report_unhandled_mcp_servers();
            }
            self.extend_resources_from_extensions(ResourcesDiscoverReason::Reload)
                .await;
        }
        Ok(())
    }

    // -- 自动重试 -----------------------------------------------------------

    /// `abortRetry()`。
    pub fn abort_retry(&self) {
        self.core.abort_retry();
    }

    /// `get isRetrying()`。
    pub fn is_retrying(&self) -> bool {
        self.core.is_retrying()
    }

    /// `get autoRetryEnabled()`。
    pub fn auto_retry_enabled(&self) -> bool {
        self.core.settings_manager.get_retry_enabled()
    }

    /// `setAutoRetryEnabled(enabled)`。
    pub fn set_auto_retry_enabled(&self, enabled: bool) {
        let _ = self.core.settings_manager.set_retry_enabled(enabled);
    }

    // -- permissions --------------------------------------------------------

    /// settings/env 是否显式关闭了权限检查。
    ///
    /// 为真时 CLI 的 `--allow`/`--deny`/`--add-dir` 不应创建权限引擎；
    /// 只有 `--permission-mode` 能重新启用。
    pub fn permissions_disabled(&self) -> bool {
        self.core.permissions_disabled
    }

    /// 设置是否把“没有交互式 UI 时的 `Ask`”按 `Allow once` 处理（CLI `--yes` / `-y`）。
    ///
    /// 只影响 `Ask` 的无 UI 回退路径：`Deny` 决策（规则、灾难性命令、只读模式）永远
    /// 优先，`--yes` 不放宽它们。自动批准会照常发出 `permission_requested` 与
    /// `permission_decided`（`decision: "allow-once"`），audit 通道与人工批准一致。
    pub fn set_auto_approve_ask(&self, enabled: bool) {
        self.core.auto_approve_ask.store(enabled, Ordering::SeqCst);
    }

    /// 运行期切换权限模式。
    ///
    /// 模式在下一个工具调用立即生效；切换会清空本会话的「总是允许」记录。引擎尚未启用
    /// 时（settings/env 都没有配置）会创建一个默认策略的引擎。
    pub fn set_permission_mode(&self, mode: PermissionMode) {
        self.core.set_permission_mode(mode);
    }

    /// 替换全部权限规则。
    pub fn set_permission_rules(&self, rules: Vec<PermissionRule>) {
        self.core.set_permission_rules(rules);
    }

    /// 追加权限规则（保留 settings/env 已有的规则）。
    pub fn add_permission_rules(&self, rules: impl IntoIterator<Item = PermissionRule>) {
        self.core.add_permission_rules(rules);
    }

    /// 追加一个可写工作区根（CLI `--add-dir`）。
    pub fn add_permission_directory(&self, path: impl Into<PathBuf>) {
        self.core.add_permission_directory(path);
    }

    /// 批量追加可写工作区根；只重建一次工具定义。
    pub fn add_permission_directories(&self, paths: impl IntoIterator<Item = PathBuf>) {
        self.core.add_permission_directories(paths);
    }

    /// Settings and CLI sources retained from the active session configuration.
    pub fn workspace_directory_sources(&self) -> Vec<(ConfigLayerSource, PathBuf)> {
        let cwd = Path::new(&self.core.cwd);
        let mut sources = Vec::new();
        {
            let layers = lock(&self.core.workspace_config_layers);
            for layer in layers.layers() {
                if let Some(permissions) = layer.value.get("permissions") {
                    sources
                        .extend(workspace_paths(cwd, permissions).map(|path| (layer.source, path)));
                }
            }
        }
        sources.extend(
            lock(&self.core.additional_writable_roots)
                .iter()
                .map(|path| {
                    (
                        ConfigLayerSource::CliFlag,
                        kiana_permissions::resolve_permission_path(cwd, &path.to_string_lossy()),
                    )
                }),
        );
        sources
    }

    /// Validate that the proposed layer edit changes the effective settings grant for this root.
    pub fn validate_workspace_directory_edit(
        &self,
        source: ConfigLayerSource,
        root: &Path,
        permissions: &JsonValue,
        add: bool,
    ) -> Result<(), String> {
        if self.permission_mode().is_none() {
            return Err("Permission checks are disabled. Change the mode first.".to_string());
        }
        if !matches!(
            source,
            ConfigLayerSource::User | ConfigLayerSource::Project | ConfigLayerSource::Local
        ) || (source != ConfigLayerSource::User
            && !self.core.settings_manager.is_project_trusted())
        {
            return Err("This settings source is read-only.".to_string());
        }
        let cwd = Path::new(&self.core.cwd);
        let engine_roots = self
            .permission_policy()
            .map(|policy| policy.workspace_roots)
            .unwrap_or_default();
        let canonical = std::fs::canonicalize(root).ok();
        let same_root = |path: &Path| {
            path == root
                || canonical.as_ref().is_some_and(|target| {
                    std::fs::canonicalize(path).is_ok_and(|path| &path == target)
                })
        };
        if engine_roots.first().is_some_and(|cwd| same_root(cwd)) {
            return Err("The working directory cannot be removed.".to_string());
        }
        let sources = self.workspace_directory_sources();
        if sources
            .iter()
            .any(|(candidate, path)| *candidate != source && same_root(path))
        {
            return Err(
                "This directory is granted by another settings source or the CLI.".to_string(),
            );
        }
        let layers = lock(&self.core.workspace_config_layers);
        let other_roots = |permissions: &JsonValue| -> std::collections::BTreeSet<PathBuf> {
            workspace_paths(cwd, permissions)
                .filter(|path| !same_root(path))
                .collect()
        };
        let previous = layers
            .layers()
            .iter()
            .find(|layer| layer.source == source)
            .and_then(|layer| layer.value.get("permissions"))
            .map(other_roots)
            .unwrap_or_default();
        if previous != other_roots(permissions) {
            return Err(
                "Workspace settings changed outside this session. Restart to load them."
                    .to_string(),
            );
        }
        let changed = Self::workspace_layers_with_edit(&layers, source, permissions);
        let effective = changed.resolve();
        let remains = effective
            .value()
            .get("permissions")
            .is_some_and(|permissions| {
                workspace_paths(cwd, permissions).any(|path| same_root(&path))
            });
        if remains != add {
            return Err(
                "A higher-priority settings layer prevents this workspace change.".to_string(),
            );
        }
        if add && engine_roots.iter().any(|path| same_root(path)) {
            return Err("This directory is already in the workspace.".to_string());
        }
        Ok(())
    }

    fn workspace_layers_with_edit(
        layers: &ConfigLayers,
        source: ConfigLayerSource,
        permissions: &JsonValue,
    ) -> ConfigLayers {
        let mut edited = ConfigLayers::new();
        for layer in layers
            .layers()
            .iter()
            .filter(|layer| layer.source != source)
        {
            edited.push(layer.clone());
        }
        edited.push(ConfigLayer::new(
            source,
            sanitize_config_layer_value(serde_json::json!({"permissions": permissions})),
        ));
        edited
    }

    /// Apply a persisted workspace grant to the engine and rebuild sandboxed tools.
    pub fn apply_workspace_directory_edit(
        &self,
        source: ConfigLayerSource,
        root: &Path,
        permissions: &JsonValue,
        add: bool,
    ) {
        let _workspace_edit = lock(&self.core.workspace_edit_lock);
        let cwd = Path::new(&self.core.cwd);
        let previous_roots = {
            let mut layers = lock(&self.core.workspace_config_layers);
            let roots = layers
                .layers()
                .iter()
                .find(|layer| layer.source == source)
                .and_then(|layer| layer.value.get("permissions"))
                .map(|permissions| workspace_paths(cwd, permissions).collect::<Vec<_>>())
                .unwrap_or_default();
            *layers = Self::workspace_layers_with_edit(&layers, source, permissions);
            roots
        };
        let engine = lock(&self.core.permissions).clone();
        if let Some(engine) = engine {
            if add {
                if !engine
                    .policy()
                    .workspace_roots
                    .iter()
                    .any(|existing| existing == root)
                {
                    engine.add_workspace_root(root);
                }
            } else {
                // The source snapshot is updated only after persistence. Recheck every
                // independent source here, including runtime roots added during the write.
                let retained = self.workspace_directory_sources();
                let revoked: Vec<_> = previous_roots
                    .into_iter()
                    .filter(|path| !retained.iter().any(|(_, active)| active == path))
                    .collect();
                if !revoked.is_empty() {
                    engine.remove_workspace_roots(&revoked);
                }
            }
            self.core.refresh_execution_policy_and_tools();
        }
    }

    /// 当前权限模式；权限引擎未启用时返回 `None`。
    pub fn permission_mode(&self) -> Option<PermissionMode> {
        lock(&self.core.permissions)
            .as_ref()
            .map(|engine| engine.mode())
    }

    /// 当前有效权限策略的克隆；权限引擎未启用时返回 `None`。
    ///
    /// 返回的是引擎合并后的结果（settings 分层、CLI flags、managed policy 都已应用），
    /// 供 `/permissions` 面板与 headless 文本输出组装只读快照；不要在 UI 里自行读取
    /// settings 文件重做合并。
    pub fn permission_policy(&self) -> Option<PermissionPolicy> {
        lock(&self.core.permissions)
            .as_ref()
            .map(|engine| engine.policy())
    }

    /// managed policy 是否禁用了 `bypass` 模式；权限引擎未启用时为 `false`。
    pub fn bypass_permissions_disabled(&self) -> bool {
        lock(&self.core.permissions)
            .as_ref()
            .is_some_and(|engine| engine.bypass_permissions_disabled())
    }

    /// 本会话「总是允许」记录数；权限引擎未启用时为 0。
    pub fn permission_session_allow_count(&self) -> usize {
        lock(&self.core.permissions)
            .as_ref()
            .map(|engine| engine.session_allow_count())
            .unwrap_or(0)
    }

    /// 按会话列出后台任务记录（运行中与终态都包含，按 `created_at_ms` 升序）。
    ///
    /// manager 未启用（continuity 关闭）时返回空列表；调用方若需要区分“未启用”与
    /// “没有任务”，先用 [`Self::background_task_manager`] 判断。
    pub async fn list_background_tasks(
        &self,
    ) -> Result<Vec<crate::background::BackgroundTaskRecord>, crate::background::BackgroundTaskError>
    {
        match self.background_task_manager() {
            Some(manager) => manager.list(self.session_id().as_str()).await,
            None => Ok(Vec::new()),
        }
    }

    // -- memory -------------------------------------------------------------

    /// 第 10 周：持久记忆是否启用。
    pub fn memory_enabled(&self) -> bool {
        self.core.memory.is_some()
    }

    /// 当前 load-time 记忆索引（诊断/测试；不含 topic 正文）。
    pub fn memory_prompt_index(&self) -> Option<String> {
        self.core
            .memory
            .as_ref()
            .and_then(|memory| memory.system_prompt_index())
    }

    /// 配置层合并后的整体指纹（`sha256:<hex>`）；可用于会话/缓存版本判断。
    pub fn settings_config_fingerprint(&self) -> String {
        self.core.config_fingerprint().to_string()
    }

    /// 某个 key path 的胜出来源（例如 `permissions.mode`）；容器 key 返回其后代里
    /// 优先级最高的来源。
    pub fn settings_config_origin(&self, key_path: &str) -> Option<ConfigLayerSource> {
        self.core.config_origin(key_path)
    }

    /// 配置层加载/严格诊断（文件、行列、key path）。
    pub fn settings_config_diagnostics(&self) -> Vec<String> {
        self.core.config_diagnostics().to_vec()
    }

    // -- bash ---------------------------------------------------------------

    /// `executeBash(command, onChunk?, options?)`。
    ///
    /// 与模型发起的 `bash` 工具一样经过权限引擎与 `KIANA_SANDBOX_POLICY` 沙箱：
    /// `read-only` 等模式会拒绝，`Ask` 在交互式会话里弹确认、无 UI 时 fail-closed。
    /// RPC/交互式 `user_bash` 的权限检查入口。
    ///
    /// 扩展 `user_bash` 返回 `Result` 时命令由扩展自行执行，但用户输入不能绕过
    /// 凭据安全地板与权限引擎。返回拒绝原因时调用方必须不执行命令。
    pub async fn bash_permission_refusal(&self, command: &str) -> Option<String> {
        // 检查与 `execute_bash` 相同的实际执行文本：`shellCommandPrefix` 里的命令
        // 同样会被运行，扩展自行执行 `user_bash` 的分支也不能绕过它。
        let prefix = self.core.settings_manager.get_shell_command_prefix();
        let resolved = match prefix {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}\n{command}"),
            _ => command.to_string(),
        };
        self.core.bash_refusal(&resolved).await
    }

    pub async fn execute_bash(
        &self,
        command: String,
        on_chunk: Option<BashChunkCallback>,
        options: Option<ExecuteBashOptions>,
    ) -> Result<BashResult, AgentSessionError> {
        let token = CancellationToken::new();
        let bash_id = self.core.next_bash_id.fetch_add(1, Ordering::SeqCst);
        lock(&self.core.bash_abort).push((bash_id, token.clone()));
        // 任何返回路径（包括 future 被丢弃）都由 Drop 注销。
        let _registration = BashAbortRegistration {
            core: Arc::clone(&self.core),
            bash_id,
        };
        let prefix = self.core.settings_manager.get_shell_command_prefix();
        let shell_path = self.core.settings_manager.get_shell_path();
        let resolved_command = match prefix {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}\n{command}"),
            _ => command.clone(),
        };
        // 权限层对这条「直接执行」的路径同样生效（read-only 等模式下必须拒绝），
        // 与模型发起的 bash 工具调用共用同一套规则与会话批准。检查的是**实际执行**的
        // 文本：`shellCommandPrefix` 里的内容同样会被运行。
        if let Some(refusal) = self.core.bash_refusal(&resolved_command).await {
            return Err(AgentSessionError::other(refusal));
        }
        let options = options.unwrap_or_default();
        let operations = match options.operations.clone() {
            Some(operations) => operations,
            None => {
                // 与工具表里的 bash 使用同一份沙箱策略：这条路径供交互式 `!cmd` 与 RPC
                // 直接执行，不能因为不走工具调用就失去隔离。会话级策略已经合并了
                // 权限模式（read-only/bypass）与 addDirs，不能在这里重新读
                // `KIANA_SANDBOX_POLICY`，否则同一个会话会出现两套结论。
                //
                // `SandboxManager::new` 可能触发 bubblewrap 探针（同步、最多 500ms），
                // 放到 blocking 线程，避免卡住 current-thread 运行时。
                let sandbox = self.core.sandbox_manager();
                let shell_path = shell_path.clone();
                let operations = tokio::task::spawn_blocking(move || match sandbox {
                    Some(sandbox) => kiana_tools::bash::create_local_shell_operations_with_sandbox(
                        "bash",
                        Arc::new(move || {
                            kiana_core::shell::get_shell_config(shell_path.as_deref())
                        }),
                        Some(sandbox),
                    ),
                    None => kiana_tools::bash::create_local_bash_operations(shell_path.as_deref()),
                })
                .await;
                match operations {
                    Ok(operations) => operations,
                    Err(error) => {
                        // 条目由 `_registration` 的 Drop 注销。
                        return Err(AgentSessionError::other(error.to_string()));
                    }
                }
            }
        };
        let core = Arc::downgrade(&self.core);
        let id = options.id.clone();
        let on_chunk = on_chunk;
        let executor_on_chunk: kiana_tools::bash_executor::BashChunkCallback =
            Arc::new(move |delta: &str| {
                if let Some(on_chunk) = &on_chunk {
                    on_chunk(delta);
                }
                if let Some(core) = core.upgrade() {
                    core.emit(AgentSessionEvent::BashExecutionUpdate {
                        id: id.clone(),
                        delta: delta.to_string(),
                    });
                }
            });
        let result = execute_bash_with_operations(
            &resolved_command,
            &self.core.session_cwd(),
            &*operations,
            Some(kiana_tools::bash_executor::BashExecutorOptions {
                on_chunk: Some(executor_on_chunk),
                signal: Some(token.clone()),
            }),
        )
        .await;
        match result {
            Ok(result) => {
                self.core
                    .record_bash_result(command, &result, options.exclude_from_context)?;
                Ok(result)
            }
            Err(error) => Err(AgentSessionError::other(error.to_string())),
        }
    }

    /// `recordBashResult(command, result, options?)`。
    pub fn record_bash_result(
        &self,
        command: String,
        result: &BashResult,
        exclude_from_context: Option<bool>,
    ) {
        // TS 的同步方法写文件失败会抛异常；这个公开签名返回 ()，错误不可见（见 deviations）。
        let _ = self
            .core
            .record_bash_result(command, result, exclude_from_context);
    }

    /// `abortBash()`。
    pub fn abort_bash(&self) {
        for (_id, token) in lock(&self.core.bash_abort).iter() {
            token.cancel();
        }
    }

    /// `get isBashRunning()`。
    pub fn is_bash_running(&self) -> bool {
        !lock(&self.core.bash_abort).is_empty()
    }

    /// `get hasPendingBashMessages()`。
    pub fn has_pending_bash_messages(&self) -> bool {
        !lock(&self.core.pending_bash_messages).is_empty()
    }

    // -- 会话管理 -----------------------------------------------------------

    /// 显式选择（或清除）active Work（W-02）。
    ///
    /// 追加一条 `kiana.work.focus` custom entry；不进入 LLM 上下文，也不修改历史
    /// 消息。写入失败走 `record_persistence_error`，在 run 结束点暴露。
    pub fn set_active_work(&self, work_id: Option<crate::subagent::WorkId>) {
        self.core.invalidate_work_scope();
        let data = crate::work_context::focus_marker_data(work_id);
        match self.core.with_session_mut(|manager| {
            manager.append_custom_entry(crate::work_context::ACTIVE_WORK_CUSTOM_TYPE, Some(data))
        }) {
            Ok(entry_id) => {
                if let Some(entry) = self
                    .core
                    .with_session(|manager| manager.get_entry(&entry_id).cloned())
                {
                    self.core.emit(AgentSessionEvent::EntryAppended { entry });
                }
            }
            Err(error) => self.core.record_persistence_error(error),
        }
    }

    /// 当前分支上最后一次显式选择的 Work。
    pub fn active_work(&self) -> Option<crate::subagent::WorkId> {
        self.core.active_work_id()
    }

    /// 显式允许 Degraded 作用域退回完整投影（用户确认；默认 fail-closed）。
    pub fn set_allow_degraded_scope(&self, allow: bool) {
        self.core
            .allow_degraded_scope
            .store(allow, std::sync::atomic::Ordering::SeqCst);
    }

    /// 显式开启/关闭 LegacyChat（`/work legacy on|off`）。
    ///
    /// 关闭时只追加一条 `enabled:false` 标记；新建 Work 会自动关闭。
    pub fn set_work_legacy(&self, enabled: bool) {
        let data = crate::work_context::legacy_marker_data(enabled);
        match self.core.with_session_mut(|manager| {
            manager.append_custom_entry(crate::work_context::LEGACY_SCOPE_CUSTOM_TYPE, Some(data))
        }) {
            Ok(entry_id) => {
                if let Some(entry) = self
                    .core
                    .with_session(|manager| manager.get_entry(&entry_id).cloned())
                {
                    self.core.emit(AgentSessionEvent::EntryAppended { entry });
                }
            }
            Err(error) => self.core.record_persistence_error(&error),
        }
        self.core.invalidate_work_scope();
    }

    /// 最近一次作用域/attestation 失败（typed；运行中可观察）。
    pub fn last_context_error(&self) -> Option<crate::work_context::ContextScopeError> {
        self.core.last_context_error()
    }

    /// 本会话的审批 Broker 句柄（供 Work 运行注入）。
    pub fn approval_broker(&self) -> crate::approval_broker::ApprovalBrokerHandle {
        self.core.approval_broker_handle()
    }

    /// 会话是否连接了交互 UI（TUI/RPC）；print/headless 为 false。
    pub fn has_interactive_ui(&self) -> bool {
        lock(&self.core.extension_ui_context).is_some()
    }

    /// 覆盖审批默认 TTL（毫秒）；测试与宿主可调。
    pub fn set_approval_ttl_ms(&self, ttl_ms: u64) {
        self.core
            .approval_ttl_ms
            .store(ttl_ms, std::sync::atomic::Ordering::SeqCst);
    }

    /// 当前审批列表；`include_decided=false` 只返回仍待处理的。
    pub async fn pending_approvals(
        &self,
        include_decided: bool,
    ) -> Vec<crate::approval_broker::ApprovalView> {
        let now = crate::approval_broker::now_ms();
        let mut views = crate::approval_broker::fold_approvals(&self.core.branch(), now);
        if !include_decided {
            views.retain(|view| view.status.is_pending());
        }
        views
    }

    /// 批准一条审批：同一 Run 回到 running 并继续执行绑定的 tool call。
    pub async fn approve_work(
        &self,
        approval_id: &str,
    ) -> Result<crate::approval_broker::ApprovalView, String> {
        self.core
            .decide_approval(
                approval_id,
                crate::approval_broker::ApprovalDecisionKind::Approved,
                "user",
                None,
            )
            .await
            .map_err(|error| error.to_string())
    }

    /// 拒绝一条审批：同一 Run 失败，工具不执行。
    pub async fn deny_work(
        &self,
        approval_id: &str,
        reason: Option<String>,
    ) -> Result<crate::approval_broker::ApprovalView, String> {
        self.core
            .decide_approval(
                approval_id,
                crate::approval_broker::ApprovalDecisionKind::Denied,
                "user",
                reason,
            )
            .await
            .map_err(|error| error.to_string())
    }

    /// 最近一次请求的上下文版本（W-02）；尚未发出请求时为 `None`。
    pub fn last_context_revision(&self) -> Option<crate::work_context::ContextRevision> {
        lock(&self.core.last_context_revision).clone()
    }

    /// `setSessionName(name)`。
    pub fn set_session_name(&self, name: &str) {
        // TS 的同步方法写文件失败会抛异常（事件不会发出）；这个公开签名返回 ()，
        // 因此记录错误，由下一次 run 的结束点暴露（见交付报告 deviations）。
        if let Err(error) = self
            .core
            .with_session_mut(|manager| manager.append_session_info(name))
        {
            self.core.record_persistence_error(error);
            return;
        }
        let event = AgentSessionEvent::SessionInfoChanged {
            name: self.core.session_name(),
        };
        self.core.emit(event.clone());
        if let Some(runner) = self.core.runner()
            && let AgentSessionEvent::SessionInfoChanged { name } = &event
        {
            spawn_local_event(
                runner,
                ExtensionEvent::Session(SessionEvent::InfoChanged(SessionInfoChangedEvent {
                    event_type: SessionInfoChangedEventType::SessionInfoChanged,
                    name: name.clone(),
                })),
            );
        }
    }

    // -- 树导航 -------------------------------------------------------------

    /// `navigateTree(targetId, options?)`：把会话 leaf 移到目标条目（新建分支），可选地
    /// 对被放弃的分支生成摘要。流程：状态检查（流式/压缩中拒绝）→ 目标存在性 → 收集
    /// 待摘要条目 → `session_before_tree` 扩展事件（可取消、可提供摘要/指令/标签）→
    /// 默认摘要（`generate_branch_summary`，可中止/失败）→ `branch_with_summary` 或
    /// `branch`/`resetLeaf` 落盘 → 重建上下文与工具 → 发 `session_tree`。摘要结果为空
    /// 字符串时按 TS 的 truthiness 处理（视为没有摘要）。所有 `SessionManager` 写入失败
    /// 都会作为错误返回（TS 同样没有 catch）。
    pub async fn navigate_tree(
        &self,
        target_id: String,
        options: NavigateTreeOptions,
    ) -> Result<TreeNavigationResult, AgentSessionError> {
        if self.core.is_streaming_active() {
            return Err(AgentSessionError::TreeWhileStreaming);
        }
        if self.core.is_compacting() {
            return Err(AgentSessionError::TreeWhileCompacting);
        }
        let old_leaf_id = self
            .core
            .with_session(|manager| manager.get_leaf_id().map(str::to_string));
        if Some(target_id.as_str()) == old_leaf_id.as_deref() {
            return Ok(TreeNavigationResult {
                cancelled: false,
                ..Default::default()
            });
        }
        if options.summarize == Some(true) && self.core.current_model().is_none() {
            return Err(AgentSessionError::NoModelForSummarization);
        }
        let target_entry = self
            .core
            .with_session(|manager| manager.get_entry(&target_id).cloned());
        let Some(target_entry) = target_entry else {
            return Err(AgentSessionError::EntryNotFound { id: target_id });
        };

        let collected = {
            let manager = lock(&self.core.session_manager);
            collect_entries_for_branch_summary(&*manager, old_leaf_id.as_deref(), &target_id)
        };
        let mut custom_instructions = options.custom_instructions.clone();
        let mut replace_instructions = options.replace_instructions;
        let mut label = options.label.clone();
        let preparation = kiana_ext_api::events::TreePreparation {
            target_id: target_id.clone(),
            old_leaf_id: old_leaf_id.clone(),
            common_ancestor_id: collected.common_ancestor_id.clone(),
            entries_to_summarize: collected.entries.clone(),
            user_wants_summary: options.summarize.unwrap_or(false),
            custom_instructions: custom_instructions.clone(),
            replace_instructions,
            label: label.clone(),
        };
        let token = CancellationToken::new();
        *lock(&self.core.branch_summary_abort) = Some(token.clone());
        let outcome: Result<TreeNavigationResult, AgentSessionError> = async {
            let mut extension_summary: Option<kiana_ext_api::events::TreeSummary> = None;
            let mut from_extension = false;
            if let Some(runner) = self.core.runner()
                && runner.has_handlers("session_before_tree")
            {
                let result = runner
                    .emit(ExtensionEvent::Session(SessionEvent::BeforeTree(
                        kiana_ext_api::events::SessionBeforeTreeEvent {
                            event_type:
                                kiana_ext_api::events::SessionBeforeTreeEventType::SessionBeforeTree,
                            preparation: preparation.clone(),
                            signal: token.clone(),
                        },
                    )))
                    .await;
                if let Ok(Some(ExtensionEventResult::SessionBeforeTree(result))) = result {
                    if result.cancel == Some(true) {
                        return Ok(TreeNavigationResult {
                            cancelled: true,
                            ..Default::default()
                        });
                    }
                    if result.summary.is_some() && options.summarize == Some(true) {
                        extension_summary = result.summary;
                        from_extension = true;
                    }
                    if result.custom_instructions.is_some() {
                        custom_instructions = result.custom_instructions;
                    }
                    if result.replace_instructions.is_some() {
                        replace_instructions = result.replace_instructions;
                    }
                    if result.label.is_some() {
                        label = result.label;
                    }
                }
            }

            let mut summary_text: Option<String> = None;
            let mut summary_details: Option<serde_json::Value> = None;
            let mut summary_usage: Option<Usage> = None;
            if options.summarize == Some(true)
                && !collected.entries.is_empty()
                && extension_summary.is_none()
            {
                let Some(model) = self.core.current_model() else {
                    return Err(AgentSessionError::NoModelForSummarization);
                };
                let auth = self
                    .core
                    .summarization_request_auth(model, Some(token.clone()))
                    .await?;
                let branch_settings = self.core.settings_manager.get_branch_summary_settings();
                let result = generate_branch_summary(
                    &collected.entries,
                    &GenerateBranchSummaryOptions {
                        model: auth.model.clone(),
                        api_key: auth.api_key.clone(),
                        headers: auth.headers.clone(),
                        env: auth.env.clone(),
                        signal: abort_scope_from_token(&token),
                        custom_instructions: custom_instructions.clone(),
                        replace_instructions,
                        reserve_tokens: Some(branch_settings.reserve_tokens as u64),
                        stream_fn: Some(self.core.attested_stream_fn(
                            crate::work_context::RequestPurpose::BranchSummary,
                        )),
                        retry: Some(self.core.retry_policy()),
                        callbacks: Some(self.core.summarization_retry_callbacks(
                            SummarizationRetrySource::BranchSummary,
                            None,
                        )),
                    },
                )
                .await
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
                if result.aborted == Some(true) {
                    return Ok(TreeNavigationResult {
                        cancelled: true,
                        aborted: Some(true),
                        ..Default::default()
                    });
                }
                if let Some(error) = result.error {
                    return Err(AgentSessionError::other(error));
                }
                summary_text = result.summary;
                summary_usage = result.usage;
                summary_details = Some(serde_json::json!({
                    "readFiles": result.read_files.unwrap_or_default(),
                    "modifiedFiles": result.modified_files.unwrap_or_default(),
                }));
            } else if let Some(extension_summary) = extension_summary {
                summary_text = Some(extension_summary.summary);
                summary_details = extension_summary.details;
                summary_usage = extension_summary.usage;
            }

            let (new_leaf_id, editor_text) = match &target_entry {
                SessionEntry::Message(entry) if entry.message.role() == "user" => (
                    entry.parent_id.clone(),
                    Some(agent_message_text(&entry.message)),
                ),
                SessionEntry::CustomMessage(entry) => (
                    entry.parent_id.clone(),
                    Some({
                        // TS: `contentText(targetEntry.content, "")`。
                        let mut object = IndexMap::new();
                        object.insert("content".to_string(), entry.content.clone());
                        agent_message_text(&AgentMessage::Custom(Box::new(object)))
                    }),
                ),
                _ => (Some(target_id.clone()), None),
            };

            let mut summary_entry = None;
            // TS 用 truthiness 判断：空字符串等同于没有摘要（不建 branch_summary 条目，
            // 标签留在目标条目上，session_tree 的 fromExtension 为 undefined）。
            if let Some(summary_text) = summary_text.filter(|text| !text.is_empty()) {
                // TS 的这些 SessionManager 调用没有 catch：写失败会 reject navigateTree。
                let summary_id = self
                    .core
                    .with_session_mut(|manager| {
                        manager.branch_with_summary(
                            new_leaf_id.as_deref(),
                            &summary_text,
                            summary_details.clone(),
                            Some(from_extension),
                            summary_usage.clone(),
                        )
                    })
                    .map_err(|error| AgentSessionError::other(error.to_string()))?;
                summary_entry = self
                    .core
                    .with_session(|manager| manager.get_entry(&summary_id).cloned());
                if let Some(label) = &label {
                    self.core
                        .with_session_mut(|manager| {
                            manager.append_label_change(&summary_id, Some(label))
                        })
                        .map_err(|error| AgentSessionError::other(error.to_string()))?;
                }
            } else if new_leaf_id.is_none() {
                // `resetLeaf()` 只改内存 leaf（不落盘）。
                self.core.with_session_mut(|manager| manager.reset_leaf());
            } else if let Some(new_leaf_id) = &new_leaf_id {
                self.core
                    .with_session_mut(|manager| manager.branch(new_leaf_id))
                    .map_err(|error| AgentSessionError::other(error.to_string()))?;
            }
            if let (Some(label), None) = (&label, &summary_entry) {
                self.core
                    .with_session_mut(|manager| {
                        manager.append_label_change(&target_id, Some(label))
                    })
                    .map_err(|error| AgentSessionError::other(error.to_string()))?;
            }
            self.core.refresh_finalized_context();
            self.restore_tools_from_transcript(&[]);
            if let Some(runner) = self.core.runner() {
                let new_leaf = self
                    .core
                    .with_session(|manager| manager.get_leaf_id().map(str::to_string));
                let _ = runner
                    .emit(ExtensionEvent::Session(SessionEvent::Tree(
                        SessionTreeEvent {
                            event_type: SessionTreeEventType::SessionTree,
                            new_leaf_id: new_leaf,
                            old_leaf_id: old_leaf_id.clone(),
                            summary_entry: summary_entry.as_ref().and_then(|entry| match entry {
                                SessionEntry::BranchSummary(summary) => Some(summary.clone()),
                                _ => None,
                            }),
                            from_extension: summary_entry.as_ref().map(|_| from_extension),
                        },
                    )))
                    .await;
            }
            Ok(TreeNavigationResult {
                editor_text,
                cancelled: false,
                aborted: None,
                summary_entry,
            })
        }
        .await;
        *lock(&self.core.branch_summary_abort) = None;
        self.core.resolve_idle_wait_if_idle();
        outcome
    }

    /// `getUserMessagesForForking()`。
    pub fn get_user_messages_for_forking(&self) -> Vec<(String, String)> {
        let mut result = Vec::new();
        for entry in self.core.with_session(SessionManager::get_entries) {
            if let SessionEntry::Message(entry) = entry {
                if entry.message.role() != "user" {
                    continue;
                }
                let text = agent_message_text(&entry.message);
                if !text.is_empty() {
                    result.push((entry.id, text));
                }
            }
        }
        result
    }

    // -- 统计 / 上下文 ------------------------------------------------------

    /// `getSessionStats()`。
    pub fn get_session_stats(&self) -> SessionStats {
        self.core.get_session_stats_inner()
    }

    /// `getContextUsage()`。
    pub fn get_context_usage(&self) -> Option<kiana_ext_api::types::ContextUsage> {
        self.core.get_context_usage_inner()
    }

    /// `exportToHtml(outputPath?, options?)`。
    pub fn export_to_html(
        &self,
        output_path: Option<String>,
        options: Option<ExportThemeOptions>,
    ) -> Result<String, AgentSessionError> {
        let theme_name = options
            .as_ref()
            .and_then(|options| options.theme_name.clone())
            .filter(|name| kiana_theme::theme::get_theme_by_name(name).is_some())
            .or_else(|| {
                self.core
                    .settings_manager
                    .get_theme()
                    .filter(|name| kiana_theme::theme::get_theme_by_name(name).is_some())
            });
        let state = self.core.agent.state();
        let tools: Vec<kiana_export::ExportToolInfo> = state
            .tools
            .iter()
            .map(|tool| kiana_export::ExportToolInfo {
                name: tool.name.clone(),
                description: tool.description.clone(),
                parameters: tool.parameters.clone(),
            })
            .collect();
        let export_state = kiana_export::ExportSessionState {
            system_prompt: Some(state.system_prompt),
            tools: Some(tools),
        };
        // TS 直接把**实时** SessionManager 交给导出：会话文件、名称、leaf 与持久化状态
        // 都来自它（内存会话则按 TS 报错）。同时构造扩展工具渲染器。
        let core = Arc::downgrade(&self.core);
        let runner = self.core.runner();
        let get_tool_renderers: kiana_export::GetToolRenderersFn = Arc::new(move |name: &str| {
            let base = || -> Option<kiana_ext_api::tool_types::ToolRenderers> {
                let core = core.upgrade()?;
                let definition = lock(&core.tool_definitions)
                    .get(name)
                    .map(|entry| entry.definition.clone())?;
                Some(kiana_ext_api::tool_types::ToolRenderers {
                    render_shell: definition.render_shell,
                    render_call: definition.render_call.clone(),
                    render_result: definition.render_result.clone(),
                })
            };
            match &runner {
                Some(runner) => runner.resolve_tool_renderers(name, &base),
                None => base(),
            }
        });
        let theme = kiana_theme::theme::current_theme()
            .or_else(|| kiana_theme::theme::get_theme_by_name("dark"))
            .ok_or_else(|| AgentSessionError::other("No theme available"))?;
        let mut renderer =
            kiana_export::create_tool_html_renderer(kiana_export::ToolHtmlRendererDeps {
                get_tool_renderers,
                theme,
                cwd: self.core.session_cwd(),
                width: None,
            });
        // 导出器会在同步渲染扩展工具时回调会话 API（`kiana.getSessionName()` 等）。
        // 如果此时仍持有 `core.session_manager` 的锁，回调会在同一线程再次加锁并死锁。
        // 导出是只读操作，先克隆一份会话快照、释放锁，再把快照交给导出器。
        let manager = {
            let guard = lock(&self.core.session_manager);
            guard.clone()
        };
        kiana_export::export_session_to_html(
            &manager,
            Some(&export_state),
            Some(kiana_export::ExportOptions {
                output_path,
                theme_name,
                tool_renderer: Some(&mut renderer),
            }),
        )
        .map_err(|error| AgentSessionError::other(error.to_string()))
    }

    /// `exportToJsonl(outputPath?)`。
    pub fn export_to_jsonl(
        &self,
        output_path: Option<String>,
    ) -> Result<String, AgentSessionError> {
        let guard = lock(&self.core.session_manager);
        export_session_to_jsonl(&guard, output_path.as_deref(), None)
            .map_err(|error| AgentSessionError::other(error.to_string()))
    }

    /// `summarizeForBugReport(options)`。
    pub async fn summarize_for_bug_report(
        &self,
        hint: Option<String>,
        signal: CancellationToken,
    ) -> Result<String, AgentSessionError> {
        let Some(model) = self.core.current_model() else {
            return Err(AgentSessionError::other("No model selected"));
        };
        let auth = self
            .core
            .summarization_request_auth(model, Some(signal.clone()))
            .await?;
        let stream_fn = self
            .core
            .attested_stream_fn(crate::work_context::RequestPurpose::BugReport);
        kiana_resources::bug_report::generate_bug_report_summary(
            kiana_resources::bug_report::GenerateBugReportSummaryOptions {
                messages: &self.core.agent.messages(),
                hint,
                model: &auth.model,
                api_key: auth.api_key,
                headers: auth.headers,
                env: auth.env,
                signal: Some(signal),
                thinking_level: ai_thinking_level(auth.thinking_level),
                stream_fn: Some(stream_fn),
                retry: Some(self.core.retry_policy()),
                session_id: Some(self.core.session_id()),
            },
        )
        .await
        .map_err(|error| AgentSessionError::other(error.to_string()))
    }

    /// `getLastAssistantText()`。
    pub fn get_last_assistant_text(&self) -> Option<String> {
        self.core.get_last_assistant_text_inner()
    }

    /// `createReplacedSessionContext()`。
    pub fn create_replaced_session_context(
        &self,
    ) -> Arc<dyn kiana_ext_api::types::ReplacedSessionContextApi> {
        let inner = match self.core.runner() {
            Some(runner) => runner.create_command_context(),
            None => unreachable!("extension runner is installed"),
        };
        Arc::new(SessionReplacedContext {
            inner,
            core: Arc::downgrade(&self.core),
        })
    }
}

#[cfg(test)]
mod tests;
