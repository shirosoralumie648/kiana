//! 驱动模型流、工具执行和代理事件。
//!
//! # 这个 crate 解决什么问题
//! 一个用户提示可能产生多轮模型请求和工具调用。这里维护会话中本次运行的消息与排队
//! 输入，并通过事件交付进度，让接入方可以专注于界面和会话存储。
//!
//! # 在系统中的位置
//! `kiana-session` 使用本 crate 运行代理并写入会话记录。底层模型、消息和流类型由
//! `kiana-ai` 提供，调用方通过 [`StreamFn`] 连接实际 provider。
//!
//! # 核心概念与类型
//! [`Agent`] 持有消息状态、订阅和运行生命周期。[`AgentTool`] 描述工具参数及执行器，
//! [`AgentEvent`] 描述消息、轮次和工具的进展。[`BudgetController`] 和 [`LoopGuard`]
//! 可以限制用量或重复行为。
//!
//! # 一次典型调用
//! 调用方用 [`AgentOptions`] 创建代理、注册工具和事件监听，再提交提示。循环读取模型流，
//! 执行工具，把结果放回上下文，并根据模型停止原因和排队输入决定是否开启下一轮。
//!
//! # 边界与失败模式
//! 活动运行期间重复提交提示会返回 [`AgentError`]。运行中的模型错误会经 assistant
//! 消息和事件交付。`abort` 请求取消，调用方可通过 `wait_for_idle` 等待该次运行收尾。
//!
//! # 阅读顺序
//! 先读 [`types`] 和 [`agent`]，再沿 [`agent_loop`] 看模型、工具和事件的运行顺序。
//! 工作区接入示例与诊断说明见 `docs/wiki/reference/kiana-agent-core-api.md`。

#![doc = include_str!("../README.md")]

pub mod types;

pub mod agent;
pub mod agent_loop;
pub mod budget;
pub mod context_report;
pub mod identity;
pub mod index;
pub mod loop_guard;
#[cfg(not(target_arch = "wasm32"))]
pub mod proxy;
pub mod run_collector;
#[cfg(not(target_arch = "wasm32"))]
pub mod session_telemetry;
pub mod stream_fn;
pub mod wire_keys;

pub use agent::{
    Agent, AgentError, AgentInitialState, AgentListener, AgentOptions, AgentPrepareNextTurnFn,
    AgentPrepareNextTurnWithContextFn, ConvertToLlmFn, Subscription, WeakAgent,
};
pub use budget::{
    BudgetConfig, BudgetController, BudgetDecision, BudgetHandle, BudgetKind, BudgetSnapshot,
    BudgetStatus, BudgetStopReason, BudgetWarning, budget_handle, model_cost_known,
};
pub use context_report::{
    CondensationConfig, CondensationEvent, CondensationPhase, ContextReport, ContextReportOptions,
    ContextSegment, ContextSegmentKind, build_context_report, build_context_report_with,
    observe_condensation, observe_condensation_with_signal,
};
pub use identity::default_agent_identity;
pub use loop_guard::{
    DetectorThreshold, LoopDetection, LoopDetectorKind, LoopGuard, LoopGuardConfig,
    LoopGuardHandle, LoopGuardOutcome, LoopGuardSnapshot, repeat_key,
};
pub use run_collector::{
    AgentRunCollector, AgentRunCoverage, AgentRunSnapshot, AgentRunSummary, ChatRecord,
    ChatSummary, ChatToken, CostSummary, ErrorSummary, RunClock, SystemRunClock, ToolCounters,
    ToolRecord, ToolStatus, ToolSummary, ToolToken, UsageTotals, aggregate_agent_run_coverage,
    aggregate_agent_run_summaries,
};
#[cfg(not(target_arch = "wasm32"))]
pub use session_telemetry::{
    ApiCallRecord, CompactionRecord, HookRunRecord, SessionSpan, SessionTelemetry, ToolCallRecord,
    TurnTracker,
};
mod tool_concurrency;
pub use types::{
    AfterToolCallContext, AfterToolCallResult, AgentContext, AgentEvent, AgentLoopConfig,
    AgentMessage, AgentState, AgentTool, AgentToolCallOutcome, AgentToolError, AgentToolExecute,
    AgentToolResult, AgentToolUpdateCallback, BeforeToolCallContext, BeforeToolCallResult,
    ConcurrencySafety, DEFAULT_MAX_TOOL_CONCURRENCY, QueueMode, StreamFn, StreamFnGuard,
    ThinkingLevel, ToolArguments, ToolExecutionMode,
};
