//! Apply caller-supplied session startup overrides after constructing the runtime.

use crate::agent_definition::AgentDefinition;
use crate::agent_session::AgentSession;
use crate::integrations::ide::IdeRuntimeHandle;

pub(super) fn apply(
    session: &AgentSession,
    agents: Vec<AgentDefinition>,
    ide: Option<IdeRuntimeHandle>,
    git_status: Option<String>,
) {
    if !agents.is_empty() {
        session.set_cli_agent_definitions(agents);
    }
    if ide.is_some() {
        session.set_ide_runtime(ide);
    }
    if git_status.is_some() {
        session.set_git_status_snapshot(git_status);
    }
}

/// Persist startup selection only after obtaining the execution claim.
pub(super) fn persist_new_session_metadata(
    session: &AgentSession,
    has_existing_session: bool,
    model: Option<&kiana_ai::types::Model>,
    thinking_level: kiana_ai::types::ModelThinkingLevel,
) -> Result<(), kiana_session_core::session_manager::SessionManagerError> {
    if session.execution_refusal().is_none() {
        let level = super::thinking_level_name(thinking_level);
        session.with_session_manager_mut(|manager| {
            if !has_existing_session {
                if let Some(found) = model {
                    manager.append_model_change(&found.provider, &found.id)?;
                }
                manager.append_thinking_level_change(level)?;
            }
            Ok::<(), kiana_session_core::session_manager::SessionManagerError>(())
        })?;
    }
    Ok(())
}
