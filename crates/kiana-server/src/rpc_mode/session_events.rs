//! Projects agent session events to the facts exposed by legacy RPC.

use kiana_agent_core::types::AgentMessage;
use kiana_ai::types::{AssistantMessageEvent, StopReason};
use kiana_session::agent_session::AgentSessionEvent;
use kiana_session_core::work_protocol::sanitize::sanitize_text;
use serde_json::{Value, json};

use crate::v3_control::{fanout::Fanout, traits::Fact};

const MAX_TOOL_PREVIEW_BYTES: usize = 4096;

pub(crate) fn publish_session_event(
    fanout: &Fanout,
    session_id: &str,
    event: &AgentSessionEvent,
    now_ms: u64,
) {
    publish_scoped_session_event(fanout, session_id, event, now_ms, None);
}

pub(crate) fn publish_scoped_session_event(
    fanout: &Fanout,
    session_id: &str,
    event: &AgentSessionEvent,
    now_ms: u64,
    scope: Option<&Value>,
) {
    if let Some((event_type, mut payload)) = project_activity(event)
        .or_else(|| project_permission(event))
        .or_else(|| project_status(event))
        .or_else(|| project_retry(event))
    {
        if let Some(scope) = scope {
            payload["conversation_scope"] = scope.clone();
        }
        publish_session_fact(fanout, session_id, event_type, payload, now_ms);
    }
}

fn project_activity(event: &AgentSessionEvent) -> Option<(&'static str, Value)> {
    let projected = match event {
        AgentSessionEvent::AgentStart => ("run.started", json!({})),
        AgentSessionEvent::AgentEnd {
            messages,
            will_retry,
        } => {
            let last = messages.iter().rev().find_map(AgentMessage::as_assistant);
            let stop_reason = last.map(|message| message.stop_reason);
            let mut payload = json!({
                "message_count": messages.len(),
                "will_retry": will_retry,
                "stop_reason": stop_reason,
            });
            let name = if !will_retry && stop_reason == Some(StopReason::Error) {
                payload["error"] =
                    json!({"code": "provider_error", "message": "The model request failed"});
                "run.failed"
            } else {
                "run.finished"
            };
            (name, payload)
        }
        AgentSessionEvent::AgentSettled { aborted } => ("run.settled", json!({"aborted": aborted})),
        AgentSessionEvent::TurnStart => ("turn.started", json!({})),
        AgentSessionEvent::TurnEnd {
            message,
            tool_results,
        } => (
            "turn.finished",
            json!({"message": message_metadata(message), "tool_result_count": tool_results.len()}),
        ),
        AgentSessionEvent::MessageStart { message } => {
            ("message.started", message_metadata(message))
        }
        AgentSessionEvent::MessageEnd { message } => {
            ("message.finished", message_metadata(message))
        }
        AgentSessionEvent::MessageUpdate {
            message,
            assistant_message_event,
        } => message_update(message, assistant_message_event),
        AgentSessionEvent::ToolExecutionStart {
            tool_call_id,
            tool_name,
            parent_tool_call_id,
            ..
        } => (
            "tool.started",
            json!({"tool_call_id": tool_call_id, "tool_name": tool_name, "parent_tool_call_id": parent_tool_call_id}),
        ),
        AgentSessionEvent::ToolExecutionUpdate {
            tool_call_id,
            tool_name,
            partial_result,
            parent_tool_call_id,
            ..
        } => (
            "tool.updated",
            json!({"tool_call_id": tool_call_id, "tool_name": tool_name, "parent_tool_call_id": parent_tool_call_id,
                "output": tool_preview(partial_result)}),
        ),
        AgentSessionEvent::ToolExecutionEnd {
            tool_call_id,
            tool_name,
            result,
            is_error,
            duration_ms,
            parent_tool_call_id,
        } => (
            "tool.finished",
            json!({"tool_call_id": tool_call_id, "tool_name": tool_name, "parent_tool_call_id": parent_tool_call_id,
                "is_error": is_error, "duration_ms": duration_ms, "output": tool_preview(result)}),
        ),
        AgentSessionEvent::BashExecutionUpdate { id, delta } => {
            ("shell.delta", json!({"execution_id": id, "delta": delta}))
        }
        _ => return None,
    };
    Some(projected)
}

