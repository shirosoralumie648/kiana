//! Workflow host adapter backed by the session Fleet runtime.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use futures::stream::{FuturesUnordered, StreamExt};
use kiana_core::shell::shell_quote;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::agent_session::{AgentSession, ExecuteBashOptions};
use crate::fleet::{AgentId, AgentStatus, CancelPolicy, Fleet, SpawnRequest, WorkflowOutputRetry};

use super::host::{
    AgentInvocation, AgentRecovery, CANCEL_DRAIN_TIMEOUT, CANCELLED_MESSAGE, CommandInvocation,
    CommandOutput, WorkflowHost, check_schema, mark_workflow_may_write, with_timeout_and_cancel,
};

type CommandAuthorization = dyn Fn(&CommandInvocation) -> Result<PathBuf, String>;

enum CommandHost {
    Authorized(Box<CommandAuthorization>),
    Session {
        session: AgentSession,
        owner: String,
        root: PathBuf,
    },
}

/// Route agents through Fleet's authority, isolation, and lifecycle checks.
/// The command authorization callback receives the exact argv and snapshot and
/// resolves the directory for that command.
pub struct FleetWorkflowHost {
    fleet: Fleet,
    parent: Option<AgentId>,
    commands: CommandHost,
}

impl FleetWorkflowHost {
    /// Binds a workflow host to a Fleet and a command authorization callback.
    pub fn new(
        fleet: Fleet,
        parent: Option<AgentId>,
        authorize_command: impl Fn(&CommandInvocation) -> Result<PathBuf, String> + 'static,
    ) -> Self {
        Self {
            fleet,
            parent,
            commands: CommandHost::Authorized(Box::new(authorize_command)),
        }
    }

    /// Use the originating session's shell policy and sandbox for workspace commands.
    pub fn for_session(fleet: Fleet, session: AgentSession, root: PathBuf) -> Self {
        let owner = session.session_id();
        Self {
            fleet,
            parent: None,
            commands: CommandHost::Session {
                session,
                owner,
                root,
            },
        }
    }

    /// Work checks require a real session. Custom callbacks and injected
    /// workflow hosts cannot issue acceptance receipts.
    pub(crate) fn command_session(&self) -> Result<(&AgentSession, &Path), String> {
        let CommandHost::Session {
            session,
            owner,
            root,
        } = &self.commands
        else {
            return Err("Missing Work command session".into());
        };
        check_owner(session, owner)?;
        Ok((session, root))
    }

    fn request(&self, invocation: &AgentInvocation) -> Result<SpawnRequest, String> {
        let task = format!(
            "{}\n\nWorkflow inputs:\n{}\n\nOutput schema:\n{}",
            invocation.prompt,
            kiana_json::stringify_native(&invocation.inputs),
            kiana_json::stringify_native(&invocation.output_schema)
        );
        let mut request = SpawnRequest::new(&invocation.role, task);
        request.parent_id = self.parent;
        request.overrides.model.clone_from(&invocation.model);
        request.overrides.thinking.clone_from(&invocation.thinking);
        request.overrides.write_scope = Some(invocation.write_scope.clone());
        request.isolation = invocation.isolation;
        request.workflow_output = Some(WorkflowOutputRetry {
            schema: invocation.output_schema.clone(),
            remaining: invocation.retries,
        });
        if let CommandHost::Session { session, owner, .. } = &self.commands {
            check_owner(session, owner)?;
            session
                .work_engine()
                .prepare_agent_workflow_node(&mut request)?;
        }
        Ok(request)
    }

    /// Approximate retry eligibility without launching an agent. Live admission
    /// repeats the checks with the resolved request and actual Fleet.
    pub(crate) fn preview_agent_retry(
        &self,
        role: &str,
        isolation: Option<crate::subagent::IsolationMode>,
        write_scope: &[String],
    ) -> Option<bool> {
        let invocation = AgentInvocation {
            role: role.into(),
            isolation,
            write_scope: write_scope.to_vec(),
            model: None,
            thinking: None,
            inputs: Value::Null,
            output_schema: Value::Null,
            prompt: String::new(),
            timeout_ms: None,
            retries: 0,
        };
        self.fleet
            .preview_workflow_read_only(self.request(&invocation).ok()?)
    }

    fn record_effects(&self, ids: &[AgentId]) {
        if ids
            .iter()
            .any(|id| !self.fleet.workflow_agent_is_read_only(*id))
        {
            mark_workflow_may_write();
        }
    }

    async fn finish(&self, id: AgentId) -> Result<Value, String> {
        let snapshot = self
            .fleet
            .wait(id)
            .await
            .map_err(|error| error.to_string())?;
        let read = self.fleet.read(id).map_err(|error| error.to_string())?;
        if snapshot.status == AgentStatus::Completed {
            Ok(read.output.unwrap_or(Value::Null))
        } else {
            Err(read.receipt.map_or_else(
                || format!("fleet agent {id} ended with {:?}", snapshot.status),
                |receipt| receipt.conclusion,
            ))
        }
    }

