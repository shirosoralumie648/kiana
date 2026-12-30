//! Host interfaces for session dispatch and deterministic command execution.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use futures::stream::{FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::subagent::IsolationMode;

tokio::task_local! {
    static OPERATION_ID: String;
    static OPERATION_MAY_WRITE: std::cell::Cell<bool>;
    static WORKFLOW_ENGLISH: bool;
}

/// Identifies the top-level workflow attempt during a host callback. A host
/// that supports idempotency can bind its own operations to this identity.
pub fn current_workflow_operation_id() -> Option<String> {
    OPERATION_ID.try_with(Clone::clone).ok()
}

pub(super) async fn with_operation_id<T>(id: &str, execute: impl Future<Output = T>) -> T {
    OPERATION_ID.scope(id.to_owned(), execute).await
}

pub(crate) fn mark_workflow_may_write() {
    let _ = OPERATION_MAY_WRITE.try_with(|effects| effects.set(true));
}

pub(super) async fn capture_effects<T>(
    english: bool,
    execute: impl Future<Output = T>,
) -> (T, bool) {
    let effects = std::cell::Cell::new(false);
    WORKFLOW_ENGLISH
        .scope(
            english,
            OPERATION_MAY_WRITE.scope(effects, async {
                let result = execute.await;
                (result, OPERATION_MAY_WRITE.with(std::cell::Cell::get))
            }),
        )
        .await
}

pub(super) const CANCEL_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
pub(super) const CANCELLED_MESSAGE: &str = "execution cancelled";

/// Resolved configuration and inputs for an agent node.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentInvocation {
    pub role: String,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub isolation: Option<IsolationMode>,
    pub write_scope: Vec<String>,
    pub prompt: String,
    pub inputs: Value,
    pub output_schema: Value,
    pub timeout_ms: Option<u64>,
    pub retries: u32,
}

/// A read-only comparison, captured separately from the node's typed outputs.
/// Advisory text is never used to authorize a gate or select a transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetReview {
    pub node_id: String,
    pub reviewer: String,
    pub preferred_agent: Option<String>,
    pub preferred_hypothesis: Option<String>,
    pub rationale: String,
    pub falsified_hypotheses: Vec<String>,
}

/// Ordinary fleet hosts produce only outputs. A governed comparison can
/// supply an independently validated review in the same checkpoint.
pub struct FleetStep {
    pub outputs: Vec<Value>,
    pub review: Option<FleetReview>,
}

/// Host-only information is kept out of template variables and model output.
/// Only the session's governed command runner can issue a Work receipt.
pub struct CommandStep {
    pub output: CommandOutput,
    pub(crate) proof: Option<CommandProof>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CommandProof {
    pub(crate) work_revision: u64,
    pub(crate) evidence: crate::subagent::work::WorkEvidence,
    pub(crate) context: crate::receipt::ReceiptContext,
}

/// Resolved command arguments, snapshot input, and time limit for a command node.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandInvocation {
    pub argv: Vec<String>,
    pub snapshot: Option<Value>,
    pub timeout_ms: Option<u64>,
}

/// Host command result with output streams, exit status, and execution receipt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandOutput {
    pub snapshot: Option<Value>,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
    pub receipt: Value,
}

impl CommandInvocation {
    /// Execute argv in a directory already authorized and resolved by the host.
    /// The caller owns sandbox and snapshot authorization policy.
    pub async fn run_at(&self, cwd: &Path) -> Result<CommandOutput, String> {
        self.run_at_with_cancel(cwd, &CancellationToken::new())
            .await
    }

    /// Execute argv in a directory already authorized and resolved by the host,
    /// terminating the child process when `cancel` fires or `timeout_ms` elapses.
    #[expect(
        clippy::disallowed_methods,
        reason = "workflow 子进程需保留 program、参数、取消与输出语义"
    )]
    pub async fn run_at_with_cancel(
        &self,
        cwd: &Path,
        cancel: &CancellationToken,
    ) -> Result<CommandOutput, String> {
        if cancel.is_cancelled() {
            return Err(CANCELLED_MESSAGE.into());
        }
        let (program, args) = self.argv.split_first().ok_or("command argv is empty")?;
        let mut command = tokio::process::Command::new(program);
        command
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let result = with_timeout_and_cancel(self.timeout_ms, cancel, async {
            command.output().await.map_err(|error| error.to_string())
        })
        .await?;
        Ok(CommandOutput {
            snapshot: self.snapshot.clone(),
            stdout: String::from_utf8_lossy(&result.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&result.stderr).into_owned(),
            exit_code: result.status.code(),
            receipt: json!({ "argv": self.argv, "success": result.status.success() }),
        })
    }
}

