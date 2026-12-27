//! `send_message_to_user` 工具：模型边干边给用户捎一句话，不结束当前回合。
//!
//! 投递复用 `HookNotification`（`hook_event = "agent_message"`），不新增协议事件。

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionToolContextApi;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{AgentSessionEvent, Core, lock};
use crate::background::model_tools::{text_result, tool_error};

const NAME: &str = "send_message_to_user";
const MAX_MESSAGE_CHARS: usize = 2000;
const RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_PER_WINDOW: usize = 5;

fn parameters() -> Value {
    json!({
        "type": "object",
        "required": ["message"],
        "properties": {
            "message": {
                "type": "string",
                "minLength": 1,
                "description": "One short message for the user (at most 2000 characters). It is shown while you keep working; it does not end the turn."
            },
            "level": {
                "type": "string",
                "enum": ["info", "warning"],
                "description": "How to show the message: \"info\" (default) or \"warning\" for something the user should notice."
            }
        }
    })
}

struct ParsedMessage {
    message: String,
    level: &'static str,
}

fn parse_message(params: &Value) -> Result<ParsedMessage, AgentToolError> {
    let message = params
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .ok_or_else(|| tool_error("send_message_to_user message must be a non-empty string"))?;
    if message.chars().count() > MAX_MESSAGE_CHARS {
        return Err(tool_error(format!(
            "send_message_to_user message must be at most {MAX_MESSAGE_CHARS} characters"
        )));
    }
    let level = match params.get("level") {
        None | Some(Value::Null) => "info",
        Some(value) => match value.as_str() {
            Some("info") => "info",
            Some("warning") => "warning",
            _ => {
                return Err(tool_error(
                    "send_message_to_user level must be \"info\" or \"warning\"",
                ));
            }
        },
    };
    Ok(ParsedMessage {
        message: message.to_string(),
        level,
    })
}

fn within_rate_limit(core: &Core, now: Instant) -> bool {
    let state = core.pending_state();
    let mut sent = lock(&state.notice_sent);
    sent.retain(|at| now.duration_since(*at) < RATE_WINDOW);
    if sent.len() >= MAX_PER_WINDOW {
        return false;
    }
    sent.push(now);
    true
}

struct NoticeExecute {
    core: Weak<Core>,
}

impl ToolDefinitionExecute for NoticeExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        _signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            let parsed = parse_message(&params)?;
            let core = self
                .core
                .upgrade()
                .ok_or_else(|| tool_error("the session is not running; cannot send a message"))?;
            if !within_rate_limit(&core, Instant::now()) {
                return Err(tool_error(format!(
                    "send_message_to_user is rate limited: at most {MAX_PER_WINDOW} messages per {} seconds. Wait before sending another message.",
                    RATE_WINDOW.as_secs()
                )));
            }
            core.emit(AgentSessionEvent::HookNotification {
                message: parsed.message,
                level: parsed.level.to_string(),
                hook_event: "agent_message".to_string(),
            });
            let value = json!({"delivered": true});
            Ok(text_result(
                kiana_json::stringify(&kiana_json::sort_js_keys(&value)),
                value,
            ))
        })
    }
}

impl Core {
    pub(super) fn send_message_to_user_definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.to_string(),
            label: NAME.to_string(),
            description: "Send one short message to the user while you keep working. \
                It does not end the turn: continue with your task after calling it. \
                Use it for brief progress notes or things the user should notice; \
                at most 5 messages per 60 seconds."
                .to_string(),
            parameters: parameters(),
            prompt_snippet: None,
            prompt_guidelines: None,
            constrained_sampling: None,
            #[cfg(feature = "tui")]
            render_shell: None,
            prepare_arguments: None,
            output_schema: None,
            exposure: None,
            namespace: None,
            reaches_tools: None,
            annotations: None,
            default_active: Some(true),
            prepare_loadout: None,
            execution_mode: None,
            execute: Arc::new(NoticeExecute {
                core: lock(&self.self_ref).clone(),
            }),
            #[cfg(feature = "tui")]
            render_call: None,
            #[cfg(feature = "tui")]
            render_result: None,
        }
    }
}
