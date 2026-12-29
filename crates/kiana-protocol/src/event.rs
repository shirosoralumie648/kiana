//! Data contracts for headless stream events.
//!
//! The union reads the existing session, agent/turn, tool execution, message update and
//! Work envelopes alongside the 1.0 event types. A future tag retains its complete JSON
//! object. A known tag with an invalid payload is a decoding error.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::control::InitializeResponse;
use crate::error::ErrorInfo;
use crate::result::ResultUsage;

// Keep descriptions on the properties because this struct is flattened into event schemas.
/// Identifies the session associated with a headless output event.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EventContext {
    /// Event timestamp in milliseconds, when available.
    #[serde(alias = "timestampMs", skip_serializing_if = "Option::is_none")]
    pub timestamp_ms: Option<u64>,
    /// Identifier of the subagent run that produced the event, when applicable.
    #[serde(alias = "subagentRunId", skip_serializing_if = "Option::is_none")]
    pub subagent_run_id: Option<String>,
    /// Identifier that associates the event with its originating query, when available.
    #[serde(alias = "queryId", skip_serializing_if = "Option::is_none")]
    pub query_id: Option<String>,
}

// Derive the tagged payloads and use the same tag list to validate the raw catch-all
// in both serde and JSON Schema. A malformed known event cannot use the raw branch.
macro_rules! event_union {
    (
        $(#[$doc:meta])* $name:ident, $unknown:ident, $remote:literal, $serde_path:literal, $schema_path:literal {
            $(
                $(#[$variant_doc:meta])*
                $variant:ident = $tag:literal { $($field:tt)* }
            ),+ $(,)?
        }
    ) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
        #[serde(tag = "type", rename_all_fields = "camelCase")]
        pub enum $name {
            $(
                $(#[$variant_doc])*
                #[serde(rename = $tag)]
                $variant {
                    $($field)*
                    /// 所有事件变体共有的上下文（时间戳、子代理运行和查询标识）。
                    #[serde(flatten)]
                    context: EventContext,
                },
            )+
            /// A future event with its original top-level tag and all original fields.
            #[serde(untagged, serialize_with = $serde_path)]
            #[schemars(schema_with = $schema_path)]
            Unknown {
                /// 未知事件的原始 `type` 标签，原样保留以便重新发出。
                event_type: String,
                /// 未知事件的完整原始 JSON 对象，包含原有全部字段。
                raw: Value,
            },
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let raw = Value::deserialize(deserializer)?;
                // Serde's derived discriminator also accepts numeric variant indices.
                // A JSONL event must have a string tag, including in nested events.
                if raw.get("type").and_then(Value::as_str).is_none() {
                    return Err(serde::de::Error::custom("expected a string event type"));
                }
                $unknown::Wire::deserialize(raw).map_err(serde::de::Error::custom)
            }
        }

        mod $unknown {
            use schemars::{Schema, SchemaGenerator, json_schema};
            use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};

            use super::*;

            const KNOWN_TAGS: &[&str] = &[$($tag),+];

            // Keep Serde's unguarded remote codec private. Deriving JsonSchema lets the
            // wire helper share the same field attributes as the public event enum.
            #[derive(Deserialize, JsonSchema)]
            #[serde(remote = $remote, tag = "type", rename_all_fields = "camelCase")]
            pub(super) enum Wire {
                $(
                    #[serde(rename = $tag)]
                    $variant {
                        $($field)*
                        #[serde(flatten)]
                        context: EventContext,
                    },
                )+
                #[serde(untagged, deserialize_with = "deserialize")]
                Unknown { event_type: String, raw: Value },
            }

            fn deserialize<'de, D: Deserializer<'de>>(
                decoder: D,
            ) -> Result<(String, Value), D::Error> {
                let raw = Value::deserialize(decoder)?;
                let tag = unknown_tag(&raw, KNOWN_TAGS)
                    .ok_or_else(|| de::Error::custom("expected an unknown event type"))?;
                Ok((tag.to_owned(), raw))
            }

            pub(super) fn serialize<S: Serializer>(
                event_type: &str,
                raw: &Value,
                encoder: S,
            ) -> Result<S::Ok, S::Error> {
                if unknown_tag(raw, KNOWN_TAGS) != Some(event_type) {
                    return Err(ser::Error::custom("raw object must carry the unknown event type"));
                }
                raw.serialize(encoder)
            }

            pub(super) fn schema(_: &mut SchemaGenerator) -> Schema {
                json_schema!({
                    "type": "object",
                    "required": ["type"],
                    "properties": { "type": { "type": "string", "not": { "enum": KNOWN_TAGS } } }
                })
            }
        }
    };
}