    async fn finish_member(
        &self,
        active: &ActiveAgents<'_>,
        id: AgentId,
        member: AgentInvocation,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        let result = with_timeout_and_cancel(member.timeout_ms, cancel, self.finish(id))
            .await
            .and_then(|value| check_schema(&member.output_schema, value));
        if result.is_ok() {
            active.remove(id);
        } else {
            active.cancel(id).await;
        }
        result
    }
}

#[async_trait::async_trait(?Send)]
impl WorkflowHost for FleetWorkflowHost {
    fn tracks_agent_effects(&self) -> bool {
        true
    }

    fn workflow_uses_english(&self) -> bool {
        match &self.commands {
            CommandHost::Session { session, .. } => session.ui_uses_english(),
            CommandHost::Authorized(_) => true,
        }
    }

    async fn recover_agent(
        &self,
        run_id: &str,
        node_id: &str,
        operation_id: &str,
    ) -> Result<AgentRecovery, String> {
        if let CommandHost::Session { session, owner, .. } = &self.commands {
            check_owner(session, owner)?;
        }
        let Some(id) = self
            .fleet
            .completed_workflow_agent(run_id, node_id, operation_id, None)
        else {
            return Ok(AgentRecovery::Unknown);
        };
        let read = self.fleet.read(id).map_err(|error| error.to_string())?;
        Ok(AgentRecovery::Completed(read.output.unwrap_or(Value::Null)))
    }

    async fn agent(&self, invocation: AgentInvocation) -> Result<Value, String> {
        self.agent_with_cancel(invocation, &CancellationToken::new())
            .await
    }

    async fn command(&self, invocation: CommandInvocation) -> Result<CommandOutput, String> {
        self.command_with_cancel(invocation, &CancellationToken::new())
            .await
    }

    async fn fleet(
        &self,
        members: Vec<AgentInvocation>,
        first_pass: bool,
    ) -> Result<Vec<Value>, String> {
        self.fleet_with_cancel(members, first_pass, &CancellationToken::new())
            .await
    }

    async fn agent_with_cancel(
        &self,
        invocation: AgentInvocation,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        if cancel.is_cancelled() {
            return Err(CANCELLED_MESSAGE.into());
        }
        let mut ids = self
            .fleet
            .spawn_workflow(vec![self.request(&invocation)?], invocation.retries, cancel)
            .await
            .map_err(|error| error.to_string())?;
        self.record_effects(&ids);
        let id = ids.remove(0);
        let active = ActiveAgents::new(&self.fleet, [id]);
        let result = with_timeout_and_cancel(invocation.timeout_ms, cancel, self.finish(id)).await;
        if result.is_err() {
            active.cancel(id).await;
        } else {
            active.remove(id);
        }
        result
    }

    async fn command_with_cancel(
        &self,
        invocation: CommandInvocation,
        cancel: &CancellationToken,
    ) -> Result<CommandOutput, String> {
        match &self.commands {
            CommandHost::Authorized(authorize) => {
                invocation
                    .run_at_with_cancel(&authorize(&invocation)?, cancel)
                    .await
            }
            CommandHost::Session {
                session,
                owner,
                root,
            } => {
                check_owner(session, owner)?;
                run_session_command(session, root, invocation, cancel).await
            }
        }
    }