fn project_permission(event: &AgentSessionEvent) -> Option<(&'static str, Value)> {
    let projected = match event {
        AgentSessionEvent::PermissionRequested {
            tool_name,
            action,
            summary,
            target,
            reason,
            approval_id,
        } => (
            "attention",
            json!({"kind": "permission_requested", "tool_name": tool_name, "action": action,
                "summary": summary, "target": target, "reason": reason, "approval_id": approval_id}),
        ),
        AgentSessionEvent::PermissionDecided {
            tool_name,
            decision,
            scope,
            reason,
            target,
            approval_id,
        } => (
            "attention",
            json!({"kind": "permission_decided", "tool_name": tool_name, "decision": decision,
                "scope": scope, "reason": reason, "target": target, "approval_id": approval_id}),
        ),
        AgentSessionEvent::PermissionDenied {
            tool_name,
            reason,
            target,
        } => (
            "attention",
            json!({"kind": "permission_denied", "tool_name": tool_name, "reason": reason, "target": target}),
        ),
        AgentSessionEvent::SandboxDegraded(event) => (
            "attention",
            json!({"kind": "sandbox_degraded", "policy": event.policy,
                "expected": event.expected, "actual": event.actual,
                "unprotected_subpaths": event.unprotected_subpaths}),
        ),
        _ => return None,
    };
    Some(projected)
}

fn project_status(event: &AgentSessionEvent) -> Option<(&'static str, Value)> {
    let projected = match event {
        AgentSessionEvent::QueueUpdate {
            steering,
            follow_up,
        } => (
            "session.queue_changed",
            json!({"steering_count": steering.len(), "follow_up_count": follow_up.len()}),
        ),
        AgentSessionEvent::CompactionStart { reason } => {
            ("compaction.started", json!({"reason": reason}))
        }
        AgentSessionEvent::CompactionEnd {
            reason,
            result,
            aborted,
            will_retry,
            error_message,
        } => (
            "compaction.finished",
            json!({"reason": reason, "compacted": result.is_some(), "aborted": aborted,
                "will_retry": will_retry, "error_message": error_message}),
        ),
        AgentSessionEvent::Condensation { event } => (
            "compaction.progress",
            json!({"phase": event.phase, "before_tokens": event.before_tokens, "after_tokens": event.after_tokens,
                "saved_tokens": event.saved_tokens, "elapsed_ms": event.elapsed_ms, "error": event.error}),
        ),
        AgentSessionEvent::HookStarted {
            hook_event,
            status_message,
        } => (
            "hook.started",
            json!({"hook_event": hook_event, "status_message": status_message}),
        ),
        AgentSessionEvent::HookFinished { hook_event } => {
            ("hook.finished", json!({"hook_event": hook_event}))
        }
        AgentSessionEvent::HookNotification {
            message,
            level,
            hook_event,
        } => (
            "attention",
            json!({"kind": "hook_notification", "message": message,
                "level": level, "hook_event": hook_event}),
        ),
        AgentSessionEvent::ConfigChanged {
            file,
            source,
            keys,
            applied,
            block_reason,
        } => (
            "session.config_changed",
            json!({"file": file, "source": source, "keys": keys, "applied": applied, "block_reason": block_reason}),
        ),
        AgentSessionEvent::EntryAppended { entry } => (
            "session.entry_appended",
            json!({"entry_id": entry.id(), "parent_id": entry.parent_id(), "entry_kind": entry.kind()}),
        ),
        AgentSessionEvent::SessionInfoChanged { name } => {
            ("session.info_changed", json!({"name": name}))
        }
        AgentSessionEvent::ThinkingLevelChanged { level } => {
            ("session.thinking_level_changed", json!({"level": level}))
        }
        _ => return None,
    };
    Some(projected)
}

