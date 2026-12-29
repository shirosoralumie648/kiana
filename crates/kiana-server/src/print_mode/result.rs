//! Builds print-mode result records and classifies terminal outcomes.

mod invocation;

pub(super) use invocation::InvocationBoundary;
use invocation::{current_assistant_text, refusal_content_blocks};
use std::sync::Arc;

use kiana_agent_core::budget::{BudgetSnapshot, BudgetStopReason};
use kiana_ai::types::{AssistantContentBlock, StopReason};
use kiana_protocol::ProtocolErrorCode;
use kiana_protocol::result::{
    BudgetKind, CiExitCode, PermissionDenial, ProtocolStopReason, ResultBudget,
    ResultErrorCategory, ResultObject, ResultSubtype, ResultUsage,
};
use kiana_session::agent_session::{STRUCTURED_OUTPUT_MAX_ATTEMPTS, SessionStats};
use tokio_util::sync::CancellationToken;

use super::{PrintErrorSink, PrintSession, RawStdout, lock};

pub(super) fn last_stop_reason(session: &super::AgentSessionPrintSession) -> Option<StopReason> {
    use kiana_agent_core::AgentMessage;
    use kiana_ai::types::Message;
    session.0.last_invocation_stop_reason().or_else(|| {
        session
            .messages()
            .iter()
            .rev()
            .find(|message| message.role() == "assistant")
            .and_then(|message| match message {
                AgentMessage::Standard(Message::Assistant(assistant)) => {
                    Some(assistant.stop_reason)
                }
                AgentMessage::Custom(object) => {
                    serde_json::from_value(object.get("stopReason")?.clone()).ok()
                }
                _ => None,
            })
    })
}

#[derive(Default)]
pub(super) struct ResultContext {
    pub(super) query_id: Option<String>,
    pub(super) duration_ms: Option<u64>,
    pub(super) extended_fields: bool,
}

pub(super) fn panel_result(
    session_id: String,
    output: String,
    query_id: Option<String>,
) -> ResultObject {
    ResultObject {
        subtype: ResultSubtype::Success,
        content_blocks: None,
        result: output,
        session_id,
        num_turns: 0,
        total_cost_usd: 0.0,
        usage: ResultUsage::default(),
        stop_reason: None,
        permission_denials: Vec::new(),
        structured_output: None,
        budget: None,
        error_code: None,
        error_category: None,
        exit_code: None,
        duration_ms: None,
        query_id,
    }
}

pub(super) fn extract_structured_output(
    text: &str,
    schema: &serde_json::Value,
) -> Option<serde_json::Value> {
    let trimmed = kiana_json::js_trim(text);
    let candidate = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|rest| rest.strip_suffix("```"))
        .map(kiana_json::js_trim)
        .unwrap_or(trimmed);
    let value = kiana_json::parse_native(candidate).ok()?;
    if !(value.is_object() || value.is_array()) {
        return None;
    }
    kiana_ai::utils::validation::check_json_schema(schema, &value).then_some(value)
}

pub(super) struct InvocationBaseline(pub(super) SessionStats);

impl InvocationBaseline {
    pub(super) fn result(
        self,
        session: &dyn PrintSession,
        terminal: InvocationTerminal,
        subtype: ResultSubtype,
        context: ResultContext,
    ) -> ResultObject {
        let after = session.session_stats();
        let before = self.0;
        let cost = finite_or_zero(after.cost - before.cost);
        let count = |after, before| finite_or_zero(after - before) as u64;
        let usage = ResultUsage {
            input: count(after.tokens.input, before.tokens.input),
            output: count(after.tokens.output, before.tokens.output),
            cache_read: count(after.tokens.cache_read, before.tokens.cache_read),
            cache_write: count(after.tokens.cache_write, before.tokens.cache_write),
            total_tokens: count(after.tokens.total, before.tokens.total),
            cost,
        };
        let mut permission_denials = Vec::new();
        for denial in session.permission_denials() {
            if !permission_denials.contains(&denial) {
                permission_denials.push(denial);
            }
        }
        let stop_reason = terminal.stop_reason.map(encode_stop_reason);
        let (error_code, error_category, exit_code) = if context.extended_fields {
            classify_terminal(subtype, stop_reason, &permission_denials)
        } else {
            (None, None, None)
        };
        let result = if terminal.no_answer.is_some() {
            kiana_core::content_retry::no_answer_failure_message(0)
        } else {
            terminal
                .current_assistant
                .as_ref()
                .and_then(current_assistant_text)
                .unwrap_or_default()
        };
        let content_blocks = terminal
            .refused
            .then(|| {
                terminal
                    .current_assistant
                    .as_ref()
                    .and_then(refusal_content_blocks)
            })
            .flatten();
        ResultObject {
            subtype,
            result,
            content_blocks,
            session_id: session.session_id(),
            num_turns: after
                .assistant_messages
                .saturating_sub(before.assistant_messages),
            total_cost_usd: cost,
            usage,
            stop_reason,
            permission_denials,
            structured_output: if subtype == ResultSubtype::Success {
                terminal.structured_output
            } else {
                None
            },
            budget: terminal.budget,
            error_code,
            error_category,
            exit_code,
            duration_ms: context.duration_ms,
            query_id: context.query_id,
        }
    }
}