    async fn fleet_with_cancel(
        &self,
        members: Vec<AgentInvocation>,
        first_pass: bool,
        cancel: &CancellationToken,
    ) -> Result<Vec<Value>, String> {
        if cancel.is_cancelled() {
            return Err(CANCELLED_MESSAGE.into());
        }
        let requests = members
            .iter()
            .map(|member| self.request(member))
            .collect::<Result<_, _>>()?;
        let retries = members
            .iter()
            .map(|member| member.retries)
            .min()
            .unwrap_or(0);
        let ids = self
            .fleet
            .spawn_workflow(requests, retries, cancel)
            .await
            .map_err(|error| error.to_string())?;
        self.record_effects(&ids);
        let active = ActiveAgents::new(&self.fleet, ids.iter().copied());
        if cancel.is_cancelled() {
            active.cancel_remaining().await;
            return Err(CANCELLED_MESSAGE.into());
        }
        let attempts = ids
            .into_iter()
            .zip(members)
            .map(|(id, member)| self.finish_member(&active, id, member, cancel));
        if !first_pass {
            let results: Result<Vec<Value>, String> = futures::future::join_all(attempts)
                .await
                .into_iter()
                .collect();
            if cancel.is_cancelled() {
                active.cancel_remaining().await;
                return Err(CANCELLED_MESSAGE.into());
            }
            return results;
        }

        let mut pending = attempts.collect::<FuturesUnordered<_>>();
        let mut last_error = None;
        while let Some(result) = pending.next().await {
            if cancel.is_cancelled() {
                drop(pending);
                active.cancel_remaining().await;
                return Err(CANCELLED_MESSAGE.into());
            }
            match result {
                Ok(value) => {
                    drop(pending);
                    active.cancel_remaining().await;
                    return Ok(vec![value]);
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| "fleet has no members".to_owned()))
    }
}

fn check_owner(session: &AgentSession, owner: &str) -> Result<(), String> {
    if session.session_id() != owner {
        return Err("Workflow belongs to another conversation".into());
    }
    if let Some(refusal) = session.execution_refusal() {
        return Err(refusal.to_string());
    }
    Ok(())
}

async fn run_session_command(
    session: &AgentSession,
    root: &Path,
    invocation: CommandInvocation,
    cancel: &CancellationToken,
) -> Result<CommandOutput, String> {
    if cancel.is_cancelled() {
        return Err(CANCELLED_MESSAGE.into());
    }
    if invocation
        .snapshot
        .as_ref()
        .is_some_and(|value| !value.is_null())
    {
        return Err("No verified candidate is registered for this workflow command".into());
    }
    if invocation.argv.is_empty() {
        return Err("command argv is empty".into());
    }
    let root_text = root
        .to_str()
        .ok_or("Workflow workspace path is not UTF-8")?;
    let arguments = invocation
        .argv
        .iter()
        .map(|arg| shell_quote(arg))
        .collect::<Vec<_>>()
        .join(" ");
    // The permission analyzer can recover the literal argv behind `command`.
    // It treats `exec` conservatively as dynamic shell code.
    let command = format!("command -- {arguments}");
    // Avoid adding a directory change when the shell already starts at the
    // workflow root. A configured prefix can change the directory before argv.
    let launch = (session.permission_request_resolver())("bash", json!({}), true)
        .ok_or("Workflow session is unavailable")?;
    let needs_cd = launch.cwd != root
        || session
            .settings_manager()
            .get_shell_command_prefix()
            .is_some_and(|prefix| !prefix.is_empty());
    let command = if needs_cd {
        format!("cd -- {} && {command}", shell_quote(root_text))
    } else {
        command
    };
    let bash_cancel = cancel.child_token();
    let exec = session.execute_bash_with_cancel(
        command,
        None,
        Some(ExecuteBashOptions {
            exclude_from_context: Some(true),
            ..Default::default()
        }),
        bash_cancel.clone(),
    );
    tokio::pin!(exec);
    let _abort_guard = bash_cancel.clone().drop_guard();
    let result = match invocation.timeout_ms {
        Some(milliseconds) => {
            let sleep = tokio::time::sleep(Duration::from_millis(milliseconds));
            tokio::pin!(sleep);
            tokio::select! {
                biased;
                result = &mut exec => result.map_err(|error| error.to_string()),
                () = cancel.cancelled() => {
                    abort_and_drain(&bash_cancel, exec.as_mut()).await;
                    Err(CANCELLED_MESSAGE.into())
                }
                () = &mut sleep => {
                    abort_and_drain(&bash_cancel, exec.as_mut()).await;
                    Err(format!("execution timed out after {milliseconds} ms"))
                }
            }
        }
        None => tokio::select! {
            biased;
            result = &mut exec => result.map_err(|error| error.to_string()),
            () = cancel.cancelled() => {
                abort_and_drain(&bash_cancel, exec.as_mut()).await;
                Err(CANCELLED_MESSAGE.into())
            }
        },
    };
    let result = result?;
    if result.cancelled {
        return Err(CANCELLED_MESSAGE.into());
    }
    Ok(CommandOutput {
        snapshot: invocation.snapshot,
        stdout: result.output,
        stderr: String::new(),
        exit_code: result.exit_code,
        receipt: json!({
            "argv": invocation.argv, "success": result.exit_code == Some(0),
            "truncated": result.truncated, "combined_output": true,
        }),
    })
}

async fn abort_and_drain<F: Future>(cancel: &CancellationToken, exec: Pin<&mut F>) {
    cancel.cancel();
    let _ = tokio::time::timeout(CANCEL_DRAIN_TIMEOUT, exec).await;
}

struct ActiveAgents<'a> {
    fleet: &'a Fleet,
    ids: RefCell<BTreeSet<AgentId>>,
}

impl<'a> ActiveAgents<'a> {
    fn new(fleet: &'a Fleet, ids: impl IntoIterator<Item = AgentId>) -> Self {
        Self {
            fleet,
            ids: RefCell::new(ids.into_iter().collect()),
        }
    }

    fn remove(&self, id: AgentId) {
        self.ids.borrow_mut().remove(&id);
    }

    async fn cancel(&self, id: AgentId) {
        if self.is_active(id) {
            let _ = self.fleet.cancel(id, CancelPolicy::Retain).await;
        }
        self.remove(id);
    }

    async fn cancel_remaining(&self) {
        let ids: Vec<_> = self.ids.borrow().iter().copied().collect();
        futures::future::join_all(ids.into_iter().map(|id| self.cancel(id))).await;
    }

    fn is_active(&self, id: AgentId) -> bool {
        self.fleet
            .inspect(id)
            .is_ok_and(|snapshot| !snapshot.status.is_terminal())
    }
}

impl Drop for ActiveAgents<'_> {
    fn drop(&mut self) {
        for &id in self.ids.borrow().iter() {
            if self.is_active(id) {
                let _ = self.fleet.request_cancel(id, CancelPolicy::Retain);
            }
        }
    }
}
