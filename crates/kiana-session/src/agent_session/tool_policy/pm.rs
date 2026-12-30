//! The PM and its workers have different capabilities. Filter the main model's
//! request copy, never the shared tool registry from which workers are built.

use super::*;
use kiana_resources::system_prompt::PromptMode;

use crate::agent_session::pm_tools;

fn management_tool(name: &str) -> bool {
    matches!(
        name,
        "ls" | "AskUserQuestion" | "update_plan" | "wait" | "send_message_to_user"
    ) || pm_tools::is_pm_tool(name)
        || crate::subagent::task_tool::TASK_TOOL_FAMILY.contains(&name)
}

impl Core {
    fn read_only_desk_turn(&self) -> bool {
        self.on_pm_home() && self.desk_view().is_some_and(|view| view.read_only())
    }

    pub(in crate::agent_session) fn is_pm(&self) -> bool {
        matches!(
            self.prompt_mode(),
            PromptMode::WorkMasterPm | PromptMode::WorkSubPm
        )
    }

    /// Also deny extension tools shadowing trusted built-in names. Tool names
    /// from a provider or a rewritten argument cannot grant a worker identity.
    pub(in crate::agent_session) fn pm_allows(&self, name: &str) -> bool {
        if name == "propose_context_edit" && !self.context_edits_available() {
            return false;
        }
        if name == pm_tools::GUIDE {
            return self.at_personal_desk()
                && self.remote_tools.is_none()
                && self.base_tools_override.is_none()
                && self
                    .with_session(crate::personal_home::portfolio::desk_root)
                    .is_some()
                && self.trusted_pm_tool(name)
                && !lock(&self.permissions)
                    .as_ref()
                    .is_some_and(|engine| engine.mode() == kiana_policy::PermissionMode::ReadOnly)
                && self.is_allowed_tool(name)
                && self.is_allowed_tool("dispatch_project")
                && self.trusted_pm_tool("dispatch_project")
                && self.is_declarable("dispatch_project")
                && self
                    .desk_view()
                    .is_none_or(|view| !view.read_only() && view.topic.is_none());
        }
        if self.is_reserved_tool(name) {
            return true;
        }
        // Focusing a private Work changes the discussion, never the execution
        // directory. Only the desk landing page can propose a project, and
        // only a focused Work can edit its management notes.
        if self.in_personal_workspace() {
            let allowed = match name {
                "AskUserQuestion" | "peek_artifact" | "wait" | "send_message_to_user" => true,
                "dispatch_project" => self.on_pm_home(),
                "edit_workbench" | "propose_context_edit" | "update_plan" => {
                    self.active_work_id().is_some()
                }
                _ => false,
            };
            if !allowed {
                return false;
            }
        } else if self.on_pm_home() && name == "ls" {
            return false;
        }
        self.trusted_pm_tool(name)
    }

    /// Host capabilities are stable across desk transitions. Invocation
    /// must additionally pass pm_allows and the per-turn budget.
    pub(in crate::agent_session) fn trusted_pm_tool(&self, name: &str) -> bool {
        management_tool(name)
            && !lock(&self.custom_tool_names).contains(name)
            && lock(&self.base_tool_definitions).contains_key(name)
    }

    /// Change the request copy only. The underlying resource loader and
    /// worker parent context must still see project instructions.
    pub(in crate::agent_session) fn restrict_pm_prompt(
        &self,
        input: &mut BuildSystemPromptOptions,
    ) {
        if self.is_pm()
            && let Some(names) = &mut input.selected_tools
        {
            names.retain(|name| self.pm_allows(name));
        }
        // Both PM landing pages are management surfaces. The loader
        // merges user, project and extension resources without full provenance.
        // Keep that bundle on the execution side and rebuild only the language
        // rule below. The original options remain available to focused work.
        if self.on_pm_home() || (self.is_pm() && self.in_personal_workspace()) {
            input.cwd = format!("{} Home", self.work_pm_label());
            input.context_files = None;
            input.skills = None;
            input.sections = None;
            input.custom_prompt = None;
            input.append_system_prompt = None;
        }
    }

