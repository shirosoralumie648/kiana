//! 在 Worker 自己的执行作用域内运行工具，并将未能完成的审批反馈给所属请求。

use super::*;
use crate::subagent::canonical_tool::CanonicalToolId;

/// 工具是否可按内置能力分类：基础内建工具，或确认来自内置扩展的 `internal_docs`。
pub(super) fn tool_is_builtin(parent: &SubagentParentContext, tool_name: &str) -> bool {
    (CanonicalToolId::parse(tool_name).is_builtin()
        && !parent.custom_tools.iter().any(|name| name == tool_name))
        || (tool_name == "internal_docs"
            && parent
                .bundled_extension_tools
                .iter()
                .any(|name| name == tool_name))
}

impl SubagentRuntime {
    /// Approval callbacks can finish a worker before dispatch returns. Record
    /// the same typed blocker here and on direct policy denial so the first
    /// terminal event always carries the PM's stop condition.
    pub(super) fn fail_approval(&self, error: String) {
        if self.options.pm_assignment {
            self.try_set_terminal(
                SubagentTerminalState::failed(format!(
                    "{error}. Return the blocker to the PM. Do not retry or rephrase a denied operation."
                ))
                .with_stop_reason(crate::subagent::SubagentStopReason::PermissionDenied),
            );
        } else {
            self.fail(error);
        }
    }

    pub(super) async fn execute_in_worker_scope<F: std::future::Future>(
        &self,
        approval: SubagentToolApproval,
        execution: F,
    ) -> F::Output {
        let dispatcher = Arc::new(
            crate::subagent::NestedToolScope::new(
                self.tool_pool.all(),
                self.permissions.snapshot(),
                self.parent.cwd.clone(),
                self.parent.custom_tools.iter().cloned().collect(),
                self.parent.shell_command_prefix.clone(),
                Arc::clone(&self.scope_active),
            )
            .with_bundled_extension_tools(
                self.parent
                    .bundled_extension_tools
                    .iter()
                    .cloned()
                    .collect(),
            )
            .with_hooks(self.tool_hooks.clone(), approval)
            .with_worker_tools(self.worker_tools.clone()),
        );
        let scope = kiana_extensions::NestedToolScopeValue { dispatcher };
        self.worker_tools
            .scope(kiana_extensions::with_nested_tool_scope(
                scope,
                kiana_extensions::with_cwd_override(self.parent.cwd.clone(), execution),
            ))
            .await
    }
}

impl From<&SubagentRuntime> for SubagentToolApproval {
    fn from(runtime: &SubagentRuntime) -> Self {
        Self {
            broker: runtime.options.approval_broker.clone(),
            binding: runtime.options.approval_binding.clone(),
            edit_check: runtime.edit_check.clone(),
        }
    }
}

impl SubagentToolApproval {
    pub(super) async fn check_edit(
        &self,
        request: &PermissionRequest,
        signal: Option<&CancellationToken>,
    ) -> Result<(), SubagentError> {
        if request.builtin
            && !request.remote
            && request.tool_name == "edit"
            && let Some(check) = &self.edit_check
        {
            kiana_tools::edit::preflight::check(
                check.policy.clone(),
                &check.registry,
                &check.scope_id,
                &request.args,
                check.allow_read.clone(),
                signal,
            )
            .await
            .map_err(|block| SubagentError::ToolFailed {
                tool: request.tool_name.clone(),
                message: block.to_string(),
            })?;
        }
        Ok(())
    }
}
