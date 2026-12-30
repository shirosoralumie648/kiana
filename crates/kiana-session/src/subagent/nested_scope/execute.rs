//! 在父调用所提供的上下文中执行嵌套工具，沿用执行作用域的权限和用量约束。

use super::*;

impl NestedToolScope {
    pub(super) async fn execute_tool(
        &self,
        call: &SubagentToolCall<'_>,
        args: &JsonValue,
        hook_ask: Option<String>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
        let tool_name = call.name;
        let canonical = CanonicalToolId::parse(tool_name);
        if !self.permissions.allows_tool(&canonical, tool_name) {
            return Err(Self::tool_unavailable(
                tool_name,
                "the subagent's tools/disallowedTools do not allow it",
            ));
        }
        let Some(tool) = self.tools.get(tool_name) else {
            return Err(Self::tool_unavailable(
                tool_name,
                "not present in the subagent tool pool",
            ));
        };
        let builtin = !self.custom_tool_names.contains(tool_name)
            || (tool_name == "internal_docs" && self.bundled_extension_tools.contains(tool_name));
        let permission_args = crate::agent_session::Core::tool_permission_args(
            tool_name,
            builtin,
            args.clone(),
            self.shell_prefix.as_deref(),
        );
        let cwd = crate::agent_session::Core::permission_shell_workdir(
            tool_name,
            builtin,
            &permission_args,
            &self.cwd,
        )
        .unwrap_or_else(|| self.cwd.clone());
        let request =
            PermissionRequest::from_tool_call_with(tool_name, &permission_args, &cwd, builtin);
        match self.permissions.evaluate(&request) {
            SubagentPermissionDecision::Allow { .. } => {}
            SubagentPermissionDecision::Deny { reason } => {
                return Err(Self::permission_denied(tool_name, reason));
            }
            SubagentPermissionDecision::NeedsApproval { prompt, reason } if hook_ask.is_none() => {
                return Err(Self::permission_denied(
                    tool_name,
                    format!("approval required ({reason}): {prompt}"),
                ));
            }
            SubagentPermissionDecision::NeedsApproval { .. } => {}
        }
        let approved = match hook_ask {
            Some(reason) => Some(
                call.request_approval(
                    &self.approval,
                    &self.permissions,
                    &request,
                    args,
                    (reason.clone(), reason, false),
                    |_, _| {},
                )
                .await
                .map_err(|error| Self::hook_error(tool_name, error))?,
            ),
            None => None,
        };
        self.ensure_active(tool_name)?;
        if let Some(approved) = &approved {
            approved
                .record_dispatch(call)
                .map_err(|error| Self::permission_denied(tool_name, error))?;
        }

        let execution = tool
            .execute
            .execute(call.id, args.clone(), call.signal, on_update);
        let execution = kiana_extensions::with_cwd_override(self.cwd.clone(), execution);
        let result = match &self.worker_tools {
            Some(tools) => tools.scope(execution).await,
            None => execution.await,
        };
        if let Some(approved) = approved
            && let Err(error) = approved.record_result(
                call,
                result
                    .as_ref()
                    .is_ok_and(|result| result.is_error != Some(true)),
            )
        {
            kiana_core::tracing::warn!(target: "kiana::subagent_approval", "{error}");
        }
        result
    }
}
