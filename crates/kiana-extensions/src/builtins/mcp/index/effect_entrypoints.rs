use std::sync::Arc;

use crate::builtins::mcp::config::McpExposure;
use crate::builtins::mcp::tools::ReadableResourcesFn;
use crate::builtins::mcp::tools::effects::ResolveRead;
use crate::builtins::mcp::tools::recovery::{HostAction, RecoveryEntrypoint};

use super::state_helpers::{find_server, resource_servers};
use super::{SharedState, current_policy, lock, policy_block_reason};

pub(super) fn read_resolver(state: &SharedState, server: &str) -> ResolveRead {
    let state_for_read = Arc::downgrade(state);
    let server_for_read = server.to_owned();
    Arc::new(move |raw: &str| {
        let state = state_for_read.upgrade()?;
        let guard = lock(&state);
        guard.registered_tools.iter().find_map(|(name, entry)| {
            (entry.catalog.server == server_for_read
                && entry.catalog.tool.name == raw
                && entry.catalog.exposure != McpExposure::Hidden
                && entry
                    .catalog
                    .tool
                    .annotations
                    .as_ref()
                    .and_then(|value| value.read_only_hint)
                    == Some(true))
            .then(|| name.clone())
        })
    })
}

/// 写合同冲突后重读用的解析器：只要求同服务器、已注册且未隐藏，不要求 readOnlyHint。
pub(super) fn write_read_resolver(state: &SharedState, server: &str) -> ResolveRead {
    let state_for_read = Arc::downgrade(state);
    let server_for_read = server.to_owned();
    Arc::new(move |raw: &str| {
        let state = state_for_read.upgrade()?;
        let guard = lock(&state);
        guard.registered_tools.iter().find_map(|(name, entry)| {
            (entry.catalog.server == server_for_read
                && entry.catalog.tool.name == raw
                && entry.catalog.exposure != McpExposure::Hidden)
                .then(|| name.clone())
        })
    })
}

pub(super) fn recovery_resolver(state: &SharedState, server: &str) -> RecoveryEntrypoint {
    let state_for_recovery = Arc::downgrade(state);
    let server_name = server.to_owned();
    Arc::new(move |action| {
        let state = state_for_recovery.upgrade()?;
        if !lock(&state).mcp_recovery_command_registered {
            return None;
        }
        let server = find_server(&state, &server_name)?;
        if !server.is_available()
            || server.connection.is_none()
            || policy_block_reason(&current_policy(&state), &server.entry).is_some()
        {
            return None;
        }
        let command = match action {
            HostAction::Reconnect => "reconnect",
            HostAction::SignIn if super::server_status::uses_oauth(&server) => "login",
            HostAction::SignIn => return None,
        };
        server_name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            .then(|| format!("/mcp {command} {server_name}"))
    })
}

pub(super) fn hints(
    annotations: Option<&kiana_mcp::protocol_types::ToolAnnotations>,
) -> (Option<bool>, Option<bool>) {
    (
        annotations.and_then(|value| value.read_only_hint),
        annotations.and_then(|value| value.idempotent_hint),
    )
}

pub(super) fn resource_resolver(state: &SharedState, server: &str) -> ReadableResourcesFn {
    let state_for_resources = Arc::downgrade(state);
    let server_for_resources = server.to_owned();
    Arc::new(move || {
        state_for_resources.upgrade().is_some_and(|state| {
            resource_servers(&state)
                .iter()
                .any(|server| server.name() == server_for_resources)
        })
    })
}
