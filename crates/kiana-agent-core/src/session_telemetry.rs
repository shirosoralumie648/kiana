//! 类型化 `SessionTelemetry`：turn / API / SSE / tool / compaction / hook / startup 埋点。
//!
//! 这个类型把「会话层关心的事件」翻译成统一的 span + 指标：
//!
//! | 事件 | span 名 | 指标 |
//! | --- | --- | --- |
//! | 一次 agent run | `invoke_agent <agent>` | — |
//! | 一轮 | `kiana.session.turn` | `kiana.session.turns`、TTFT/TTFM 直方图 |
//! | 一次模型请求 | `chat <model>` | API 延迟、token、cost |
//! | 一个 SSE 事件 | span event `sse.<type>` | `kiana.api.sse.events` |
//! | 一次工具调用 | `execute_tool <tool>` | 工具计数/延迟（按 status/kind） |
//! | 压缩 | `kiana.session.compaction` | 压缩计数/延迟 |
//! | hook | `kiana.hook.run` | hook 计数/延迟 |
//! | 启动阶段 | `kiana.session.startup` | 阶段延迟 |
//!
//! # 隐私与基数
//!
//! - 内容捕获默认关闭（[`ContentCapture`]，环境变量
//!   `OTEL_INSTRUMENTATION_GENAI_CAPTURE_MESSAGE_CONTENT=true` 才打开）；
//! - **指标标签**只放低基数/脱敏值：工具名只出现在 span 属性
//!   （`gen_ai.tool.name`），指标用 `tool.kind` 三分类；hook 指标只放 hook event；
//! - 关闭捕获时 prompt / tool 参数/结果不会写进任何 span 属性或事件。
//!
//! # 生命周期
//!
//! `SessionTelemetry` 内部持有一个遥测 context（默认内存实现，可注入）。span 采用
//! 「先启动、后收尾」的显式句柄 [`SessionSpan`]：`start_*` 返回句柄，异步操作结束后
//! `finish().await` 结算；`Drop` 时也会发送收尾信号（但不等待）。这样 agent 主流程不会被
//! 遥测阻塞，也不会留下未结算的 span。
//!
//! `flush()` 把内部记录（若有内存 store）转交给可选的 [`OtlpExporter`] 并导出；导出失败
//! 只体现在 [`ExportOutcome`] 里，不影响调用方。

mod content;
mod gen_ai;
mod lifecycle;
mod records;
pub mod runtime_metrics;
mod timing;
mod turn;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use kiana_ai::types::Usage;
use kiana_telemetry::metrics::DropReason;
use kiana_telemetry::names;
use kiana_telemetry::otel::{
    ExportOutcome, LogRecord, OtlpExporter, OtlpSignal, SeverityNumber, derive_span_id,
    derive_trace_id, log_record_with_severity,
};
use kiana_telemetry::{
    AttributeValue, ContentCapture, InMemoryTelemetryContext, SpanAttributes, SpanOptions,
    SpanStatus, StatusError, TelemetryContext, TelemetryContextExt, TelemetryError,
    TelemetryMetrics, TelemetrySpan, TraceQuery,
};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::run_collector::ToolStatus;

/// 一次 API 调用的埋点输入。
#[derive(Debug, Clone, PartialEq)]
pub struct ApiCallRecord {
    /// provider id。
    pub provider: String,
    /// 请求的模型 id。
    pub model: String,
    /// provider 实际返回的模型 id。
    pub response_model: Option<String>,
    /// 请求耗时（毫秒）。
    pub duration_ms: f64,
    /// 首 token 延迟（毫秒）。
    pub ttft_ms: Option<f64>,
    /// 首个有意义 token 延迟（毫秒）。
    pub ttfm_ms: Option<f64>,
    /// token 用量。
    pub usage: Usage,
    /// 费用来源（`canonical` / `user_declared` / `provider_reported`）。
    pub cost_source: Option<String>,
    /// stop reason 文本。
    pub stop_reason: Option<String>,
    /// 失败类型。
    pub error_type: Option<String>,
    /// 失败原文（写入状态说明前会脱敏、压缩空白并截断）。
    pub error_message: Option<String>,
}