fn classify_terminal(
    subtype: ResultSubtype,
    stop_reason: Option<ProtocolStopReason>,
    permission_denials: &[PermissionDenial],
) -> (
    Option<ProtocolErrorCode>,
    Option<ResultErrorCategory>,
    Option<CiExitCode>,
) {
    if subtype == ResultSubtype::Success {
        return (None, None, Some(CiExitCode::Success));
    }
    if stop_reason == Some(ProtocolStopReason::Aborted) {
        return (
            Some(ProtocolErrorCode::Cancelled),
            Some(ResultErrorCategory::Interrupted),
            Some(CiExitCode::Interrupted),
        );
    }
    if matches!(
        subtype,
        ResultSubtype::ErrorBudget | ResultSubtype::ErrorMaxStructuredOutputRetries
    ) {
        return (
            None,
            Some(ResultErrorCategory::BudgetOrTimeoutExceeded),
            Some(CiExitCode::BudgetOrTimeoutExceeded),
        );
    }
    if !permission_denials.is_empty() {
        return (
            Some(ProtocolErrorCode::PermissionDenied),
            Some(ResultErrorCategory::PermissionDenied),
            Some(CiExitCode::PermissionDenied),
        );
    }
    (
        None,
        Some(ResultErrorCategory::ExecutionError),
        CiExitCode::from_terminal(subtype, stop_reason),
    )
}

