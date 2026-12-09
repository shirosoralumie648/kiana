//! Experimental Work workflows with an explicitly supplied command executor.

use std::rc::Rc;

use futures::future::LocalBoxFuture;
use kiana_session::work_pm_v2::{
    WorkActor, WorkProject, WorkProjectError, WorkWorkflowHost, WorkWorkflowRequest,
};
use kiana_session::workflow::{
    AgentInvocation, CommandInvocation, CommandOutput, WorkflowHost, WorkflowRun,
};
use serde_json::Value;

/// Run a governed workflow with a caller-supplied executor for its command nodes.
///
/// The executor is responsible for enforcing the approved commands and the read-only
/// frozen snapshot boundary. Agent nodes retain the production Work host's checks.
pub fn start_workflow_with_commands<F>(
    work: &WorkProject,
    actor: WorkActor,
    request: WorkWorkflowRequest,
    execute_command: F,
) -> Result<WorkflowRun, WorkProjectError>
where
    F: Fn(CommandInvocation) -> LocalBoxFuture<'static, Result<CommandOutput, String>> + 'static,
{
    let (governed, write_scope) = work.prepare_workflow_host(actor, request.packages)?;
    Ok(WorkflowRun::new(
        request.definition,
        request.run_id,
        request.inputs,
        write_scope,
        request.checkpoints,
        Rc::new(CommandHost {
            governed,
            execute_command,
        }),
    )?)
}

struct CommandHost<F> {
    governed: WorkWorkflowHost,
    execute_command: F,
}

#[async_trait::async_trait(?Send)]
impl<F> WorkflowHost for CommandHost<F>
where
    F: Fn(CommandInvocation) -> LocalBoxFuture<'static, Result<CommandOutput, String>>,
{
    async fn agent(&self, invocation: AgentInvocation) -> Result<Value, String> {
        self.governed.agent(invocation).await
    }

    async fn command(&self, invocation: CommandInvocation) -> Result<CommandOutput, String> {
        self.governed
            .check_revision()
            .map_err(|error| error.to_string())?;
        (self.execute_command)(invocation).await
    }

    async fn fleet(
        &self,
        members: Vec<AgentInvocation>,
        first_pass: bool,
    ) -> Result<Vec<Value>, String> {
        self.governed.fleet(members, first_pass).await
    }
}
