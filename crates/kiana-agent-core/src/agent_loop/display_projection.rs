//! UI-only metadata for scheduler-generated results.
use super::*;

pub(super) fn apply_user_denial(reason: String) -> AgentToolResult<JsonValue> {
    let (reason, denial) = unpack_user_denial(reason);
    let mut result = create_error_tool_result(reason);
    if let Some(denial) = denial {
        result.details = serde_json::json!({"kianaUserDenial": denial});
    }
    result
}

/// Decode only the private permission envelope, leaving arbitrary hook errors alone.
fn unpack_user_denial(reason: String) -> (String, Option<JsonValue>) {
    const PREFIX: &str = "\0kiana-user-denial-v1\0";
    let Some(body) = reason.strip_prefix(PREFIX) else {
        return (reason, None);
    };
    let mut parts = body.splitn(4, '\0');
    let parsed = (|| {
        let step = parts.next()?.parse::<usize>().ok()?;
        let len = parts.next()?.parse::<usize>().ok()?;
        let stopped = match parts.next()? {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        let tail = parts.next()?;
        let user_reason = tail.get(..len)?;
        let message = tail.get(len..)?;
        Some((
            message.to_owned(),
            serde_json::json!({
                "step": step, "reason": user_reason, "stopped": stopped
            }),
        ))
    })();
    match parsed {
        Some((message, details)) => (message, Some(details)),
        None => (reason, None),
    }
}

pub(super) async fn emit_skipped_tool_result_with_details(
    tool_call: AgentToolCall,
    error: impl Into<String>,
    emit_execution_events: bool,
    emit: &AgentEventSink,
    details: Option<JsonValue>,
) -> ToolResultMessage {
    if emit_execution_events {
        emit(AgentEvent::ToolExecutionStart {
            tool_call_id: tool_call.id.clone(),
            tool_name: tool_call.name.clone(),
            args: arguments_to_json(&tool_call.arguments),
        })
        .await;
    }
    let loop_stop = details.is_some();
    let mut result = create_error_tool_result(error);
    if let Some(details) = details {
        result.details = details;
    }
    let finalized = FinalizedToolCallOutcome {
        tool_call,
        result,
        is_error: true,
        duration_ms: None,
        stop_turn: false,
    };
    if emit_execution_events {
        // This field is added after serializing the typed tool result, solely
        // by the guard's scheduler path. It is never copied into the session.
        let mut result = to_json(&finalized.result);
        if loop_stop {
            result["kianaHostLoopStop"] = serde_json::json!(true);
        }
        emit(AgentEvent::ToolExecutionEnd {
            tool_call_id: finalized.tool_call.id.clone(),
            tool_name: finalized.tool_call.name.clone(),
            result,
            is_error: finalized.is_error,
            duration_ms: finalized.duration_ms,
        })
        .await;
    }
    let result = create_tool_result_message(&finalized);
    emit_tool_result_message(&result, emit).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn user_denial_envelope_preserves_exact_model_text_and_reason() {
        let reason = "不要\n\nThe user rejected this action:\n其它";
        let model_text = format!("Permission denied by the user: {reason}\nfull model instruction");
        let envelope = format!(
            "\0kiana-user-denial-v1\02\0{}\00\0{reason}{model_text}",
            reason.len()
        );
        let (actual, details) = unpack_user_denial(envelope);
        assert_eq!(actual, model_text);
        let details = details.unwrap();
        assert_eq!(details["reason"], reason);
        assert_eq!(details["step"], 2);
        assert_eq!(details["stopped"], false);
        let ordinary = "Permission denied by the user: same text".to_owned();
        assert_eq!(unpack_user_denial(ordinary.clone()), (ordinary, None));
    }
}
