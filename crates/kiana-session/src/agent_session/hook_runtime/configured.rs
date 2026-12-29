//! Inspect the live hook registry without invoking any hooks.

use super::*;

impl HookRuntime {
    pub(in crate::agent_session) fn has_configured_hooks(&self) -> bool {
        lock(&self.hook_runner)
            .as_ref()
            .is_some_and(|configured| !configured.runner.registry().is_empty())
    }

    pub(in crate::agent_session) fn has_tool_hooks(&self) -> bool {
        lock(&self.hook_runner).as_ref().is_some_and(|configured| {
            configured.configs.iter().any(|config| {
                [
                    HookEvent::PreToolUse,
                    HookEvent::PostToolUse,
                    HookEvent::PostToolUseFailure,
                ]
                .iter()
                .any(|event| !config.event_groups(*event).is_empty())
            })
        })
    }
}