fn project_retry(event: &AgentSessionEvent) -> Option<(&'static str, Value)> {
    let projected = match event {
        AgentSessionEvent::AutoRetryStart {
            attempt,
            max_attempts,
            delay_ms,
            error_message,
        } => (
            "run.retry_started",
            json!({"attempt": attempt, "max_attempts": max_attempts,
                "delay_ms": delay_ms, "error_message": error_message}),
        ),
        AgentSessionEvent::AutoRetryEnd {
            success,
            attempt,
            final_error,
        } => (
            "run.retry_finished",
            json!({"success": success, "attempt": attempt, "final_error": final_error}),
        ),
        AgentSessionEvent::FallbackModelSwitched {
            from,
            to,
            reason,
            attempts,
            warning,
        } => (
            "run.model_switched",
            json!({"from": from, "to": to, "reason": reason,
                "attempts": attempts, "warning": warning}),
        ),
        AgentSessionEvent::SummarizationRetryScheduled {
            attempt,
            max_attempts,
            delay_ms,
            error_message,
        } => (
            "summary.retry_scheduled",
            json!({"attempt": attempt, "max_attempts": max_attempts,
                "delay_ms": delay_ms, "error_message": error_message}),
        ),
        AgentSessionEvent::SummarizationRetryAttemptStart { source, reason } => (
            "summary.retry_started",
            json!({"source": source, "reason": reason}),
        ),
        AgentSessionEvent::SummarizationRetryFinished => ("summary.retry_finished", json!({})),
        _ => return None,
    };
    Some(projected)
}

pub(super) fn publish_session_fact(
    fanout: &Fanout,
    session_id: &str,
    event_type: &'static str,
    mut payload: Value,
    now_ms: u64,
) {
    payload["session_id"] = json!(session_id);
    let fact = Fact {
        event_type,
        work: None,
        payload,
    };
    if let Err(error) = fanout.publish(fact, "srv", session_id, now_ms) {
        crate::logging::stderr_line(format_args!(
            "Failed to publish RPC event {event_type}: {}",
            error.code
        ));
    }
}

fn message_metadata(message: &AgentMessage) -> Value {
    json!({"role": message.role(), "timestamp_ms": message.timestamp()})
}

fn message_update(message: &AgentMessage, update: &AssistantMessageEvent) -> (&'static str, Value) {
    use AssistantMessageEvent::*;

    let mut payload = message_metadata(message);
    payload["update"] = json!(update.kind());
    match update {
        TextDelta {
            content_index,
            delta,
            ..
        }
        | ThinkingDelta {
            content_index,
            delta,
            ..
        }
        | ToolCallDelta {
            content_index,
            delta,
            ..
        } => {
            payload["content_index"] = json!(content_index);
            payload["delta"] = json!(delta);
            ("message.delta", payload)
        }
        TextStart { content_index, .. }
        | TextEnd { content_index, .. }
        | ThinkingStart { content_index, .. }
        | ThinkingEnd { content_index, .. }
        | ToolCallStart { content_index, .. }
        | ToolCallEnd { content_index, .. } => {
            payload["content_index"] = json!(content_index);
            ("message.updated", payload)
        }
        _ => ("message.updated", payload),
    }
}

fn tool_preview(result: &Value) -> String {
    if let Some(text) = result.as_str() {
        return text[..text.floor_char_boundary(MAX_TOOL_PREVIEW_BYTES)].to_owned();
    }
    let mut preview = String::new();
    for text in result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| block["text"].as_str())
    {
        if !preview.is_empty() {
            preview.push('\n');
        }
        let remaining = MAX_TOOL_PREVIEW_BYTES - preview.len();
        preview.push_str(&text[..text.floor_char_boundary(remaining)]);
        if text.len() >= remaining || preview.len() + 1 >= MAX_TOOL_PREVIEW_BYTES {
            break;
        }
    }
    preview
}

// Keep line breaks and indentation in escaped JSON. Use a whitespace marker absent from
// the line during sanitization so a tab cannot separate a credential prefix from its value.
pub(crate) fn sanitize_session_text(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for segment in text.split_inclusive('\n') {
        let content = segment.strip_suffix('\n').unwrap_or(segment);
        if content.contains('\t')
            && let Some(marker) = ['\u{2002}', '\u{2003}', '\u{2004}', '\u{2005}', '\u{2006}']
                .into_iter()
                .find(|marker| !content.contains(*marker))
        {
            let encoded = content.replace('\t', &marker.to_string());
            output.push_str(&sanitize_text(&encoded, &[]).replace(marker, "\t"));
        } else {
            output.push_str(&sanitize_text(content, &[]));
        }
        output.push_str(&segment[content.len()..]);
    }
    output
}