/// 一次工具调用的埋点输入。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCallRecord {
    /// 工具名（只进 span 属性）。
    pub tool_name: String,
    /// tool call id（进 span 属性）。
    pub tool_call_id: String,
    /// 终态。
    pub status: ToolStatus,
    /// 耗时（毫秒）。
    pub duration_ms: f64,
    /// 错误类型。
    pub error_type: Option<String>,
}

/// 一次压缩的埋点输入。
#[derive(Debug, Clone, PartialEq)]
pub struct CompactionRecord {
    /// 触发方式（`auto` / `manual` / `overflow`）。
    pub trigger: String,
    /// 耗时（毫秒）。
    pub duration_ms: f64,
    /// 压缩前 token。
    pub input_tokens: u64,
    /// 压缩后 token。
    pub output_tokens: u64,
    /// 结果（`ok` / `error` / `skipped`）。
    pub outcome: String,
}

/// 一次 hook 执行的埋点输入。
#[derive(Debug, Clone, PartialEq)]
pub struct HookRunRecord {
    /// hook 事件（`PreToolUse` 等；低基数）。
    pub hook_event: String,
    /// hook 名/脚本名（只进 span 属性）。
    pub hook_name: Option<String>,
    /// 耗时（毫秒）。
    pub duration_ms: f64,
    /// 结果（`allow` / `deny` / `error` / `noop`）。
    pub outcome: String,
}

/// 一轮的耗时跟踪器。
#[derive(Debug, Clone)]
pub struct TurnTracker {
    started: std::time::Instant,
    first_token: Option<std::time::Instant>,
    first_meaningful_token: Option<std::time::Instant>,
}

impl Default for TurnTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl TurnTracker {
    /// 开始计时。
    pub fn new() -> Self {
        TurnTracker {
            started: std::time::Instant::now(),
            first_token: None,
            first_meaningful_token: None,
        }
    }

    /// 记录一个流事件；`meaningful` 表示非 thinking/非空文本增量。
    pub fn record_token(&mut self, meaningful: bool) {
        let now = std::time::Instant::now();
        self.first_token.get_or_insert(now);
        if meaningful {
            self.first_meaningful_token.get_or_insert(now);
        }
    }

    /// TTFT（毫秒）。
    pub fn ttft_ms(&self) -> Option<f64> {
        self.first_token
            .map(|instant| instant.duration_since(self.started).as_secs_f64() * 1_000.0)
    }

    /// TTFM（毫秒）。
    pub fn ttfm_ms(&self) -> Option<f64> {
        self.first_meaningful_token
            .map(|instant| instant.duration_since(self.started).as_secs_f64() * 1_000.0)
    }

    /// 整轮耗时（毫秒）。
    pub fn elapsed_ms(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1_000.0
    }
}

/// 一个打开的 session span。
pub struct SessionSpan {
    span: Arc<dyn TelemetrySpan>,
    finish: Option<oneshot::Sender<()>>,
    join: Option<JoinHandle<()>>,
    completed: bool,
    shift: Option<Arc<timing::TimeShiftState>>,
}

impl std::fmt::Debug for SessionSpan {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionSpan")
            .field("span", &"<telemetry span>")
            .finish()
    }
}

impl SessionSpan {
    /// 底层 span 句柄。
    pub fn span(&self) -> &Arc<dyn TelemetrySpan> {
        &self.span
    }

    /// 在同一个 trace 下启动子 span。
    pub async fn start_child(
        &self,
        name: impl Into<String>,
        attributes: SpanAttributes,
    ) -> Result<SessionSpan, TelemetryError> {
        let context: Arc<dyn TelemetryContext> = self.span.clone();
        start_span_on(context, name.into(), attributes).await
    }

    /// 同步标记 span 因取消或进程退出而未完成即关闭。
    pub fn mark_interrupted(&self) {
        let mut attributes = SpanAttributes::new();
        attributes.insert(
            "kiana.span.interrupted".into(),
            AttributeValue::Boolean(true),
        );
        self.span.set_attributes(attributes);
        self.span.set_status(SpanStatus::Error {
            error: Some(StatusError {
                name: "interrupted".into(),
                message: "span closed before completion".into(),
            }),
        });
    }

    /// 标记中断并结算 span。
    pub async fn finish_interrupted(mut self) {
        self.mark_interrupted();
        self.finish_inner().await;
    }

