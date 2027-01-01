//! Borrow the stable declaration list shared by request budgeting and dispatch.

use super::{AgentContext, AgentMessage, Message};
use kiana_json::js_object::equal_in_insertion_order;

/// Prove that replay would produce no tool changes. A custom system message,
/// several tool deltas or constrained sampling require the full replay.
/// The caller has already stripped the pending delta being replaced.
pub fn tool_declarations_match(context: &AgentContext, pending: &[AgentMessage]) -> bool {
    let mut declared = None;
    for message in context.messages.iter().chain(pending) {
        match message {
            AgentMessage::Standard(Message::System(system)) => {
                if system
                    .tools_removed
                    .as_ref()
                    .is_some_and(|list| !list.is_empty())
                {
                    return false;
                }
                if let Some(added) = system
                    .tools_added
                    .as_deref()
                    .filter(|list| !list.is_empty())
                    && declared.replace(added).is_some()
                {
                    return false;
                }
            }
            AgentMessage::Custom(_) if message.role() == "system" => return false,
            _ => {}
        }
    }
    let declared = declared.unwrap_or_default();
    let current = context.tools.as_deref().unwrap_or_default();
    if declared.len() != current.len() {
        return false;
    }
    let mut names = std::collections::HashSet::with_capacity(current.len());
    declared.iter().zip(current).all(|(old, new)| {
        old.constrained_sampling.is_none()
            && new.constrained_sampling.is_none()
            && old.name == new.name
            && names.insert(old.name.as_str())
            && old.description == new.description
            && equal_in_insertion_order(&old.parameters, &new.parameters)
    })
}