mod assistant;
mod lifecycle;

pub use assistant::{AssistantDoneReason, AssistantErrorReason, AssistantStreamEvent};
pub use lifecycle::{
    CondensationEvent, CondensationPhase, SubagentEventKind, SummarizationRetrySource, WorkEvent,
    WorkEventKind,
};

fn unknown_tag<'a>(raw: &'a Value, known: &[&str]) -> Option<&'a str> {
    raw.get("type")
        .and_then(Value::as_str)
        .filter(|tag| !known.contains(tag))
}

mod cancel_request_id {
    use serde::ser::SerializeMap;
    use serde::{Deserialize, Deserializer, Serializer, de};
    use serde_json::Map;

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(decoder: D) -> Result<String, D::Error> {
        let fields = Map::deserialize(decoder)?;
        crate::control::request_id(&fields, "request_id")
            .map(str::to_owned)
            .map_err(de::Error::custom)
    }

    pub(super) fn serialize<S: Serializer>(
        request_id: &str,
        encoder: S,
    ) -> Result<S::Ok, S::Error> {
        let mut map = encoder.serialize_map(Some(1))?;
        map.serialize_entry("request_id", request_id)?;
        map.end()
    }
}

event_union! {
    /// A stream event with a top-level `type` discriminator.
    StreamEvent, unknown_stream, "super::StreamEvent", "unknown_stream::serialize", "unknown_stream::schema" {
        /// Reports the negotiated protocol version, capabilities, and limits.
        SystemInit = "system_init" {
            /// 握手时协商的协议版本、能力和限额。
            #[serde(flatten)] initialize: InitializeResponse,
            /// 本次会话的运行时与 session 元数据（工作目录、模型、权限模式等）。
            #[serde(flatten)] metadata: SystemInitMetadata,
        },
        /// Tells the recipient to stop waiting for an outstanding control request.
        ControlCancelRequest = "control_cancel_request" {
            /// 要取消的那条控制请求的 ID；没有匹配的在途请求时接收方应忽略。
            #[serde(flatten, with = "cancel_request_id")]
            #[schemars(with = "crate::control_schema::RequestIdWire")]
            request_id: String,
        },
        /// Identifies the session associated with the stream.
        SessionHeader = "session" {
            /// Version of the session record format, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            version: Option<f64>,
            /// Unique identifier of the session.
            id: String,
            /// ISO 8601 session creation timestamp, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            timestamp: Option<String>,
            /// Working directory at the start of the session, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            cwd: Option<String>,
            /// Path to the source session file when this session was forked.
            #[serde(skip_serializing_if = "Option::is_none")]
            parent_session: Option<String>,
        },
        /// Marks the start of an agent run.
        RunStart = "agent_start" {},
        /// Marks the end of an agent run and reports whether it will retry.
        RunEnd = "agent_end" {
            /// Messages from this run.
            messages: Vec<Value>,
            /// Whether another run will be attempted automatically.
            will_retry: bool,
            /// Structured error for the run, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            error: Option<ErrorInfo>,
        },
        /// Marks that the agent has settled after the run and any retries.
        RunSettled = "agent_settled" {
            /// Whether the run ended because it was aborted.
            aborted: bool,
        },
        /// Marks the start of a turn within an agent run.
        TurnStart = "turn_start" {},
        /// Reports the message and tool results at the end of a turn.
        TurnEnd = "turn_end" {
            /// Message produced during the turn.
            message: Value,
            /// Results of the tool calls made during the turn.
            tool_results: Vec<Value>,
        },
        /// Streams an increment of assistant text.
        TextDelta = "text_delta" {
            /// Newly received assistant text to append.
            delta: String,
        },
        /// Streams an increment of assistant thinking text.
        ThinkingDelta = "thinking_delta" {
            /// Newly received thinking text to append.
            delta: String,
        },
        /// Reports the initial message in a message lifecycle.
        MessageStart = "message_start" {
            /// Message snapshot as emitted by the session or extension.
            message: Value,
        },
        /// Reports an update to a streamed assistant message.
        MessageUpdate = "message_update" {
            /// Usage reported for the assistant message, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            usage: Option<Value>,
            /// Stream update projected from the assistant message.
            assistant_message_event: AssistantStreamEvent,
        },
        /// Reports the final message in a message lifecycle.
        MessageEnd = "message_end" {
            /// Final message as emitted by the session or extension.
            message: Value,
        },
        /// Streams a fragment of the arguments for a tool call.
        ToolCallDelta = "toolcall_delta" {
            /// Zero-based index of the tool call in the message content.
            content_index: usize,
            /// Newly received fragment of the tool arguments JSON.
            delta: String,
        },
        /// Marks the start of a tool execution.
        ToolStart = "tool_execution_start" {
            /// Identifier shared by the events for this tool call.
            tool_call_id: String,
            /// Name of the tool being executed.
            tool_name: String,
            /// Arguments supplied to the tool.
            args: Value,
            /// Identifier of the enclosing tool call, when nested.
            #[serde(skip_serializing_if = "Option::is_none")]
            parent_tool_call_id: Option<String>,
        },
        /// Reports progress and partial output from a running tool.
        ToolProgress = "tool_execution_update" {
            /// Identifier shared by the events for this tool call.
            tool_call_id: String,
            /// Name of the running tool.
            tool_name: String,
            /// Arguments supplied to the tool.
            args: Value,
            /// Intermediate output reported by the tool.
            partial_result: Value,
            /// Milliseconds elapsed since tool execution started, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            elapsed_ms: Option<u64>,
            /// Identifier of the enclosing tool call, when nested.
            #[serde(skip_serializing_if = "Option::is_none")]
            parent_tool_call_id: Option<String>,
        },
        /// Reports the final result of a tool execution.
        ToolEnd = "tool_execution_end" {
            /// Identifier shared by the events for this tool call.
            tool_call_id: String,
            /// Name of the tool that finished executing.
            tool_name: String,
            /// Final output reported by the tool.
            result: Value,
            /// Whether tool execution failed.
            is_error: bool,
            /// Total tool execution time in milliseconds, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            duration_ms: Option<f64>,
            /// Identifier of the enclosing tool call, when nested.
            #[serde(skip_serializing_if = "Option::is_none")]
            parent_tool_call_id: Option<String>,
        },
        /// Streams newly received shell output.
        BashExecutionUpdate = "bash_execution_update" {
            /// Identifier of the shell execution, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            id: Option<String>,
            /// Newly received output to append.
            delta: String,
        },
        /// Reports a subagent run lifecycle update.
        SubagentEvent = "subagent_event" {
            /// Identifier of the subagent run described by this update.
            run_id: String,
            /// 子代理事件的具体种类，决定剩余字段的读法。
            #[serde(flatten)] kind: SubagentEventKind,
        },
        /// Reports token usage and cost for a provider and model.
        UsageUpdate = "usage_update" {
            /// Identifier of the model provider.
            provider: String,
            /// Identifier of the model that incurred the usage.
            model: String,
            /// Token counts and cost reported in this update.
            usage: ResultUsage,
        },
        /// Reports a Work lifecycle update.
        WorkEvent = "work_event" {
            /// 扁平的 Work 生命周期事件：协议版本、序号、时间戳、Work 标识和事件种类。
            #[serde(flatten)] event: WorkEvent,
        },
        /// Reports a failed provider API attempt and whether it will retry.
        ApiRetry = "api_retry" {
            /// Number of the attempt that failed.
            attempt: u32,
            /// Maximum number of attempts allowed.
            max_attempts: u32,
            /// Whether another attempt will be made.
            will_retry: bool,
            /// Structured error returned by the failed attempt.
            error: ErrorInfo,
        },
        /// Reports that a provider rate limit was reached.
        RateLimit = "rate_limit" {
            /// Structured rate-limit error, including retry timing when available.
            error: ErrorInfo,
        },
        /// Reports that the session scheduled an automatic retry.
        AutoRetryStart = "auto_retry_start" {
            /// Number of the scheduled retry attempt.
            attempt: u64,
            /// Maximum number of retry attempts allowed.
            max_attempts: u64,
            /// Delay in milliseconds before the retry attempt.
            delay_ms: u64,
            /// Error message that triggered the retry.
            error_message: String,
        },
        /// Reports the outcome of the session's automatic retry sequence.
        AutoRetryEnd = "auto_retry_end" {
            /// Whether an automatic retry succeeded.
            success: bool,
            /// Number of retry attempts made.
            attempt: u64,
            /// Final error message, when available after a failed retry.
            #[serde(skip_serializing_if = "Option::is_none")]
            final_error: Option<String>,
        },
        /// Reports that consecutive overload responses caused a model switch.
        FallbackModelSwitched = "fallback_model_switched" {
            /// Identifier of the previous model.
            from: String,
            /// Identifier of the replacement model.
            to: String,
            /// Reason for switching models.
            reason: String,
            /// Number of attempts leading to the switch.
            attempts: u32,
            /// User-visible warning about the fallback.
            warning: String,
        },
        /// Marks the start of session context compaction.
        CompactionStart = "compaction_start" {
            /// Reason that triggered compaction.
            reason: String,
        },
        /// Reports the outcome of session context compaction.
        CompactionEnd = "compaction_end" {
            /// Reason that triggered compaction.
            reason: String,
            /// Compaction output, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            result: Option<Value>,
            /// Whether compaction was aborted.
            aborted: bool,
            /// Whether the session will retry after compaction.
            will_retry: bool,
            /// Error message for failed compaction, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            error_message: Option<String>,
        },
        /// Reports the progress or outcome of manual context compaction.
        Condensation = "condensation" {
            /// Token counts, timing, and status of the compaction.
            event: CondensationEvent,
        },
        /// Reports a scheduled retry for compaction or branch summarization.
        SummarizationRetryScheduled = "summarization_retry_scheduled" {
            /// Number of the scheduled retry attempt.
            attempt: u64,
            /// Maximum number of retry attempts allowed.
            max_attempts: u64,
            /// Delay in milliseconds before the retry attempt.
            delay_ms: u64,
            /// Error message that triggered the retry.
            error_message: String,
        },
        /// Marks the start of a summarization retry attempt.
        SummarizationRetryAttemptStart = "summarization_retry_attempt_start" {
            /// Operation performing the retry.
            source: SummarizationRetrySource,
            /// Compaction reason, when the retry is for compaction.
            #[serde(skip_serializing_if = "Option::is_none")]
            reason: Option<String>,
        },
        /// Marks the end of the summarization retry sequence.
        SummarizationRetryFinished = "summarization_retry_finished" {},
        /// Reports that a tool action needs approval.
        PermissionRequested = "permission_requested" {
            /// Name of the tool requesting approval.
            tool_name: String,
            /// Action category such as `read`, `write`, or `execute`.
            action: String,
            /// Redacted summary of the arguments supplied by the session.
            summary: String,
            /// Summary of the requested resource or action.
            target: String,
            /// Policy or rule that triggered the approval request.
            reason: String,
            /// Identifier for a brokered approval, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            approval_id: Option<String>,
        },
        /// Reports how a tool approval request was resolved.
        PermissionDecided = "permission_decided" {
            /// Name of the tool whose approval was resolved.
            tool_name: String,
            /// Decision such as `allow-once`, `allow-always`, or `reject`.
            decision: String,
            /// Scope of a persistent approval, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            scope: Option<String>,
            /// User-provided reason for denial, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            reason: Option<String>,
            /// Summary of the requested resource or action.
            target: String,
            /// Identifier for a brokered approval, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            approval_id: Option<String>,
        },
        /// Reports a tool action blocked by a permission decision.
        PermissionDenied = "permission_denied" {
            /// Name of the tool whose action was blocked.
            tool_name: String,
            /// Explanation of the denial.
            reason: String,
            /// Resource or action the tool attempted to access.
            target: String,
        },
        /// Reports a fallback from the configured sandbox backend.
        SandboxDegraded = "sandbox_degraded" {
            /// Configured sandbox policy.
            policy: String,
            /// Sandbox backend that the policy requested.
            expected: String,
            /// Sandbox backend currently in use.
            actual: String,
            /// Paths where the fallback cannot provide the requested protections.
            unprotected_subpaths: Vec<String>,
        },
        /// Marks the start of a batch of hooks for the same event.
        HookStarted = "hook_started" {
            /// Name of the event that triggered these hooks.
            hook_event: String,
            /// Configured status message, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            status_message: Option<String>,
        },
        /// Marks the completion of a batch of hooks.
        HookFinished = "hook_finished" {
            /// Name of the event that triggered these hooks.
            hook_event: String,
        },
        /// Reports a user-visible message from a hook.
        HookNotification = "hook_notification" {
            /// User-visible message from the hook.
            message: String,
            /// Severity such as `info` or `warning`.
            level: String,
            /// Name of the event that triggered the hook.
            hook_event: String,
        },
        /// Reports the result of applying an external configuration change.
        ConfigChanged = "config_changed" {
            /// Path of the configuration file that changed.
            file: String,
            /// Source of the change.
            source: String,
            /// Names of the keys that changed.
            keys: Vec<String>,
            /// Whether the session applied the change.
            applied: bool,
            /// Reason the change was blocked, when available.
            #[serde(skip_serializing_if = "Option::is_none")]
            block_reason: Option<String>,
        },
        /// Reports the current queued steering and follow-up messages.
        QueueUpdate = "queue_update" {
            /// Steering text queued for the current run.
            steering: Vec<String>,
            /// Follow-up text queued for later turns.
            follow_up: Vec<String>,
        },
        /// Reports a new record appended to the session.
        EntryAppended = "entry_appended" {
            /// Newly appended session record.
            entry: Value,
        },
        /// Reports a change to the session name.
        SessionInfoChanged = "session_info_changed" {
            /// New name of the session. Omitted when the name is cleared.
            #[serde(skip_serializing_if = "Option::is_none")]
            name: Option<String>,
        },
        /// Reports a change to the active model's thinking level.
        ThinkingLevelChanged = "thinking_level_changed" {
            /// New thinking level.
            level: String,
        },
    }
}

// Keep descriptions on the properties because metadata is flattened into system_init.
/// Runtime and session metadata announced during stream initialization.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SystemInitMetadata {
    /// Identifier of the session associated with the connection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Working directory of the session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Identifier of the active model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Permission mode of the session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// Names of tools available to the session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    /// Version of the Kiana executable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kiana_version: Option<String>,
}
