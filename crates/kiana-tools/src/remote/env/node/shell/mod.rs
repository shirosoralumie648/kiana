use super::*;

pub(super) mod config;
mod execution;
mod spill;

pub(super) use config::kill_process_tree;
#[async_trait]
impl Shell for NodeExecutionEnv {
    async fn exec(
        &self,
        command: ShellCommand,
        options: Option<&ShellExecOptions>,
        context: &dyn Context,
    ) -> Result<ShellExecResult, ExecutionError> {
        self.exec_impl(command, options, context).await
    }

    async fn cleanup(&self, context: &dyn Context) {
        NodeExecutionEnv::cleanup(self, context).await;
    }
}