fn finite_or_zero(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

pub(super) struct InvocationTerminal {
    stop_reason: Option<StopReason>,
    budget: Option<ResultBudget>,
    structured_output: Option<serde_json::Value>,
    max_retries: bool,
    interrupted: bool,
    refused: bool,
    current_assistant: Option<kiana_ai::types::AssistantMessage>,
    unverified_message: bool,
    no_answer: Option<kiana_core::content_retry::EmptyReplyKind>,
}

impl InvocationTerminal {
    pub(super) fn read(
        session: &dyn PrintSession,
        interrupt: Option<&CancellationToken>,
        reminders: u32,
        prompt_error: bool,
        per_turn_schema: Option<&serde_json::Value>,
        invocation: &InvocationBoundary,
    ) -> Self {
        let interrupted = interrupt.is_some_and(CancellationToken::is_cancelled)
            || session.permission_interrupted();
        let mut stop_reason = session.last_stop_reason();
        let mut budget = None;
        if interrupted {
            stop_reason = Some(StopReason::Aborted);
        } else {
            let snapshot = session.budget_snapshot();
            if let Some(reason) = snapshot
                .as_ref()
                .and_then(|budget| budget.stop_reason)
                .or_else(|| stop_reason.and_then(decode_budget_stop_reason))
            {
                stop_reason = Some(reason.stop_reason());
                budget = Some(result_budget(session, reason, snapshot.as_ref()));
            }
        }
        let current_assistant = session
            .invocation_assistant()
            .or_else(|| invocation.assistant(session));
        if prompt_error && current_assistant.is_none() && !interrupted && budget.is_none() {
            stop_reason = None;
        }
        let refused = current_assistant
            .as_ref()
            .is_some_and(|assistant| assistant.is_model_refusal());
        let mut no_answer = None;
        if !interrupted && budget.is_none() && stop_reason != Some(StopReason::Aborted) {
            if current_assistant.as_ref().is_some_and(|assistant| {
                assistant.raw_stop_reason.as_deref() == Some("loopDetected")
            }) {
                stop_reason = Some(StopReason::Error);
            } else if !prompt_error && stop_reason == Some(StopReason::Stop) {
                no_answer = current_assistant
                    .as_ref()
                    .and_then(kiana_core::content_retry::classify_empty_reply);
            }
        }
        let structured_output = if refused || (prompt_error && current_assistant.is_none()) {
            None
        } else {
            session.structured_output().or_else(|| {
                per_turn_schema.and_then(|schema| {
                    let text = current_assistant
                        .as_ref()
                        .and_then(current_assistant_text)?;
                    extract_structured_output(&text, schema)
                })
            })
        };
        if structured_output.is_some() {
            no_answer = None;
        }
        let unverified_message = current_assistant.is_none() && structured_output.is_none();
        let max_retries = !refused
            && (session.structured_output_max_retries_exceeded()
                || (reminders == STRUCTURED_OUTPUT_MAX_ATTEMPTS
                    && !prompt_error
                    && structured_output.is_none()
                    && budget.is_none()
                    && !matches!(stop_reason, Some(StopReason::Error | StopReason::Aborted))));
        Self {
            stop_reason,
            budget,
            structured_output,
            max_retries,
            interrupted,
            refused,
            current_assistant,
            unverified_message,
            no_answer,
        }
    }

    pub(super) fn stops_reminders(&self) -> bool {
        self.budget.is_some()
            || self.max_retries
            || self.refused
            || self.unverified_message
            || self.structured_output.is_some()
            || self.no_answer.is_some()
            || matches!(
                self.stop_reason,
                Some(StopReason::Error | StopReason::Aborted)
            )
    }

    pub(super) fn subtype(&self, prompt_error: bool) -> ResultSubtype {
        if self.interrupted {
            ResultSubtype::ErrorDuringExecution
        } else if self.budget.is_some() {
            ResultSubtype::ErrorBudget
        } else if self.max_retries {
            ResultSubtype::ErrorMaxStructuredOutputRetries
        } else if prompt_error
            || self.refused
            || self.unverified_message
            || self.no_answer.is_some()
            || matches!(
                self.stop_reason,
                Some(
                    StopReason::Error
                        | StopReason::Aborted
                        | StopReason::Length
                        | StopReason::Pending
                )
            )
        {
            ResultSubtype::ErrorDuringExecution
        } else {
            ResultSubtype::Success
        }
    }
}

fn encode_stop_reason(reason: StopReason) -> ProtocolStopReason {
    match reason {
        StopReason::Pending => ProtocolStopReason::Pending,
        StopReason::Stop => ProtocolStopReason::Stop,
        StopReason::Length => ProtocolStopReason::Length,
        StopReason::ToolUse => ProtocolStopReason::ToolUse,
        StopReason::Error => ProtocolStopReason::Error,
        StopReason::Aborted => ProtocolStopReason::Aborted,
        StopReason::Deferred => ProtocolStopReason::Deferred,
        StopReason::TurnCapped => ProtocolStopReason::TurnCapped,
        StopReason::TokenCapped => ProtocolStopReason::TokenCapped,
        StopReason::CostCapped => ProtocolStopReason::CostCapped,
        StopReason::TimeCapped => ProtocolStopReason::TimeCapped,
    }
}

fn decode_budget_stop_reason(reason: StopReason) -> Option<BudgetStopReason> {
    match reason {
        StopReason::TurnCapped => Some(BudgetStopReason::TurnCapped),
        StopReason::TokenCapped => Some(BudgetStopReason::TokenCapped),
        StopReason::CostCapped => Some(BudgetStopReason::CostCapped),
        StopReason::TimeCapped => Some(BudgetStopReason::TimeCapped),
        _ => None,
    }
}

fn result_budget(
    session: &dyn PrintSession,
    reason: BudgetStopReason,
    snapshot: Option<&BudgetSnapshot>,
) -> ResultBudget {
    let config = session
        .agent()
        .and_then(|agent| agent.budget())
        .map(|budget| lock(&budget).config().clone());
    let (kind, limit, used) = match reason {
        BudgetStopReason::TurnCapped => (
            BudgetKind::Turn,
            config
                .and_then(|config| config.max_turns)
                .map_or(0.0, |value| value as f64),
            snapshot.map_or(0.0, |snapshot| snapshot.turns as f64),
        ),
        BudgetStopReason::TokenCapped => (
            BudgetKind::Token,
            config
                .and_then(|config| config.max_tokens)
                .map_or(0.0, |value| value as f64),
            snapshot.map_or(0.0, |snapshot| snapshot.tokens as f64),
        ),
        BudgetStopReason::CostCapped => (
            BudgetKind::Cost,
            config
                .and_then(|config| config.max_cost_usd)
                .unwrap_or_default(),
            snapshot.map_or(0.0, |snapshot| snapshot.cost_usd),
        ),
        BudgetStopReason::TimeCapped => (
            BudgetKind::WallClock,
            config
                .and_then(|config| config.max_wall_clock_ms)
                .map_or(0.0, |value| value as f64),
            snapshot.map_or(0.0, |snapshot| snapshot.elapsed_ms as f64),
        ),
    };
    ResultBudget {
        kind,
        limit: finite_or_zero(limit),
        used: finite_or_zero(used),
    }
}

/// 这条消息是不是 loop guard 硬停写下的 assistant 消息。
pub(super) fn is_retained_failure(message: &kiana_agent_core::AgentMessage) -> bool {
    is_loop_guard_stop_message(message)
        || message
            .as_assistant()
            .is_some_and(|assistant| assistant.is_model_refusal())
}

pub(super) fn is_loop_guard_stop_message(message: &kiana_agent_core::AgentMessage) -> bool {
    matches!(
        message,
        kiana_agent_core::AgentMessage::Standard(kiana_ai::types::Message::Assistant(assistant))
            if assistant.raw_stop_reason.as_deref() == Some("loopDetected")
    )
}

/// 标准 assistant 消息的文本分支（TS `assistantMsg.stopReason` 等）。
///
/// 返回退出码：`error`/`aborted` 与 `length` 都是 1（错误/警告写 stderr），正常结束写
/// text 块后返回 0。text 块逐个写出（每块尾随一个 `\n`），非 text 块（如图片）跳过。
pub(super) fn standard_assistant_exit_code(
    assistant: &kiana_ai::types::AssistantMessage,
    io: &Arc<dyn RawStdout>,
    errors: &Arc<dyn PrintErrorSink>,
) -> i32 {
    if kiana_core::content_retry::classify_empty_reply(assistant).is_some() {
        errors.write_line(&kiana_core::content_retry::no_answer_failure_message(0));
        return 1;
    }
    if assistant.is_model_refusal() && assistant.stop_reason != StopReason::Length {
        for block in &assistant.content {
            if let AssistantContentBlock::Text(text) = block {
                io.write_raw(&format!("{}\n", text.text));
            }
        }
        errors.write_line(assistant.error_message.as_deref().unwrap_or("模型明确拒答"));
        return 1;
    }
    match assistant.stop_reason {
        StopReason::Error | StopReason::Aborted => {
            // TS: `errorMessage || `Request ${stopReason}``；空串是 falsy。
            let fallback = if assistant.stop_reason == StopReason::Error {
                "Request error"
            } else {
                "Request aborted"
            };
            let message = match assistant.error_message.as_deref() {
                Some(error_message) if !error_message.is_empty() => error_message,
                _ => fallback,
            };
            use kiana_core::provider_diagnostic as diagnostic;
            if let Some(quota) = diagnostic::kiana_quota_hint(message) {
                errors.write_line(&quota);
            } else if let Some(network) = diagnostic::endpoint_network_hint(message) {
                errors.write_line(&network);
            } else if let Some(mut explained) = diagnostic::classified_request_failure(message) {
                // 上游自己说的原因才能区分“没开通这个模型”和“密钥错了”。仍写成一行，脚本好处理。
                if diagnostic::status_code(message).is_some() {
                    let detail = diagnostic::safe_detail(message);
                    let detail = detail.split_whitespace().collect::<Vec<_>>().join(" ");
                    explained.push_str(&format!("上游原话：{detail}"));
                }
                errors.write_line(&explained);
            } else {
                if let Some(hint) = diagnostic::hint(message) {
                    errors.write_line(&hint);
                }
                errors.write_line(message);
            }
            1
        }
        _ => {
            for content in &assistant.content {
                if let AssistantContentBlock::Text(text) = content {
                    io.write_raw(&format!("{}\n", text.text));
                }
            }
            if assistant.stop_reason == StopReason::Length {
                errors.write_line(
                    "Response was truncated: the model reached its output token limit.",
                );
                return 1;
            }
            // 本地预算 cap 是异常终止（不是模型自然结束）；文本仍照常写出，但退出码
            // 与 `length` 一样为 1，并通过 raw_stop_reason 给出精确预算种类。
            let budget_kind = match assistant.stop_reason {
                StopReason::TurnCapped => Some("turn"),
                StopReason::TokenCapped => Some("token"),
                StopReason::CostCapped => Some("cost"),
                StopReason::TimeCapped => Some("wall-clock"),
                _ => None,
            };
            if let Some(kind) = budget_kind {
                errors.write_line(&format!(
                    "Request stopped: the {kind} budget was exhausted."
                ));
                return 1;
            }
            0
        }
    }
}