    /// 标记 span 失败并结算。
    pub async fn finish_with_error(mut self, error_type: &str, message: &str) {
        self.span.set_status(SpanStatus::Error {
            error: Some(StatusError {
                name: error_type.to_string(),
                message: message.to_string(),
            }),
        });
        self.finish_inner().await;
    }

    /// 结算 span（等待记录完成）。
    pub async fn finish(mut self) {
        self.finish_inner().await;
    }

    async fn finish_inner(&mut self) {
        self.completed = true;
        if let Some(shift) = &self.shift {
            shift.mark_settled();
        }
        if let Some(sender) = self.finish.take() {
            let _ = sender.send(());
        }
        if let Some(join) = self.join.take() {
            let _ = join.await;
        }
    }
}

impl Drop for SessionSpan {
    fn drop(&mut self) {
        if !self.completed {
            self.mark_interrupted();
        }
        if let Some(sender) = self.finish.take() {
            let _ = sender.send(());
        }
    }
}

async fn start_span_on(
    context: Arc<dyn TelemetryContext>,
    name: String,
    attributes: SpanAttributes,
) -> Result<SessionSpan, TelemetryError> {
    let options = SpanOptions {
        name,
        attributes: Some(attributes),
        links: None,
    };
    let shift = timing::current_time_window();
    let task_shift = shift.clone();
    let (span_tx, span_rx) = oneshot::channel();
    let (finish_tx, finish_rx) = oneshot::channel::<()>();
    let join = tokio::spawn(async move {
        let run = context.start_span_typed(options, move |span| {
            Box::pin(async move {
                let _ = span_tx.send(span);
                let _ = finish_rx.await;
            })
        });
        let _ = timing::in_time_window(task_shift, run).await;
    });
    let span = span_rx
        .await
        .map_err(|_| TelemetryError::new("session span task terminated before start"))?;
    Ok(SessionSpan {
        span,
        finish: Some(finish_tx),
        join: Some(join),
        completed: false,
        shift,
    })
}

async fn start_span_on_parent(
    parent: Arc<dyn TelemetrySpan>,
    name: String,
    attributes: SpanAttributes,
) -> Result<SessionSpan, TelemetryError> {
    let context: Arc<dyn TelemetryContext> = parent;
    start_span_on(context, name, attributes).await
}

/// 类型化会话遥测。
pub struct SessionTelemetry {
    context: Arc<dyn TelemetryContext>,
    memory: Option<Arc<InMemoryTelemetryContext>>,
    exporter: Option<Arc<OtlpExporter>>,
    capture: ContentCapture,
    capture_overridden: bool,
    export_lock: Arc<tokio::sync::Mutex<()>>,
    /// 当前 agent run 的根 span（chat/tool/turn 等子 span 的父上下文）。
    active_root: Mutex<Option<Arc<dyn TelemetrySpan>>>,
    /// 当前 turn 的 span（优先于根 span 作为父上下文）。
    active_turn: Mutex<Option<Arc<dyn TelemetrySpan>>>,
    /// 子代理遥测的父 span（父会话当前的 turn 或 run）；顶层会话为 `None`。
    /// 新 span 的父上下文依次取 turn、run、这个父 span。
    parent_span: Mutex<Option<Arc<dyn TelemetrySpan>>>,
    /// 当前会话编号；写到每个 span 的 `gen_ai.conversation.id`。
    conversation_id: Mutex<Option<String>>,
    /// 子代理会话的父会话编号（写 `kiana.conversation.parent_id`）；顶层会话为 `None`。
    parent_conversation_id: Mutex<Option<String>>,
    /// Work 请求的工单编号与运行编号；普通会话为 `None`，不写工单属性。
    work_context: Mutex<Option<(String, String)>>,
    /// 当前 run 的 W3C trace context（bash `TRACEPARENT`、日志关联）。
    trace_context: Mutex<Option<kiana_telemetry::w3c::TraceContext>>,
    pub(crate) lifecycle: Mutex<lifecycle::LifecycleState>,
    /// Shares the default memory context or buffers logs for a custom context.
    log_buffer: InMemoryTelemetryContext,
    /// 运行时性能指标（Kiana 自身耗时、空闲 CPU、摘要缓存）。
    runtime_metrics: Mutex<runtime_metrics::RuntimeMetricsState>,
}

