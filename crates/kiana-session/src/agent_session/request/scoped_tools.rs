//! Rebuild the visible tool declaration on a projected transcript.

use super::*;

/// Tool declarations are normally incremental across the whole transcript.
/// A scoped projection may exclude the only system entry declaring a tool.
/// On the request copy, rebuild the declaration from the authorized loadout.
/// The normal visibility transform and extension hooks still run afterwards.
pub(super) fn declare_scoped_tools(
    context: &mut AgentContext,
    scope: &crate::work_context::ScopedProjection,
) {
    use crate::work_context::ScopeStatus;
    use kiana_ai::types::{SystemContent, SystemMessage, SystemRole, Tool};
    use kiana_ai::utils::transcript::to_tool_declaration;
    if !scope.marker_found
        || !matches!(
            scope.status,
            ScopeStatus::PersonalHome | ScopeStatus::Applied | ScopeStatus::Unfocused
        )
    {
        return;
    }
    crate::agent_session::tool_loadout::prefix::place_first(&mut context.messages);
    let Some(tools) = &context.tools else { return };
    let declarations: Vec<_> = tools
        .iter()
        .map(|tool| {
            to_tool_declaration(&Tool {
                name: tool.name.clone(),
                description: tool.description.clone(),
                parameters: tool.parameters.clone(),
                constrained_sampling: tool.constrained_sampling.clone(),
            })
        })
        .collect();
    let mut first = None;
    for message in &mut context.messages {
        if let AgentMessage::Standard(Message::System(system)) = message {
            system.tools_added = None;
            system.tools_removed = None;
            if first.is_none() {
                first = Some(system);
            }
        }
    }
    if declarations.is_empty() {
        return;
    }
    if let Some(system) = first {
        system.tools_added = Some(declarations);
    } else {
        context.messages.insert(
            0,
            AgentMessage::Standard(Message::System(SystemMessage {
                role: SystemRole::System,
                content: SystemContent::Text(String::new()),
                sections: None,
                tools_added: Some(declarations),
                tools_removed: None,
                timestamp: now_ms(),
            })),
        );
    }
}
