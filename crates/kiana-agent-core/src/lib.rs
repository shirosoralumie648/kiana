#![doc = include_str!("../README.md")]

pub mod types;

pub mod agent;
pub mod agent_loop;
pub mod budget;
pub mod context_report;
pub mod identity;
pub mod index;
pub mod loop_guard;
pub mod proxy;
pub mod run_collector;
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
