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
mod subagent;
mod tool_bridge;
use tool_bridge::{BashAbortRegistration, SessionTaskDelegator, bridge_custom_tool_execute};
mod tool_loadout;
mod tool_policy;
mod work_lifecycle;
use work_lifecycle::{
    apply_work_timeout, attach_work_store_error, evidence_as_execution,
    filter_snapshots_to_entries, git_workspace_revision, record_keeps_resume_anchor,
    scoped_recovery_entries, work_finish_store_error,
};
mod work_stages;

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
