use super::*;

impl SubagentRuntime {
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