/// 为直接构造的遥测生成一个非空会话编号；Core 创建后会覆盖成真实 session id。
fn next_conversation_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("kiana-{}-{nanos:x}-{sequence:x}", std::process::id())
}

impl std::fmt::Debug for SessionTelemetry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionTelemetry")
            .field("capture_content", &self.capture.is_enabled())
            .field("has_exporter", &self.exporter.is_some())
            .finish()
    }
}

impl Default for SessionTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionTelemetry {
    /// 新建：内存 context + 环境变量决定的内容捕获开关。
    pub fn new() -> Self {
        let memory = Arc::new(InMemoryTelemetryContext::with_clock(Arc::new(
            timing::BackfillClock,
        )));
        SessionTelemetry {
            context: memory.clone(),
            memory: Some(memory.clone()),
            exporter: None,
            capture: ContentCapture::from_env(),
            capture_overridden: false,
            export_lock: Arc::new(tokio::sync::Mutex::new(())),
            active_root: Mutex::new(None),
            active_turn: Mutex::new(None),
            parent_span: Mutex::new(None),
            conversation_id: Mutex::new(Some(next_conversation_id())),
            parent_conversation_id: Mutex::new(None),
            work_context: Mutex::new(None),
            trace_context: Mutex::new(None),
            lifecycle: Mutex::new(lifecycle::LifecycleState::default()),
            log_buffer: memory.as_ref().clone(),
            runtime_metrics: Mutex::new(runtime_metrics::RuntimeMetricsState::default()),
        }
    }

    /// 注入自定义 context（例如生产环境的 OTel 适配器）。
    pub fn with_context(context: Arc<dyn TelemetryContext>) -> Self {
        SessionTelemetry {
            context,
            memory: None,
            exporter: None,
            capture: ContentCapture::from_env(),
            capture_overridden: false,
            export_lock: Arc::new(tokio::sync::Mutex::new(())),
            active_root: Mutex::new(None),
            active_turn: Mutex::new(None),
            parent_span: Mutex::new(None),
            conversation_id: Mutex::new(Some(next_conversation_id())),
            parent_conversation_id: Mutex::new(None),
            work_context: Mutex::new(None),
            trace_context: Mutex::new(None),
            lifecycle: Mutex::new(lifecycle::LifecycleState::default()),
            log_buffer: InMemoryTelemetryContext::new(),
            runtime_metrics: Mutex::new(runtime_metrics::RuntimeMetricsState::default()),
        }
    }

    /// 设置内容捕获（测试或显式开启）。
    pub fn with_capture(mut self, capture: ContentCapture) -> Self {
        self.capture = capture;
        self.capture_overridden = true;
        self
    }

    /// 设置 OTLP 导出器；`flush` 时使用。
    pub fn with_exporter(mut self, exporter: Arc<OtlpExporter>) -> Self {
        if !self.capture_overridden {
            self.capture = exporter.content_capture();
        }
        self.log_buffer.bind_exporter(exporter.clone());
        self.exporter = Some(exporter);
        self
    }

