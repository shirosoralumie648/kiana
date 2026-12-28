//! 会话入口，协调资源、权限、工作范围、工具调用、压缩和流式响应。
//!
//! 每次请求从当前范围重新组装上下文。Home、项目执行者和普通 Agent 共用
//! 运行时，各自按工具权限和会话归属获取数据。运行顺序见 docs/wiki/04-runtime-flow.md。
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
//! - `CORE_REGISTRY` 和 `RESOURCE_LOADERS` 留在会话线程，钩子通过绑定到该线程的
//!   `SessionThreadBridge` 运行 `!Send` 的扩展逻辑。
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
use crate::memory_config::{MemoryResolution, MemoryWritePolicy};
use crate::memory_wiring::{
    MemoryModelBridge, MemoryWiringOptions, ProviderMemoryModel, SessionMemory,
};
use indexmap::{IndexMap, IndexSet};
use kiana_agent_core::agent::{Agent, AgentError, AgentListener, Subscription};
pub use kiana_agent_core::agent::{PendingMessageId, PendingMessageKind};
use kiana_agent_core::agent_loop::{RunToolCallOptions, run_tool_call};
use kiana_agent_core::context_report::{
    CondensationConfig, CondensationEvent, CondensationPhase, observe_condensation_with_signal,
};
use kiana_agent_core::types::{
    AfterToolCallContext, AfterToolCallResult, AgentContext, AgentEvent, AgentLoopTurnUpdate,
    AgentMessage, AgentTool, AgentToolCall, AgentToolCallOutcome, BeforeToolCallContext,
    BeforeToolCallResult, PrepareNextTurnContext, QueueMode, StreamFn,
};
use kiana_agent_core::{
    AgentRunCollector, ApiCallRecord, CompactionRecord, SessionSpan, SessionTelemetry,
    ToolCallRecord, TurnTracker,
};
use kiana_ai::request_policy::{
    ProviderErrorClass, TypedProviderError, account_provider_usage,
    classify_provider_error_with_typed, precheck_input_with_defaults,
};
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Context, ImageContent, Message, Model,
    ModelThinkingLevel, ProviderEnv, ProviderHeaders, StopReason, SystemContent, SystemMessage,
    SystemRole, TextContent, TextKind, ToolResultMessage, TranscriptContext, UserContent,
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
use kiana_config::cache::warmer::CacheWarmer;
use kiana_config::models::registry::ModelRegistry;
use kiana_config::models::runtime::{ModelRuntime, ModelRuntimeAuthOverrides, ResolveModelOptions};
use kiana_config::settings::SettingsManager;
use kiana_config::settings::env::{EffectiveEnv, EnvSnapshot};
use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers, MergedConfig};
use kiana_config::settings::schema::SteeringMode;
use kiana_core::artifact_store::ArtifactStore;
use kiana_core::file_read_cache::FileReadSnapshot;
use kiana_core::mcp_servers::is_mcp_tool_name;
use kiana_core::shell::ShellCwdState;
use kiana_core::source_info::{
    BUILTIN_PATH_PREFIX, SourceInfo, create_synthetic_source_info, is_synthetic_path,
};
use kiana_ext_api::events::{
    AgentActivityOutcome, AgentBeforeSettleEvent, AgentBeforeSettleEventType, AgentEndEvent,
    AgentEndEventType, AgentSettledEvent, AgentSettledEventType, AgentStartEvent,
    AgentStartEventType, BoundaryContextPreview, CompactionReason, ExtensionEvent,
    ExtensionEventResult, InputEventResult, InputSource, MessageEndEvent, MessageStartEvent,
    MessageStartEventType, MessageUpdateEvent, MessageUpdateEventType, ModelSelectEvent,
    ModelSelectEventType, ModelSelectSource, SessionBoundaryDraft, SessionCompactEvent,
    SessionCompactEventType, SessionCompactFailedEvent, SessionCompactFailedEventType,
    SessionEvent, SessionInfoChangedEvent, SessionInfoChangedEventType, SessionStartEvent,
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
use kiana_extensions::{
    ExtensionErrorListener, ExtensionUiContext, ShutdownHandler, ToolDefinition, ToolExposure,
    ToolInfo, ToolLoadout,
};
use kiana_policy::hooks::{
    HookAuditRecord, HookAuditSink, HookEvent, HookInput, HookOutcome, HookRegistry, HookRunner,
    HookRunnerConfig, HookSource, HookTurnState, HooksConfig,
};
use kiana_policy::{
    ApprovalDecision, ApprovalScope, PERMISSION_PATHS_ARG, PermissionDecision, PermissionEngine,
    PermissionFlags, PermissionMode, PermissionPolicy, PermissionRequest, PermissionRule,
};
use kiana_resources::loader::{ResourceExtensionPath, ResourceLoader};
use kiana_resources::mcp_annotations::{allows_persistent_approval, apply_mcp_annotations};
use kiana_resources::prompts::PromptTemplate;
use kiana_resources::skills::activation::now_utc;
use kiana_resources::skills::prompt::SkillReader;
use kiana_resources::skills::{
    SKILL_TOOL_NAME, SkillDefinition, SkillTool, evaluate_with_activations,
    load_skill_definition_from_file, skill_index_budget_chars,
};
use kiana_resources::system_prompt::{
    diff_system_prompt_sections, normalize_build_system_prompt_options,
    order_layered_prompt_sections,
};
use kiana_sandbox::{ExecutionPolicy, SandboxManager};
use kiana_session_core::compaction::fallback::{
    FallbackConfig, build_fallback_result_with_language,
};
use kiana_session_core::compaction::gate::{AttemptOutcome, CompactionGate};
use kiana_session_core::compaction::pipeline::{
    CompactModelOptions, HistorySnapshot as CompactionHistorySnapshot, compact_with_prefix,
    prepare_with_pruning,
};
use kiana_session_core::compaction::pruning::{PruneConfig, PruneOutcome};
use kiana_session_core::compaction::recovery::{
    PlanRecovery, PlanRecoveryStep, RecoveryBudget, RecoveryInput, build_recovery_attachment,
    collect_called_skills, collect_context_deltas,
};
use kiana_session_core::compaction::{
    CompactionPreparation, CompactionResult, CompactionSettings, calculate_context_tokens,
    estimate_answer_room, estimate_context_tokens, estimate_projected_context_tokens,
    estimate_tokens, prepare_compaction_scoped, should_compact,
};
use kiana_session_core::compaction_support::{
    CommitTransaction, HistorySnapshot, append_compaction_transactional,
    append_work_checkpoint_transactional,
};
use kiana_session_core::messages::{BashExecutionMessage, CustomMessage, convert_to_llm};
use kiana_session_core::nested_tool_calls::{
    LocalFuture, NestedToolCallHost, NestedToolCallRunner, NestedToolExecutionEvent,
};
use kiana_session_core::recovery::{
    RecoveryClass, RecoveryContinuation, RecoveryPlan, repair_request_view,
};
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
use kiana_tools::bash_executor::BashResult;
use kiana_tools::index::{
    ApplyPatchSettings, ApplyPatchToolOptions, BashToolOptions, EditToolOptions,
    OutputBudgetOptions, PowerShellToolOptions, ReadToolOptions, ToolsOptions, WriteToolOptions,
    create_all_tool_definitions_for_model, should_expose_apply_patch,
    wrap_agent_tool_with_output_budget,
};
use kiana_tools::read::ReadStateRegistry;
use kiana_tools::shell_snapshot::ShellSnapshot;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use tokio_util::sync::CancellationToken;
use tool_policy::{bridge_custom_tool_execute, wrap_registered_tools};

use kiana_config::defaults::THINKING_LEVEL_OPTIONS;

mod helpers;
pub use helpers::{ExecuteBashOptions, stream_simple_stream_fn};
use helpers::{
    ReplacementMessage, abort_scope_from_token, agent_message_text, apply_session_request_policy,
    as_assistant, create_owned_tool_matcher, custom_message_agent_message,
    image_resize_options_from_model, js_thrown_value_is_error, message_key, models_equal,
    normalize_message_content, normalized_to_build_options, queue_mode_from_settings,
    session_event_from_agent_event, session_event_from_agent_event_with_message, spawn_local_event,
    text_content, thinking_level_text, tool_call_event_from_json, tool_result_event_from_json,
};

mod provider_config;
pub use provider_config::ExportThemeOptions;

pub mod external_permission;
pub use external_permission::{
    ExternalPermissionError, ExternalPermissionFuture, ExternalPermissionHandler,
};
mod replaced_context;
pub mod sandbox_config;
use sandbox_config::{
    SandboxBackend, SandboxMode, SandboxResolution, SandboxSessionOverride, SandboxStatus,
};

mod session_thread;
pub(crate) use session_thread::{
    SessionThreadBridge, lookup_core, session_local_driver_is_live, session_local_set,
};
use session_thread::{
    dispatch_local, dispatch_local_abortable, lookup_loader, register_core, spawn_local_dispatch,
};
pub use session_thread::{
    run_on_session_thread, run_on_session_thread_blocking, spawn_on_session_thread,
};
mod connection_tools;
mod output_archive;
pub mod structured_output;
mod tool_registry;
pub use crate::workspace_confinement::SPACE_HIGH_RISK_PROMPT_TAG;
pub use structured_output::{
    STRUCTURED_OUTPUT_DESCRIPTION, STRUCTURED_OUTPUT_MAX_ATTEMPTS,
    STRUCTURED_OUTPUT_MAX_RETRIES_ERROR, STRUCTURED_OUTPUT_PROMPT_SNIPPET,
    STRUCTURED_OUTPUT_REMINDER, STRUCTURED_OUTPUT_SUCCESS_TEXT, STRUCTURED_OUTPUT_TOOL_NAME,
    validate_structured_output_schema,
};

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

// ============================================================================
// Session snapshot（供 ExtensionRunner 的 ReadonlySessionManager）
// ============================================================================

mod snapshot;
pub(crate) use snapshot::SessionSnapshot;

mod nested_host;
use nested_host::{
    CommandSources, DeferredSettledAction, DeliverMode, SessionNestedHost, ToolDefinitionEntry,
    ToolNameMatcher,
};

/// run 内的一次 `message_end` 替换。
///
/// 保留 `original` 是因为 `prepareArguments` 会在 `message_end` 之后就地改写 assistant
/// 的 toolCall 参数，之后按内容键查不到这条替换；`same_assistant_tool_calls` 用原始值
/// 做身份兜底。`replacement` 可能仍会被下一次替换继续映射（嵌套结果 → 扩展替换）。
#[derive(Clone)]
struct MessageReplacement {
    original: AgentMessage,
    replacement: AgentMessage,
}

/// 一次 run 使用的 Work 作用域快照。
#[derive(Debug, Clone, Default)]
struct WorkScopeSnapshot {
    loaded: bool,
    store_present: bool,
    ledger_error: Option<String>,
    headers: Vec<crate::work_context::WorkScopeHeader>,
    current_works: Vec<crate::work_d0::ledger::WorkLedgerV3>,
    checkpoint_runs: HashMap<String, String>,
    contracts: HashMap<String, request_compile::Contract>,
}

/// 会话核心状态。所有字段都是 `Send + Sync`，因此 [`Agent`] 钩子用 `Weak<Core>` 引用它。
///
/// 字段按功能分组（运行状态原子量 / 队列与待写消息 / 取消令牌 / 消息身份与替换 /
/// 工具表），每组前的注释说明该组的共同约束；单个字段的语义见字段文档。锁的约定：
/// 所有 `Mutex` 临界区都是短同步段，绝不在 `.await` 期间持有（见文件级文档）。
pub(crate) struct Core {
    provenance_sink: Mutex<Option<tool_policy::ProvenanceSink>>,
    orchestration: Mutex<
        Option<(
            String,
            tokio::sync::broadcast::Sender<crate::work_engine::OrchestrationEvent>,
        )>,
    >,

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
    /// 内置 Bash 工具重建时复用同一个会话级快照提供者。
    shell_snapshot: OnceLock<Option<Arc<ShellSnapshot>>>,
    lsp_bridge: Mutex<Option<kiana_tools::lsp::SharedLspBridge>>,
    settings_manager: SettingsManager,
    model_runtime: ModelRuntime,
    cache_warmer: Option<CacheWarmer>,
    cwd: String,
    remote_tools: Option<Arc<kiana_tools::remote::tool_operations::RemoteToolOperations>>,
    pub(super) shell_cwd: Arc<ShellCwdState>,
    scoped_models: Mutex<Vec<ScopedModel>>,
    initial_active_tool_names: Option<Vec<String>>,
    uses_default_tools: bool,
    default_tool_modifiers: Vec<String>,
    allowed_tools: Option<ToolNameMatcher>,
    allowlist_filters_mcp: bool,
    excluded_tools: Option<ToolNameMatcher>,
    host_only_tool_names: Mutex<HashSet<String>>,
    structured_output_schema: Option<JsonValue>,
    invocation: Mutex<structured_output::InvocationState>,
    cli_agent_definitions: Mutex<Vec<crate::agent_definition::AgentDefinition>>,
    ide_runtime: Mutex<Option<crate::integrations::ide::IdeRuntimeHandle>>,
    git_status_snapshot: Mutex<Option<String>>,
    base_tools_override: Option<IndexMap<String, AgentTool>>,
    session_start_event: SessionStartEvent,
    extension_runner_ref: Option<Arc<Mutex<Option<Arc<ExtensionRunner>>>>>,
    custom_tools: Vec<ToolDefinition>,
    connection_tools: Mutex<Vec<ToolDefinition>>,
    extension_runner: Mutex<Option<Arc<ExtensionRunner>>>,
    extension_ui_context: Mutex<Option<Arc<dyn ExtensionUiContext>>>,
    /// 权限引擎。`None` 表示未启用（默认；设置 `KIANA_PERMISSIONS` 后在构造时启用）。
    permissions: Mutex<Option<Arc<PermissionEngine>>>,
    /// 用户明确拒绝过的稳定效果（会话级、仅内存，子代理共享）。
    denied_effects: Arc<Mutex<crate::denied_effects::DeniedEffectStore>>,
    workspace_confinement: Mutex<Option<crate::workspace_confinement::WorkspaceConfinement>>,
    /// 第 10 周持久记忆运行时；默认关闭，`AgentSessionConfig::memory`/`KIANA_MEMORY=1`
    /// 显式启用。load-time 快照是 system prompt `memory` section 的唯一来源。
    memory: Mutex<Option<Arc<SessionMemory>>>,
    memory_resolution: Mutex<MemoryResolution>,
    /// Launcher override for the model's output language. Settings are read live otherwise.
    output_language_override: Option<String>,
    /// 第 11 周后半的连续性运行时；默认关闭。
    continuity: Option<Arc<ContinuityRuntime>>,
    pending_checkpoints: Mutex<Vec<checkpoint_mapping::PendingCheckpoint>>,
    side_session: Mutex<Option<side::ActiveSideSession>>,
    /// 本会话准备子代理时见过的自定义隔离状态目录。
    ///
    /// `IsolationOptions.state_dir` 是逐次调用参数，启动 sweep 必须知道它才能回收对应目录；
    /// 这里记录本进程见过的目录，另有 Work 账本/子会话 header 推导出的目录由调用方传入。
    isolation_state_dirs: Mutex<std::collections::BTreeSet<std::path::PathBuf>>,
    /// 启动阶段 `recover_work` 的结果（`sdk` 启动时写入）。
    ///
    /// `None` 表示本会话没有 durable Work 账本或尚未执行恢复；`Some(Ok(report))`
    /// 是成功（空报告表示没有遗留 Work）；`Some(Err(_))` 是恢复失败。宿主据此
    /// 区分“无可恢复”和“恢复失败”。
    recovery_lock: tokio::sync::Mutex<()>,
    recovery_report: Mutex<Option<recovery_protocol::RecoveryReport>>,
    work_recovery: Mutex<Option<Result<Option<crate::subagent::WorkRecoveryReport>, String>>>,
    /// 会话打开时的恢复计划（只读分类；请求视图修复只在内存中完成）。
    initial_recovery: Mutex<Option<RecoveryPlan>>,
    /// 尚未消费的恢复 continuation（宿主调用 `take_recovery_continuation` 取走）。
    pending_recovery: Mutex<Option<RecoveryContinuation>>,
    interruption_guard: Mutex<Option<interruption::InterruptionGuardState>>,
    /// 正在重放的 InterruptedPrompt 尾部 user（entry id + 消息键 + 原消息）。
    ///
    /// `prepare_run` 用它代替新构造的用户消息；`MessageEnd` 用它跳过重复写 canonical user entry，但保留消息键到原 entry id 的映射。
    replay_seed: Mutex<Option<RecoveryReplaySeed>>,
    /// 执行所有权拒绝原因；`Some` 时本进程不得启动模型 run。
    execution_refusal: Option<String>,
    /// 每个 AgentStart 递增；用于 checkpoint 的 turn 去重键（跨 run 不重复）。
    run_sequence: AtomicU64,
    /// 由召回注入的瞬时 user 消息正文。它们在 `MessageEnd` 时被识别并跳过持久化，
    /// 对外事件也不展示（`<memory-context>` 是参考数据，不是用户真实输入）。
    pending_memory_contexts: Mutex<Vec<PendingMemoryContext>>,
    /// 子目录指令随会话保留，`reload` 后重新发现。
    pending_instruction_overlays: Mutex<Vec<PendingMemoryContext>>,
    nested_instructions: Mutex<nested_instructions::NestedInstructionState>,
    rules: Mutex<rules::RuleState>,
    /// settings/env 是否显式关闭了权限检查（`permissions.off`）。
    permissions_disabled: bool,
    /// CLI `--yes`：没有外部审批处理器时自动批准 `Ask`。
    auto_approve_ask: AtomicBool,
    /// 会话级「拒绝后继续」：开启后用户拒绝不跳过同批后续调用、也不停本轮。
    continue_after_reject: AtomicBool,
    /// 显式无人值守运行（print/headless）：没有交互用户回答问题或批准权限。
    unattended: AtomicBool,
    external_permission_handler: Mutex<Option<Arc<dyn ExternalPermissionHandler>>>,
    /// `--add-dir` 追加的可写根。即使权限层关闭也保留：它同时进入沙箱策略。
    additional_writable_roots: Mutex<Vec<PathBuf>>,
    /// 显式允许沙箱读取的单个宿主路径，例如超大 stdin 落盘的临时文件。只影响子进程沙箱的读取边界，不改变文件工具的权限判断。
    additional_readable_paths: Mutex<Vec<PathBuf>>,
    /// 会话初始化时取得的配置层栈，记录工作区根的来源及已持久化的目录编辑。
    workspace_config_layers: Mutex<ConfigLayers>,
    effective_env: Arc<EffectiveEnv>,
    workspace_edit_lock: Mutex<()>,
    hook_runtime: Arc<HookRuntime>,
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
    // Also guards publication of the execution policy and manager to readers.
    sandbox_resolution: Mutex<SandboxResolution>,
    sandbox_override: Mutex<SandboxSessionOverride>,
    /// 会话当前的配置快照；外部配置变更后整体替换。
    config_snapshot: Mutex<ConfigSnapshot>,
    /// 会话创建时选中的 profile 名称和定义来源。
    config_profile: Option<(String, ConfigLayerSource)>,
    /// 不随重载变化的诊断（env、prebuilt、memory、recovery、执行所有权）。
    config_diagnostics_tail: Vec<String>,
    /// 外部配置 watcher 的取消令牌；`dispose` 时取消。
    config_watch_cancel: CancellationToken,
    extension_mode: Mutex<ExtensionMode>,
    extension_command_context_actions: Mutex<Option<ExtensionCommandContextActions>>,
    extension_abort_handler: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    extension_shutdown_handler: Mutex<Option<ShutdownHandler>>,
    extension_error_listener: Mutex<Option<ExtensionErrorListener>>,
    extension_error_unsubscriber: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    event_listeners: SessionEventListeners,
    next_listener_id: AtomicU64,
    subscription: Mutex<Option<Subscription>>,

    // -- 运行状态标志 ------------------------------------------------------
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
    content_retry_attempt: AtomicU64, // 内容重试次数（空回答、纯思考、文字工具调用），独立于 retry_attempt
    fallback_models_override: Mutex<Option<Vec<String>>>,
    fallback_turn: Mutex<post_run::FallbackTurn>,
    fast_mode: Mutex<kiana_ai::api::fast_mode::FastModeRuntime>,
    last_fast_mode_request: Mutex<Option<fast_mode::FastModeRequest>>,
    fast_mode_retry: Mutex<Option<(Model, Option<ModelThinkingLevel>)>>,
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
    // 这些槽位“有值”同时表示对应操作正在进行（`is_compacting` 就依赖这一点）。
    /// 手动 `compact()` 的取消令牌。
    compaction_abort: Mutex<Option<CancellationToken>>,
    /// 手动压缩提交后的观测令牌。观测期间压缩已结束，仍可单独取消。
    condensation_abort: Mutex<Option<Arc<CancellationToken>>>,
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
    pending_failed_assistant: Mutex<Option<post_run::PendingFailedAssistant>>,
    // -- 消息身份与替换 ----------------------------------------------------
    //
    // TS 的 `message_end` 替换是原地改对象；Rust 的消息是值，因此用下面这些表把
    // “消息内容键 → 条目/替换值”的映射补回来。
    /// 消息内容键 → 会话条目 id；`refresh_finalized_context` 会整体重建。
    entry_ids_by_message: Mutex<IndexMap<String, String>>,
    /// 回退截断处的最后一条 assistant 消息键；请求投影命中时剥离其思考块和签名。
    rewind_replay_strip_key: Mutex<Option<String>>,
    /// 已派发过 `turn_end` 边界的消息键，防止 `finish_turn` 钩子与事件监听重复派发。
    boundary_dispatched_messages: Mutex<HashSet<String>>,
    /// run 内扩展 `message_end` 返回的替换消息（键为替换前消息的内容键）。
    message_replacements: Mutex<IndexMap<String, MessageReplacement>>,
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
    /// 内含基础工具和适用的会话级工具。`edit` 槽的 `definition.name` 可能按模型路由为
    /// `apply_patch`（见 week 7）。需要模型可见名字时读 `definition.name`。
    base_tool_definitions: Mutex<IndexMap<String, ToolDefinition>>,
    /// 计划工具的逻辑内建身份。重建只替换定义，不替换这个 token；同名自定义工具在 `ToolDefinitionEntry` 中不携带它。
    builtin_plan_tool_identity: Arc<()>,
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
    /// 其中已确认来自内置扩展（`builtin:<name>` 来源）的工具名。只有这份名单里的
    /// `internal_docs` 能获得内建只读豁免，`git_diff`/`git_status` 也只在这份名单里
    /// 才参与子代理只读审查自动放行。
    bundled_extension_tools: Mutex<HashSet<String>>,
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
    /// 与 `commands.skills`（冻结契约的 `Skill` 记录）并存：`Skill` 只含索引字段，
    /// `SkillDefinition` 含正文、`allowed-tools`、`paths` 等前端/权限所需信息。
    skill_definitions: Mutex<Vec<SkillDefinition>>,
    skill_comparison: Mutex<Option<project_checks::copies::Baseline>>,
    /// 会话级 `skill` 工具与激活台账（`allowed-tools` 权限、TTL、撤销）。
    /// 懒构造：`refresh_tool_registry` 在建立工具表时创建；资源 reload 只更新定义。
    skill_tool: Mutex<Option<Arc<SkillTool>>>,
    skill_lookup: Mutex<skill_lookup::Lookup>,
    skill_state: Mutex<skill_runtime::SkillRuntimeState>,
    /// 本会话已触达的路径（`paths` 技能可见性）。
    ///
    /// 权限请求构造时记录 `paths` 与 `read_paths`（bash 的虚拟读写路径也在其中）。
    touched_paths: Mutex<HashSet<PathBuf>>,
    /// 本任务读过的私人内容（区外/敏感文件、记忆、邮件/聊天 MCP），联网或写外部前再确认；与子代理共享。
    private_content: Arc<Mutex<private_content::PrivateTouchState>>,
    /// 当前 plan / plan-mode 状态（第 6 周 pruning 保护与压缩恢复）。
    plan_state: Mutex<SessionPlanState>,
    /// 会话级 artifact 存储（工具输出落盘 / JSON outline / 聚合预算）。
    ///
    /// 惰性创建：内存会话（session dir 为空）没有可写目录时保持 `None`，预算层退化为
    /// middle-out 截断。
    artifact_store: Mutex<Option<Arc<ArtifactStore>>>,
    request_notes: Mutex<request_notes::Notes>,
    compiler: request_compile::Runtime,
    /// 压缩门控：同一历史 no-op 缓存 + 5 分钟冷却（跨调用保存）。
    compaction_gate: Mutex<CompactionGate>,
    /// 压缩后待注入下一次 provider 请求的 hidden context（非 tool result）。
    pending_recovery_attachment: Mutex<Option<PendingRecoveryAttachment>>,
    /// hook 的 `additionalContext`（`PreToolUse` / `SessionStart` / `PostCompact`），待注入下一次 provider 请求；每个元素已 XML 转义并包好 `<hook-context>`。
    pending_hook_contexts: Mutex<Vec<String>>,
    pending_content_retry_reminder: Mutex<Option<String>>, // 内容重试提醒：只进下一份请求副本，不落历史、不改系统提示词
    /// 最近一次手动压缩的收敛观测（`compact()` 成功提交后写入）。
    last_condensation: Mutex<Option<CondensationEvent>>,
    /// 最近一次已组装请求的上下文版本（W-02；只读诊断，不含请求正文）。
    last_context_revision: Mutex<Option<crate::work_context::ContextRevision>>,
    /// 第 9 周：会话级 OTel 埋点（无 exporter 时为内存 context，仍可测试）。
    telemetry: Arc<SessionTelemetry>,
    telemetry_lifecycle: Mutex<Option<core_init::TelemetryLifecycle>>,
    /// 当前 run 的 collector（TUI/评测汇总）；每个 run 新建。
    run_collector: Mutex<Option<Arc<AgentRunCollector>>>,
    /// 当前 run / turn 的 span 句柄。
    agent_run_span: Mutex<Option<SessionSpan>>,
    turn_span: Mutex<Option<SessionSpan>>,
    turn_tracker: Mutex<Option<TurnTracker>>,
    base_system_prompt_options: Mutex<Option<NormalizedBuildSystemPromptOptions>>,
    run_system_prompt_options: Mutex<Option<NormalizedBuildSystemPromptOptions>>,
    prompt_snapshot: Mutex<tool_registry::prompt_snapshot::PromptSnapshotState>,
    nested_tool_calls: Mutex<Option<Arc<NestedToolCallRunner<SessionNestedHost>>>>,
    /// `message_start` 时为 toolResult 算好的替换消息（`nestedCalls` + 合并 usage），
    /// 等 `message_end` 把消息放进 agent state 后再应用；按 `tool_call_id` 索引。
    nested_result_replacements: Mutex<HashMap<String, ToolResultMessage>>,
    self_ref: Arc<Mutex<Weak<Core>>>,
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
    pending_attestations: Arc<Mutex<Vec<request_compile::Pending>>>,
    /// 本次请求的 typed 作用域错误；流包装在 provider 调用前取出并零请求失败。
    pending_context_error: Arc<Mutex<Option<crate::work_context::ContextScopeError>>>,
    /// 最近一次作用域/attestation 失败（运行中可观察）。
    last_context_error: Arc<Mutex<Option<crate::work_context::ContextScopeError>>>,
    /// P3：审批等待者（approvalId → oneshot）；决定持久化后由 `decide_approval` 唤醒。
    approval_waiters: crate::approval_broker::ApprovalWaiters,
    worker_approval_transport: Mutex<Option<WorkerApprovalTransport>>,
    /// 审批默认 TTL（毫秒；测试可调）。
    approval_ttl_ms: AtomicU64,
    /// 每次 run 起始刷新的 Work 作用域快照（账本 header + 读错误）。
    work_scope: Mutex<WorkScopeSnapshot>,
    /// Shared across every assistant/tool loop in one PM request.
    pm_inspection: Mutex<pm_tools::InspectionTurn>,
    pm_sync: Mutex<pm_sync::SyncProjection>,
    pm_recall: Mutex<Option<personal_pm::Recall>>,
    pm_brief: Mutex<Option<personal_pm::Draft>>,
    // Native desk turns require explicit card confirmation. Plain work -p
    // and the compatibility interface retain their queue-only protocol.
    pm_cards: AtomicBool,
    /// 本会话已观测到的 `(session_id, WorkId) -> workUid` 缓存，供同步焦点切换写出完整元数据。
    known_work_uids: Mutex<HashMap<(String, crate::subagent::WorkId), String>>,
    /// 调用方显式允许 Degraded 回退（用户确认后设置）。
    allow_degraded_scope: std::sync::atomic::AtomicBool,
    /// 运行期会话持久化失败；在监听器里记录，由 `_startRun` 在 run 结束时 reject。
    persistence_error: Mutex<Option<String>>,
    background_model: OnceLock<Arc<background_model::BackgroundModelService>>,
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
pub(crate) use setup::{
    PREBUILT_RUNTIME_ENV_WARNING, load_session_effective_env, session_auth_context,
};
use setup::{PendingRecoveryAttachment, SessionHookAudit};
use setup::{output_language_from, wrap_stream_with_session_policy};

mod accessors;
mod agent_events;
mod background_events;
mod checkpoint;
mod follower;
pub(crate) mod telemetry_stream;
use checkpoint::{checkpoint_covered_ids, checkpoint_event_entry};
mod approval;
mod ask_user;
pub use approval::AUTO_APPROVE_REASON;
pub(crate) use approval::with_shell_command_prefix;
use approval::{
    PreToolUseHookEffect, RECOVERY_REPLAY_INTENT, RECOVERY_REPLAY_MARKER, ask_for_approval,
    blocked_tool_result, build_permission_card_request, permission_card_choice_to_decision,
    with_apply_patch_permission_paths,
};
pub(crate) mod background_model;
mod bash_api;
mod boundary;
mod builtin_tools;
pub mod checkpoint_mapping;
mod commands;
mod compaction;
mod compaction_budget;
mod config_watch;
use config_watch::ConfigSnapshot;
mod core_init;
mod core_model;
mod extension_api;
pub mod fallback_models;
pub mod fast_mode;
mod hook_health;
mod hook_runtime;
mod model_switch_quote;
use hook_runtime::{HookRuntime, SessionEventListeners, build_hook_runner, dispatch_session_event};
pub mod goal;
mod hooks;
mod lsp;
mod mcp_sampling;
#[path = "../memory_dream.rs"]
pub mod memory_dream;
mod memory_runtime;
mod merge_check;
mod navigation;
mod nested_instructions;
mod network_approval;
mod network_panel;
mod permissions_api;
mod plan_artifacts;
mod plan_state;
mod plan_tools;
mod pm_tools;
pub(crate) mod private_content;
mod rules;
use plan_artifacts::{
    assistant_error_is_retryable, plan_state_from_entries, skill_reader_for_tools,
    stop_reason_label, transcript_for_context,
};
pub use plan_state::{PlanStep, PlanStepStatus};
mod interruption;
mod post_run;
mod project_checks;
pub use interruption::{
    AUTO_CONTINUE_CUSTOM_TYPE, InterruptedRestartDraft, InterruptedState, InterruptedStep,
    InterruptedTask, interrupted_continuation_prompt,
};
mod recovery_api;
pub mod recovery_protocol;
mod request;
mod request_compile;
pub use project_checks::ProjectTestReceipt;
mod request_notes;
mod skill_lookup;
mod skill_runtime;
use request_compile::verify_dispatch_attestation;
pub mod rewind;
pub mod side;
pub(crate) use request::set_fast_mode_request_option;
mod run;
mod session_admin;
use session_admin::WorkerApprovalTransport;
mod personal_pm;
mod pm_sync;
pub use pm_sync::{DeviceInbox, PmTimeline, PmTimelineEntry, SyncState};
pub(crate) mod performance;
mod pmp_skills;
mod session_controls;
mod session_init;
mod session_queue;
mod startup_recovery;
mod subagent;
pub mod telemetry_settings;
mod tool_bridge;
mod tool_call_hooks;
mod tool_loadout;
mod tool_policy;
mod work_api;
mod work_control;
mod work_lifecycle;
mod work_memory;
use work_lifecycle::{
    apply_work_timeout, attach_work_store_error, filter_snapshots_to_entries,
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

mod live;

#[cfg(test)]
mod tests;