/// Result of inspecting the host's original attempt by operation ID.
pub enum AgentRecovery {
    Unknown,
    Completed(Value),
    /// The host verified that the request was never sent.
    NotDispatched,
    /// Repeating this operation cannot write externally or incur repeat charges.
    ReadOnly,
}

/// All futures run on the caller's LocalSet. Implementations own enforcement for
/// execution resources, tool dispatch and the immutable snapshots they expose.
#[allow(clippy::double_must_use)] // async_trait adds must_use to the boxed future.
#[async_trait::async_trait(?Send)]
pub trait WorkflowHost {
    /// An optional live authorization check for hosts governed by a mutable
    /// ledger. The workflow must await this before committing a control
    /// operation or dispatching the next node, including after a restart.
    fn authorization(&self) -> Option<futures::future::LocalBoxFuture<'_, Result<(), String>>> {
        None
    }

    /// Check an earlier agent attempt without issuing the original request.
    async fn recover_agent(
        &self,
        _run_id: &str,
        _node_id: &str,
        _operation_id: &str,
    ) -> Result<AgentRecovery, String> {
        Ok(AgentRecovery::Unknown)
    }

    /// Native adapters can record exact admitted effects for the live node.
    /// Uninstrumented hosts remain conservatively effectful.
    #[doc(hidden)]
    fn tracks_agent_effects(&self) -> bool {
        false
    }

    /// Language of workflow diagnostics. Generic and older hosts default to English.
    #[doc(hidden)]
    fn workflow_uses_english(&self) -> bool {
        true
    }

    /// Enables configured retries only for verified repeat-safe invocations.
    fn can_retry_agent(&self, _invocation: &AgentInvocation) -> bool {
        false
    }

    async fn agent(&self, invocation: AgentInvocation) -> Result<Value, String>;

    async fn command(&self, invocation: CommandInvocation) -> Result<CommandOutput, String>;

    /// Resolve one result per member in declaration order, or the first successful
    /// result. The Fleet adapter cancels its outstanding agents after first pass.
    async fn fleet(
        &self,
        members: Vec<AgentInvocation>,
        first_pass: bool,
    ) -> Result<Vec<Value>, String> {
        if first_pass {
            let mut pending = members
                .into_iter()
                .map(|member| invoke_agent(self, member))
                .collect::<FuturesUnordered<_>>();
            let mut last_error = None;
            while let Some(result) = pending.next().await {
                match result {
                    Ok(value) => return Ok(vec![value]),
                    Err(error) => last_error = Some(error),
                }
            }
            return Err(last_error.unwrap_or_else(|| "fleet has no members".into()));
        }
        futures::future::join_all(members.into_iter().map(|member| invoke_agent(self, member)))
            .await
            .into_iter()
            .collect()
    }

    /// Execute an agent invocation while propagating explicit cancellation.
    async fn agent_with_cancel(
        &self,
        invocation: AgentInvocation,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        with_cancel(cancel, self.agent(invocation)).await
    }

    /// Execute a command invocation while propagating explicit cancellation.
    async fn command_with_cancel(
        &self,
        invocation: CommandInvocation,
        cancel: &CancellationToken,
    ) -> Result<CommandOutput, String> {
        with_cancel(cancel, self.command(invocation)).await
    }

    /// The default host cannot attest a Work check. A governed host binds its
    /// signed receipt to this execution and position on the active graph path.
    async fn command_step(
        &self,
        _run_id: &str,
        _node_id: &str,
        _seq: u64,
        invocation: CommandInvocation,
        cancel: &CancellationToken,
    ) -> Result<CommandStep, String> {
        Ok(CommandStep {
            output: self.command_with_cancel(invocation, cancel).await?,
            proof: None,
        })
    }

    /// Execute a fleet fan-out while propagating explicit cancellation.
    async fn fleet_with_cancel(
        &self,
        members: Vec<AgentInvocation>,
        first_pass: bool,
        cancel: &CancellationToken,
    ) -> Result<Vec<Value>, String> {
        with_cancel(cancel, self.fleet(members, first_pass)).await
    }

    async fn fleet_step(
        &self,
        _node_id: &str,
        members: Vec<AgentInvocation>,
        first_pass: bool,
        cancel: &CancellationToken,
    ) -> Result<FleetStep, String> {
        Ok(FleetStep {
            outputs: self.fleet_with_cancel(members, first_pass, cancel).await?,
            review: None,
        })
    }
}

