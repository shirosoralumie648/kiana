//! Host recovery guidance derived from typed failures and locally supplied contracts.

use std::sync::Arc;

use kiana_agent_core::AgentToolResult;
use kiana_ext_api::types::ExtensionMode;
use kiana_mcp::auth_provider::McpTransportError;
use serde::Deserialize;
use serde_json::{Value, json};

use super::text_block;

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::builtins::mcp) struct RecoveryContract {
    pub reconnect_required_code: Option<String>,
    pub rate_limited_code: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::builtins::mcp) enum HostAction {
    Reconnect,
    SignIn,
}

pub(in crate::builtins::mcp) type RecoveryEntrypoint =
    Arc<dyn Fn(HostAction) -> Option<String> + Send + Sync>;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Recovery {
    Host(HostAction),
    RetryAfterMs(u64),
}

impl RecoveryContract {
    pub(super) fn structured(&self, result: Option<&Value>, safe_repeat: bool) -> Option<Recovery> {
        let result = result?.get("structuredContent")?;
        let code = result.get("errorCode")?.as_str()?.trim();
        if code.is_empty() {
            return None;
        }
        if self.reconnect_required_code.as_deref() == Some(code) {
            return Some(Recovery::Host(HostAction::Reconnect));
        }
        if safe_repeat && self.rate_limited_code.as_deref() == Some(code) {
            let wait = result.get("retryAfterMs")?.as_u64()?;
            return (wait <= 86_400_000).then_some(Recovery::RetryAfterMs(wait));
        }
        None
    }
}

pub(super) fn transport(error: &McpTransportError) -> Option<Recovery> {
    match error.name() {
        "McpHostSignInRequired" => Some(Recovery::Host(HostAction::SignIn)),
        "McpConnectionClosedError" => Some(Recovery::Host(HostAction::Reconnect)),
        _ if error.is_auth_required() => Some(Recovery::Host(HostAction::SignIn)),
        _ => None,
    }
}

fn recommendation(action: HostAction, entry: Option<&str>) -> String {
    if let Some(entry) = entry {
        return format!("The current host offers {entry}. Ask the user to use it.");
    }
    match action {
        HostAction::Reconnect => {
            "Ask the user or service administrator to reconnect the integration.".to_owned()
        }
        HostAction::SignIn => {
            "Ask the user or service administrator to restore access to this service.".to_owned()
        }
    }
}

pub(super) fn append(
    result: &mut AgentToolResult<Value>,
    recovery: Recovery,
    mode: ExtensionMode,
    accepts_embedded_commands: bool,
    entrypoint: Option<&RecoveryEntrypoint>,
) {
    let (details, text) = match recovery {
        Recovery::Host(action) => {
            let entry = entrypoint
                .filter(|_| {
                    mode == ExtensionMode::Tui
                        || (mode == ExtensionMode::Rpc && accepts_embedded_commands)
                })
                .and_then(|entrypoint| entrypoint(action));
            let text = recommendation(action, entry.as_deref());
            let details = match entry {
                Some(entry) => json!({"status":"user_action","hostEntrypoint":entry}),
                None => json!({"status":"user_or_administrator_action"}),
            };
            (details, text)
        }
        Recovery::RetryAfterMs(wait) => (
            json!({"status":"safe_retry_condition","retryAfterMs":wait}),
            format!(
                "The service supplied a retry delay of {wait} ms. The same request may be retried after that delay if still needed."
            ),
        ),
    };
    result.details["recovery"] = details;
    result.content.push(text_block(text));
}

#[cfg(test)]
mod tests;
