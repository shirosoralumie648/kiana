//! 在 Worker 自己的执行作用域内运行工具，并将未能完成的审批反馈给所属请求。

use super::*;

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