pub(super) async fn invoke_agent<H: WorkflowHost + ?Sized>(
    host: &H,
    agent: AgentInvocation,
) -> Result<Value, String> {
    invoke_agent_with_cancel(host, agent, &CancellationToken::new()).await
}

pub(super) async fn invoke_agent_with_cancel<H: WorkflowHost + ?Sized>(
    host: &H,
    agent: AgentInvocation,
    cancel: &CancellationToken,
) -> Result<Value, String> {
    if !host.tracks_agent_effects() {
        mark_workflow_may_write();
    }
    let retries = if host.can_retry_agent(&agent) {
        agent.retries
    } else {
        0
    };
    let mut attempt = 0;
    loop {
        if cancel.is_cancelled() {
            return Err(CANCELLED_MESSAGE.into());
        }
        let attempt_agent = agent.clone();
        let result = run_with_timeout_and_cancel(agent.timeout_ms, cancel, |child| async move {
            host.agent_with_cancel(attempt_agent, &child).await
        })
        .await
        .and_then(|value| check_schema(&agent.output_schema, value));
        if result.is_ok() || cancel.is_cancelled() || attempt >= retries {
            return result;
        }
        attempt += 1;
    }
}

pub(crate) async fn with_cancel<T>(
    cancel: &CancellationToken,
    future: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    if cancel.is_cancelled() {
        return Err(CANCELLED_MESSAGE.into());
    }
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(CANCELLED_MESSAGE.into()),
        result = future => result,
    }
}

pub(super) async fn with_timeout<T>(
    timeout_ms: Option<u64>,
    future: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    match timeout_ms {
        Some(milliseconds) => tokio::time::timeout(Duration::from_millis(milliseconds), future)
            .await
            .map_err(|_| format!("execution timed out after {milliseconds} ms"))?,
        None => future.await,
    }
}

pub(super) async fn with_timeout_and_cancel<T>(
    timeout_ms: Option<u64>,
    cancel: &CancellationToken,
    future: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    if cancel.is_cancelled() {
        return Err(CANCELLED_MESSAGE.into());
    }
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(CANCELLED_MESSAGE.into()),
        result = with_timeout(timeout_ms, future) => result,
    }
}

pub(super) async fn run_with_timeout_and_cancel<T, F>(
    timeout_ms: Option<u64>,
    parent_cancel: &CancellationToken,
    make_future: impl FnOnce(CancellationToken) -> F,
) -> Result<T, String>
where
    F: Future<Output = Result<T, String>>,
{
    if parent_cancel.is_cancelled() {
        return Err(CANCELLED_MESSAGE.into());
    }
    let child = parent_cancel.child_token();
    let _cancel_on_drop = child.clone().drop_guard();
    let fut = make_future(child.clone());
    tokio::pin!(fut);
    match timeout_ms {
        Some(milliseconds) => {
            let sleep = tokio::time::sleep(Duration::from_millis(milliseconds));
            tokio::pin!(sleep);
            tokio::select! {
                biased;
                result = &mut fut => result,
                () = child.cancelled() => {
                    let _ = tokio::time::timeout(CANCEL_DRAIN_TIMEOUT, &mut fut).await;
                    Err(CANCELLED_MESSAGE.into())
                }
                () = &mut sleep => {
                    child.cancel();
                    let _ = tokio::time::timeout(CANCEL_DRAIN_TIMEOUT, &mut fut).await;
                    Err(format!("execution timed out after {milliseconds} ms"))
                }
            }
        }
        None => tokio::select! {
            biased;
            result = &mut fut => result,
            () = child.cancelled() => {
                let _ = tokio::time::timeout(CANCEL_DRAIN_TIMEOUT, &mut fut).await;
                Err(CANCELLED_MESSAGE.into())
            }
        },
    }
}

pub(crate) fn check_schema(schema: &Value, value: Value) -> Result<Value, String> {
    if schema.is_null() || kiana_ai::utils::validation::check_json_schema(schema, &value) {
        Ok(value)
    } else {
        let message = if WORKFLOW_ENGLISH.try_with(|en| *en).unwrap_or(true) {
            "output does not match the declared schema"
        } else {
            "输出不符合声明的格式"
        };
        Err(message.into())
    }
}
