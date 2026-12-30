//! Bind extension tool schema lookup to the current session.

use super::{Core, ModelMutationOptions, lookup_core};
use std::sync::Arc;

pub(super) fn bind_tool_output_schema_lookup(
    runner: &kiana_extensions::runner::ExtensionRunner,
    session_id: usize,
) {
    runner.set_tool_output_schema_lookup(Arc::new(move |name| {
        lookup_core(session_id).and_then(|core| core.get_tool_output_schema(&name))
    }));
}

pub(super) fn configure_core(core: &Core, overrides: (bool, bool)) -> usize {
    core.set_initial_takeover_overrides(overrides.0, overrides.1);
    core.resource_loader_id.expect("registered resource loader")
}

pub(super) fn set_thinking_handler(
    session_id: usize,
) -> kiana_ext_api::types::SetThinkingLevelHandler {
    Arc::new(move |level| {
        if let Some(core) = lookup_core(session_id) {
            // The frozen extension action has no error channel for a failed append.
            let _ = core.set_thinking_level_explicit(level, ModelMutationOptions::default());
        }
    })
}