    pub(in crate::agent_session) fn background_available(&self) -> bool {
        self.continuity
            .as_ref()
            .and_then(|continuity| continuity.background_manager())
            .is_some()
    }

    pub(in crate::agent_session) fn task_parameters_schema_now(&self) -> serde_json::Value {
        crate::subagent::task_tool::task_parameters_schema_for(
            self.is_pm(),
            self.background_available(),
        )
    }

    pub(in crate::agent_session) fn apply_dynamic_tool_parameters(&self, tool: &mut AgentTool) {
        if tool.name == crate::subagent::task_tool::TASK_TOOL_NAME {
            tool.parameters = self.task_parameters_schema_now();
        }
    }

    pub(in crate::agent_session) fn apply_dynamic_tool_declaration(
        &self,
        tool: &mut kiana_ai::types::Tool,
    ) {
        if tool.name == crate::subagent::task_tool::TASK_TOOL_NAME {
            tool.parameters = self.task_parameters_schema_now();
        }
    }

    pub(in crate::agent_session) fn apply_dynamic_tool_definition(
        &self,
        definition: &mut ToolDefinition,
    ) {
        if definition.name == crate::subagent::task_tool::TASK_TOOL_NAME {
            definition.parameters = self.task_parameters_schema_now();
        }
    }

    pub(in crate::agent_session) fn restrict_pm_request(&self, context: &mut AgentContext) {
        if let Some(tools) = &mut context.tools {
            for tool in tools.iter_mut() {
                self.apply_dynamic_tool_parameters(tool);
            }
        }
        if self.is_pm() {
            // Apply before scoped system declarations are rebuilt. The
            // second pass also covers tools added by a preparation hook.
            if self.read_only_desk_turn() {
                context.tools = Some(Vec::new());
                for message in &mut context.messages {
                    if let AgentMessage::Standard(Message::System(system)) = message {
                        system.tools_added = None;
                        system.tools_removed = None;
                    }
                }
            } else if let Some(tools) = &mut context.tools {
                tools.retain(|tool| self.pm_allows(&tool.name) && self.pm_can_offer(&tool.name));
            }
            self.collapse_old_peeks(&mut context.messages);
        }
    }

    pub(super) fn check_pm_call(&self, context: &BeforeToolCallContext) -> Option<String> {
        if !self.is_pm() {
            return None;
        }
        if self.read_only_desk_turn() {
            return Some("This desk review is read-only and does not allow tool calls.".to_owned());
        }
        let name = &context.tool_call.name;
        if !self.pm_allows(name) {
            if self.in_personal_workspace() {
                return Some(format!(
                    "The Personal PM desk cannot execute {name}. Project handoffs are available from :work home."
                ));
            }
            return Some(format!(
                "PM role cannot execute {name}. Delegate implementation and checks with task."
            ));
        }
        if name == "peek_artifact"
            && self.in_personal_workspace()
            && !context.args.get()["receipt_id"]
                .as_str()
                .is_some_and(|id| id.starts_with("artifact://"))
        {
            return Some("This desk may only inspect its own session archives.".into());
        }
        if name.starts_with("task_")
            && let Some(active) = self.active_work_id()
        {
            let args = context.args.get();
            let target = args
                .get("work_id")
                .and_then(|value| value.as_i64().or_else(|| value.as_str()?.parse().ok()));
            if target != Some(active.0) {
                return Some("Task control must target the focused Work.".into());
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn management_allowlist_denies_execution_and_unknown_tools() {
        for tool in [
            "task",
            "task_wait",
            "peek_source",
            "peek_artifact",
            "edit_workbench",
            "update_plan",
            "AskUserQuestion",
            "wait",
            "send_message_to_user",
        ] {
            assert!(management_tool(tool), "{tool}");
        }
        for tool in [
            "read",
            "edit",
            "apply_patch",
            "write",
            "bash",
            "notebook_edit",
            "codemode",
            "task_exec",
            "mcp__other__write",
            "custom",
        ] {
            assert!(!management_tool(tool), "{tool}");
        }
    }
}