    /// Configured signals only. No endpoint, authentication or content is
    /// exposed, and this does not imply that any upload has succeeded.
    pub fn export_signals(&self) -> Vec<&'static str> {
        let Some(exporter) = &self.exporter else {
            return Vec::new();
        };
        kiana_telemetry::otel::OtlpSignal::ALL
            .into_iter()
            .filter(|signal| exporter.signal_config(*signal).enabled)
            .map(|signal| signal.as_str())
            .collect()
    }

    /// 内容捕获是否开启。
    pub fn capture_content(&self) -> bool {
        self.capture.is_enabled()
    }

    /// 内容捕获的字符上限。
    pub fn content_capture_max_chars(&self) -> usize {
        self.capture.max_chars()
    }

    /// 设置会话编号（Core 创建后覆盖成真实 session id）。
    pub fn set_conversation_id(&self, conversation_id: impl Into<String>) {
        *self
            .conversation_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(conversation_id.into());
    }

    /// 当前会话编号。
    pub fn conversation_id(&self) -> Option<String> {
        self.conversation_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn parent_conversation_id(&self) -> Option<String> {
        self.parent_conversation_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 设置 Work 请求的工单编号与运行编号；普通会话不调用，因此不写工单属性。
    pub fn set_work_context(&self, work_id: impl Into<String>, run_id: impl Into<String>) {
        *self
            .work_context
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((work_id.into(), run_id.into()));
    }

    fn work_context(&self) -> Option<(String, String)> {
        self.work_context
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 为子代理派生一份遥测：共享底层记录/导出/内容捕获，使用自己的会话编号并写父会话
    /// 编号；新 span 挂在父会话当前 turn（或 run）下，因此落在同一条 trace 里。
    pub fn child(
        &self,
        conversation_id: impl Into<String>,
        parent_conversation_id: impl Into<String>,
    ) -> Arc<Self> {
        let parent_span = self.active_parent();
        Arc::new(SessionTelemetry {
            context: self.context.clone(),
            memory: self.memory.clone(),
            exporter: self.exporter.clone(),
            capture: self.capture,
            capture_overridden: self.capture_overridden,
            export_lock: self.export_lock.clone(),
            active_root: Mutex::new(None),
            active_turn: Mutex::new(None),
            parent_span: Mutex::new(parent_span),
            conversation_id: Mutex::new(Some(conversation_id.into())),
            parent_conversation_id: Mutex::new(Some(parent_conversation_id.into())),
            work_context: Mutex::new(None),
            trace_context: Mutex::new(None),
            lifecycle: Mutex::new(lifecycle::LifecycleState::default()),
            log_buffer: self.log_buffer.clone(),
            runtime_metrics: Mutex::new(runtime_metrics::RuntimeMetricsState::default()),
        })
    }

    /// 底层 context。
    pub fn context(&self) -> Arc<dyn TelemetryContext> {
        self.context.clone()
    }

    /// 内部内存 store（若使用默认构造）。
    pub fn memory(&self) -> Option<&Arc<InMemoryTelemetryContext>> {
        self.memory.as_ref()
    }

    /// 启动根 span（`invoke_agent`）。
    pub async fn begin_agent_run(
        &self,
        agent_name: impl Into<String>,
    ) -> Result<SessionSpan, TelemetryError> {
        let agent_name = agent_name.into();
        let attributes = gen_ai::invoke_agent_attributes(&agent_name);
        let span = self
            .start_session_span(format!("invoke_agent {agent_name}"), attributes)
            .await?;
        *self
            .active_root
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(span.span().clone());
        *self
            .active_turn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        let id = span.span().span_context_id();
        let derived = if id.trace_id.is_empty() || id.span_id.is_empty() {
            None
        } else {
            kiana_telemetry::w3c::TraceId::from_hex(&derive_trace_id(&id.trace_id)).zip(
                kiana_telemetry::w3c::SpanId::from_hex(&derive_span_id(&id.span_id)),
            )
        };
        *self
            .trace_context
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(match derived {
            Some((trace_id, span_id)) => kiana_telemetry::w3c::TraceContext {
                traceparent: kiana_telemetry::w3c::TraceParent {
                    version: 0,
                    trace_id,
                    span_id,
                    flags: 1,
                },
                tracestate: None,
            },
            None => kiana_telemetry::w3c::TraceContext::new_root(),
        });
        Ok(span)
    }

    /// 记录一轮的开始（span 名 `kiana.session.turn`）。
    pub async fn begin_turn(
        &self,
        turn_index: u64,
        model: &str,
    ) -> Result<SessionSpan, TelemetryError> {
        let attributes = gen_ai::turn_attributes(turn_index, model);
        let span = self
            .start_session_span(format!("kiana.session.turn {turn_index}"), attributes)
            .await?;
        *self
            .active_turn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(span.span().clone());
        Ok(span)
    }

    /// 结束当前 turn（清空 turn 父引用，下一次 span 回到 root）。
    pub fn end_turn(&self) {
        *self
            .active_turn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    /// W3C context for the run root, using the same IDs as its exported span.
    pub fn current_trace_context(&self) -> Option<kiana_telemetry::w3c::TraceContext> {
        if let Some(tool_context) = self.tool_trace_context() {
            return Some(tool_context);
        }
        self.trace_context
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 当前 span 父上下文：优先 turn，其次 agent run 根，最后是子代理继承的父 span；
    /// 都没有时用内存 context。
    fn active_parent(&self) -> Option<Arc<dyn TelemetrySpan>> {
        self.active_turn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .or_else(|| {
                self.active_root
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone()
            })
            .or_else(|| {
                self.parent_span
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone()
            })
    }

    /// 往 span 属性里注入会话编号、父会话编号（仅子代理）和 Work 工单编号（仅 Work 请求）。
    fn inject_context_attributes(&self, attributes: &mut SpanAttributes) {
        let conversation_id = self.conversation_id();
        let parent_conversation_id = self.parent_conversation_id();
        let work = self.work_context();
        gen_ai::insert_context_attributes(
            attributes,
            conversation_id.as_deref(),
            parent_conversation_id.as_deref(),
            work.as_ref()
                .map(|(work_id, run_id)| (work_id.as_str(), run_id.as_str())),
        );
    }

    /// 以当前 turn/run 为父启动 span；没有活动 run 时是根 span。
    pub(crate) async fn start_session_span(
        &self,
        name: String,
        mut attributes: SpanAttributes,
    ) -> Result<SessionSpan, TelemetryError> {
        self.inject_context_attributes(&mut attributes);
        match self.active_parent() {
            Some(parent) => start_span_on_parent(parent, name, attributes).await,
            None => start_span_on(self.context.clone(), name, attributes).await,
        }
    }

    /// 结束当前 agent run：清空根/轮 span 的父引用（之后的 span 回到独立 root）。
    pub fn end_agent_run(&self) {
        *self
            .active_turn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *self
            .active_root
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *self
            .trace_context
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        self.clear_open_state();
    }

    /// Record a structured log with the current turn or run span as its parent.
    pub fn record_log(
        &self,
        severity: SeverityNumber,
        severity_text: &str,
        body: impl Into<String>,
        mut attributes: SpanAttributes,
    ) {
        let parent = self.active_parent().map(|span| span.span_context_id());
        let trace_id = parent
            .as_ref()
            .filter(|id| !id.trace_id.is_empty())
            .map(|id| derive_trace_id(&id.trace_id));
        let span_id = parent
            .as_ref()
            .filter(|id| !id.span_id.is_empty())
            .map(|id| derive_span_id(&id.span_id));
        self.capture.filter_attributes(&mut attributes);
        let body = self.capture.is_enabled().then(|| {
            let mut body = body.into();
            if let Some((prefix, true)) = self.capture.capture(&body) {
                body.truncate(prefix.len());
                attributes.insert("truncated".into(), AttributeValue::Boolean(true));
            }
            body
        });
        self.log_buffer.record_log(log_record_with_severity(
            severity,
            severity_text,
            body,
            kiana_telemetry::otel::attributes(&attributes),
            trace_id,
            span_id,
        ));
    }

    /// Snapshot the pending logs for diagnostics.
    pub fn recorded_logs(&self) -> Vec<LogRecord> {
        self.log_buffer.get_logs()
    }

    fn metrics(&self) -> Option<Arc<dyn TelemetryMetrics>> {
        self.context.metrics()
    }

    pub(crate) fn record_histogram(
        &self,
        name: &str,
        unit: &str,
        value: f64,
        attributes: SpanAttributes,
    ) {
        let Some(metrics) = self.metrics() else {
            return;
        };
        let histogram = metrics.histogram(
            name,
            Some(kiana_telemetry::metrics::HistogramOptions {
                instrument: kiana_telemetry::metrics::InstrumentOptions {
                    description: None,
                    unit: Some(unit.to_string()),
                },
                boundaries: None,
            }),
        );
        histogram.record(value, Some(attributes), None);
    }

    pub(crate) fn record_counter(&self, name: &str, value: f64, attributes: SpanAttributes) {
        let Some(metrics) = self.metrics() else {
            return;
        };
        let counter = metrics.counter(
            name,
            Some(kiana_telemetry::metrics::InstrumentOptions {
                description: None,
                unit: None,
            }),
        );
        counter.add(value, Some(attributes));
    }

    /// 记录一轮的 TTFT/TTFM 与总耗时。
    pub async fn record_turn(
        &self,
        turn_index: u64,
        tracker: &TurnTracker,
        stop_reason: &str,
    ) -> Result<(), TelemetryError> {
        let turn = self.begin_turn(turn_index, "").await?;
        self.finish_turn(Some(turn), tracker, Some(stop_reason))
            .await;
        Ok(())
    }

    /// 记录一次 API 调用（无已打开 span 时按 duration 回填窗口收尾）。
    pub async fn record_api_call(&self, record: &ApiCallRecord) -> Result<(), TelemetryError> {
        self.finish_api_call(record).await;
        Ok(())
    }

    /// 清理错误原文（脱敏、压缩空白、截断）后作为状态说明。
    pub fn scrub_error_message(&self, message: &str) -> String {
        kiana_telemetry::error_class::sanitize_error_message(&self.capture, message)
    }

    /// 记录一次重试：事件挂在当前打开的模型调用 span 上（没有则挂根 span），并记指标。
    pub fn record_retry_event(&self, event: &kiana_telemetry::error_class::RetryEvent) {
        let span = lifecycle::lock_state(&self.lifecycle)
            .open_models
            .back()
            .map(|open| Arc::clone(open.span.span()))
            .or_else(|| self.active_parent());
        let mut attributes = SpanAttributes::new();
        attributes.insert(
            "kiana.retry.attempt".into(),
            AttributeValue::Number(event.attempt as f64),
        );
        attributes.insert(
            "kiana.retry.reason".into(),
            AttributeValue::String(event.reason.clone()),
        );
        attributes.insert(
            "kiana.retry.delay_ms".into(),
            AttributeValue::Number(event.delay_ms as f64),
        );
        attributes.insert(
            "kiana.retry.model_switched".into(),
            AttributeValue::Boolean(event.model_switched),
        );
        if let Some(span) = &span {
            span.add_event("kiana.api.retry", Some(attributes.clone()));
        }
        let mut metric_attributes = SpanAttributes::new();
        metric_attributes.insert(
            "reason".into(),
            AttributeValue::String(event.reason.clone()),
        );
        metric_attributes.insert(
            "model_switched".into(),
            AttributeValue::String(event.model_switched.to_string()),
        );
        self.record_counter(names::API_RETRIES, 1.0, metric_attributes);
        self.record_log(
            SeverityNumber::Info,
            "INFO",
            format!(
                "api retry attempt={} reason={} delay_ms={} model_switched={}",
                event.attempt, event.reason, event.delay_ms, event.model_switched
            ),
            attributes,
        );
    }

    /// 记录一个 SSE 事件（span event + 计数）。`event_type` 必须是有界类别。
    pub fn record_sse_event(&self, span: Option<&SessionSpan>, event_type: &str) {
        self.record_sse_event_on(span.map(|span| &**span.span()), event_type);
    }

    /// 把 SSE 事件挂到当前打开的模型调用 span 上（没有打开 span 时只记计数）。
    pub fn record_sse_event_current(&self, event_type: &str) {
        let span = lifecycle::lock_state(&self.lifecycle)
            .open_models
            .back()
            .map(|open| Arc::clone(open.span.span()));
        self.record_sse_event_on(span.as_deref(), event_type);
    }

    fn record_sse_event_on(
        &self,
        span: Option<&dyn kiana_telemetry::TelemetrySpan>,
        event_type: &str,
    ) {
        let mut attributes = SpanAttributes::new();
        attributes.insert(
            "event.type".into(),
            AttributeValue::String(event_type.to_string()),
        );
        self.record_counter(names::SSE_EVENTS, 1.0, attributes.clone());
        if let Some(span) = span {
            span.add_event(&format!("sse.{event_type}"), Some(attributes));
        }
    }

    /// 记录一次工具调用（无已打开 span 时按 duration 回填窗口收尾）。
    pub async fn record_tool_call(&self, record: &ToolCallRecord) -> Result<(), TelemetryError> {
        self.finish_tool_call(record).await;
        Ok(())
    }

    /// 记录一次压缩（指定窗口版本可精确回填起止时间）。
    pub async fn record_compaction(&self, record: &CompactionRecord) -> Result<(), TelemetryError> {
        let end_ms = lifecycle::epoch_ms_now();
        self.record_compaction_between(record, end_ms - record.duration_ms.max(0.0), end_ms)
            .await
    }

    /// 记录一次 hook 执行。hook 名只进 span 属性，指标只带事件名。
    pub async fn record_hook_run(&self, record: &HookRunRecord) -> Result<(), TelemetryError> {
        let end_ms = lifecycle::epoch_ms_now();
        self.record_hook_run_between(record, end_ms - record.duration_ms.max(0.0), end_ms)
            .await
    }

    /// 记录启动阶段耗时。
    pub async fn record_startup_phase(
        &self,
        phase: &str,
        duration_ms: f64,
    ) -> Result<(), TelemetryError> {
        let end_ms = lifecycle::epoch_ms_now();
        self.record_startup_phase_between(phase, end_ms - duration_ms.max(0.0), end_ms)
            .await
    }

    /// 把 prompt / 工具参数写进 span——**只有捕获开启时才会写入**。
    pub fn set_content_attributes(
        &self,
        span: &SessionSpan,
        prompt: Option<&str>,
        tool_arguments: Option<&str>,
    ) {
        if !self.capture.is_enabled() {
            return;
        }
        let mut attributes = SpanAttributes::new();
        for (key, content) in [
            (gen_ai::INPUT_MESSAGES, prompt),
            (gen_ai::TOOL_CALL_ARGUMENTS, tool_arguments),
        ] {
            if let Some((content, truncated)) =
                content.and_then(|value| self.capture.capture(value))
            {
                attributes.insert(key.into(), AttributeValue::String(content.to_owned()));
                if truncated {
                    attributes.insert("truncated".into(), AttributeValue::Boolean(true));
                }
            }
        }
        if !attributes.is_empty() {
            span.span().set_attributes(attributes);
        }
    }

    /// 收集内部记录的全部已结算 span（仅默认内存 context 可用）。
    pub async fn recorded_spans(&self) -> Vec<kiana_telemetry::index::StoredSpan> {
        let Some(memory) = &self.memory else {
            return Vec::new();
        };
        let page = match memory
            .find_traces(Some(TraceQuery {
                limit: Some(100),
                ..TraceQuery::default()
            }))
            .await
        {
            Ok(page) => page,
            Err(_) => return Vec::new(),
        };
        page.traces
            .into_iter()
            .flat_map(|trace| trace.spans)
            .collect()
    }

    /// Drain pending telemetry into the exporter and flush it.
    pub async fn flush(&self) -> ExportOutcome {
        let Some(exporter) = &self.exporter else {
            return ExportOutcome::default();
        };
        let _flush = self.export_lock.lock().await;
        if let Some(memory) = &self.memory {
            for mut span in memory.drain_spans() {
                self.capture.filter_attributes(&mut span.attributes);
                for event in &mut span.events {
                    self.capture.filter_attributes(&mut event.attributes);
                }
                for link in &mut span.links {
                    if let Some(attributes) = &mut link.attributes {
                        self.capture.filter_attributes(attributes);
                    }
                }
                exporter.try_enqueue_span(span);
            }
            exporter.enqueue_metrics(memory.drain_metrics());
        }
        exporter.enqueue_logs(self.log_buffer.drain_logs());
        exporter.flush().await
    }

    #[doc(hidden)]
    pub async fn export_tick(&self) {
        self.flush().await;
    }

    /// Drive periodic exports on the caller's runtime until cancellation.
    /// The first tick runs after one full configured interval.
    pub async fn run_export_loop(&self, cancellation: &CancellationToken) {
        let Some(exporter) = &self.exporter else {
            return;
        };
        let period = exporter.export_interval();
        let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = cancellation.cancelled() => break,
                _ = async {
                    interval.tick().await;
                    self.export_tick().await;
                } => {}
            }
        }

        if let Some(memory) = &self.memory {
            exporter.note_dropped(
                OtlpSignal::Traces,
                DropReason::Cancelled,
                memory.drain_spans().len(),
            );
            exporter.note_dropped(
                OtlpSignal::Metrics,
                DropReason::Cancelled,
                memory.drain_metrics().len(),
            );
        }
        exporter.note_dropped(
            OtlpSignal::Logs,
            DropReason::Cancelled,
            self.log_buffer.drain_logs().len(),
        );
        exporter.discard_pending();
    }
}

#[cfg(test)]
mod tests;
