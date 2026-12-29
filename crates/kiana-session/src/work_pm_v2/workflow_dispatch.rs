//! AF-S2 workflow graph, checkpoint, and live-control lifecycle for governed Work.

mod command;

use std::collections::BTreeMap;
use std::rc::Rc;

use futures::stream::{FuturesUnordered, StreamExt};
use kiana_core::storage::workflow_checkpoint::WorkflowCheckpointStore;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::fleet::{AgentId, AgentStatus, WorkflowOutputRetry, scope};
use crate::workflow::{
    AgentInvocation, CommandInvocation, CommandOutput, FleetReview, FleetStep, FleetWorkflowHost,
    WorkflowDefinition, WorkflowHost, WorkflowRun, check_schema, mark_workflow_may_write,
    with_cancel,
};

use super::dispatch::ActiveFleetAgents;
use super::project::{blocked, invalid};
use super::ultra_work::Exploration;
use super::{PlanRevision, WorkActor, WorkPackage, WorkProject, WorkProjectError, WorkStrategy};

/// Workflow graph, inputs, checkpoints, and approved packages for governed execution.
pub struct WorkWorkflowRequest {
    pub definition: WorkflowDefinition,
    pub run_id: String,
    pub inputs: Value,
    pub checkpoints: WorkflowCheckpointStore,
    /// One approved package template per worker role. Node inputs can narrow the template.
    pub packages: Vec<WorkPackage>,
}

/// Workflow host that enforces the governed Work plan and worker packages.
#[doc(hidden)]
pub struct WorkWorkflowHost {
    work: WorkProject,
    revision: PlanRevision,
    packages: BTreeMap<String, WorkPackage>,
    command_host: Option<FleetWorkflowHost>,
    owner: Option<(crate::AgentSession, String, u64)>,
}

impl WorkProject {
    /// Creates a workflow run bound to the current Work plan revision.
    pub fn start_workflow(
        &self,
        actor: WorkActor,
        request: WorkWorkflowRequest,
    ) -> Result<WorkflowRun, WorkProjectError> {
        let (host, write_scope) = self.prepare_workflow_host(actor, request.packages)?;
        Ok(WorkflowRun::new(
            request.definition,
            request.run_id,
            request.inputs,
            write_scope,
            request.checkpoints,
            Rc::new(host),
        )?)
    }

    /// Validates approved packages and builds the host for a governed workflow.
    #[doc(hidden)]
    pub fn prepare_workflow_host(
        &self,
        actor: WorkActor,
        approved_packages: Vec<WorkPackage>,
    ) -> Result<(WorkWorkflowHost, Vec<String>), WorkProjectError> {
        let revision = self.dispatch_revision()?;
        let mut packages = BTreeMap::new();
        for package in approved_packages {
            self.prepare_request(actor, revision, &package)?;
            if packages
                .insert(package.charter.base_template.clone(), package)
                .is_some()
            {
                return Err(invalid(
                    "workflow requires unique charter templates by role",
                ));
            }
        }
        let host = WorkWorkflowHost {
            work: self.clone(),
            revision,
            packages,
            command_host: None,
            owner: None,
        };
        Ok((host, self.0.authority.rules.write_scope.clone()))
    }
}

impl WorkWorkflowHost {
    pub(crate) fn with_work_owner(mut self, session: crate::AgentSession, revision: u64) -> Self {
        let id = session.session_id();
        self.owner = Some((session, id, revision));
        self
    }

    pub(crate) fn with_command_host(mut self, command_host: FleetWorkflowHost) -> Self {
        self.command_host = Some(command_host);
        self
    }

    /// Checks that the Work plan revision still matches the one approved for this workflow.
    #[doc(hidden)]
    pub fn check_revision(&self) -> Result<(), WorkProjectError> {
        if self.work.dispatch_revision()? != self.revision {
            return Err(blocked("workflow's Work plan revision is stale"));
        }
        Ok(())
    }

    fn prepare(&self, invocation: &AgentInvocation) -> Result<WorkPackage, WorkProjectError> {
        self.check_revision()?;
        let mut package = self
            .packages
            .get(&invocation.role)
            .cloned()
            .ok_or_else(|| {
                blocked(format!(
                    "workflow has no signed charter for {}",
                    invocation.role
                ))
            })?;
        let overrides = &mut package.charter.overrides;
        if invocation
            .model
            .as_ref()
            .is_some_and(|model| overrides.model.as_ref() != Some(model))
            || invocation
                .thinking
                .as_ref()
                .is_some_and(|thinking| overrides.thinking.as_ref() != Some(thinking))
            || !scope::within(
                &invocation.write_scope,
                overrides.write_scope.as_deref().unwrap_or_default(),
            )
        {
            return Err(blocked("workflow node exceeds its signed charter"));
        }
        if invocation.isolation.is_some() {
            if package.isolation == Some(crate::subagent::IsolationMode::Worktree)
                && invocation.isolation != Some(crate::subagent::IsolationMode::Worktree)
            {
                return Err(blocked(
                    "workflow node cannot weaken its charter's isolation",
                ));
            }
            package.isolation = invocation.isolation;
        }
        overrides.write_scope = Some(invocation.write_scope.clone());
        package.task.push_str(&format!(
            "\n\n{}\n\nWorkflow inputs:\n{}\n\nOutput schema:\n{}",
            invocation.prompt,
            kiana_json::stringify_native(&invocation.inputs),
            kiana_json::stringify_native(&invocation.output_schema),
        ));
        Ok(package)
    }

    async fn finish(&self, id: AgentId) -> Result<Value, String> {
        let (agent, read) = self
            .work
            .collect(WorkActor::MasterPm, id)
            .await
            .map_err(error_text)?;
        self.check_revision().map_err(error_text)?;
        if agent.status != AgentStatus::Completed {
            if super::native_budget::budget_declined(&read) {
                return Err(format!("worker {id} exceeded its Work budget allocation"));
            }
            return Err(format!("worker {id} ended with {:?}", agent.status));
        }
        Ok(read.output.unwrap_or(Value::Null))
    }

    async fn finish_member(&self, id: AgentId, member: AgentInvocation) -> Result<Value, String> {
        let attempt = async { output_schema(&member, self.finish(id).await?) };
        let result = match member.timeout_ms {
            Some(ms) => tokio::time::timeout(std::time::Duration::from_millis(ms), attempt)
                .await
                .unwrap_or_else(|_| Err(format!("fleet node exceeded its {ms} ms timeout"))),
            None => attempt.await,
        };
        if result.is_err()
            && self
                .work
                .fleet()
                .inspect(id)
                .is_ok_and(|agent| !agent.status.is_terminal())
        {
            self.work
                .fleet()
                .cancel(id, crate::fleet::CancelPolicy::Retain)
                .await
                .map_err(error_text)?;
        }
        result
    }

    async fn compare_hypotheses(
        &self,
        node_id: &str,
        members: Vec<AgentInvocation>,
        first_pass: bool,
    ) -> Result<FleetStep, String> {
        if first_pass || members.iter().any(|member| member.retries != 0) {
            return Err("Ultra-Work compares all declared first-round candidates; use aggregate all without automatic retries".into());
        }
        let reviewer = self
            .packages
            .get("reviewer")
            .cloned()
            .ok_or("Ultra-Work requires a signed reviewer package")?;
        let alternatives = members
            .iter()
            .map(|member| {
                Ok(Exploration {
                    hypothesis: hypothesis_field(&member.inputs, "hypothesis")?,
                    falsification: hypothesis_field(&member.inputs, "falsification")?,
                    package: self.prepare(member).map_err(error_text)?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let timeouts: Vec<_> = members.iter().map(|member| member.timeout_ms).collect();
        mark_workflow_may_write();
        let results = self
            .work
            .compare_explorations(alternatives, reviewer, &timeouts)
            .await
            .map_err(error_text)?;
        let decision = results.decision;
        let preferred_hypothesis = decision.preferred_agent.as_ref().and_then(|id| {
            results
                .explorations
                .iter()
                .find(|candidate| candidate.agent.agent_id.to_string() == *id)
                .map(|candidate| candidate.hypothesis.clone())
        });
        let review = FleetReview {
            node_id: node_id.to_string(),
            reviewer: results.reviewer.to_string(),
            preferred_agent: decision.preferred_agent,
            preferred_hypothesis,
            rationale: decision.rationale,
            falsified_hypotheses: decision.falsified_hypotheses,
        };
        let outputs = results
            .explorations
            .into_iter()
            .zip(members)
            .map(|(candidate, member)| {
                if candidate.agent.status != AgentStatus::Completed {
                    return Err(format!(
                        "exploration {} ended with {:?}",
                        candidate.agent.agent_id, candidate.agent.status
                    ));
                }
                output_schema(&member, candidate.output.unwrap_or_default())
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(FleetStep {
            outputs,
            review: Some(review),
        })
    }
}

#[async_trait::async_trait(?Send)]
impl WorkflowHost for WorkWorkflowHost {
    fn tracks_agent_effects(&self) -> bool {
        true
    }

    fn workflow_uses_english(&self) -> bool {
        self.command_host
            .as_ref()
            .is_none_or(WorkflowHost::workflow_uses_english)
    }

    fn authorization(&self) -> Option<futures::future::LocalBoxFuture<'_, Result<(), String>>> {
        let (session, owner, revision) = self.owner.as_ref()?;
        Some(Box::pin(async move {
            session
                .work_engine()
                .workflow_contract(self.work.work_uid(), *revision, owner)
                .await
                .map_err(|error| error.to_string())?;
            self.check_revision().map_err(error_text)
        }))
    }

    async fn recover_agent(
        &self,
        run_id: &str,
        node_id: &str,
        operation_id: &str,
    ) -> Result<crate::workflow::AgentRecovery, String> {
        use crate::workflow::AgentRecovery;

        let fleet = self.work.fleet();
        let Some(id) = fleet.completed_workflow_agent(
            run_id,
            node_id,
            operation_id,
            Some(self.work.work_uid()),
        ) else {
            return Ok(AgentRecovery::Unknown);
        };
        let read = fleet.read(id).map_err(error_text)?;
        if read
            .output
            .as_ref()
            .is_some_and(|output| output.get("change_request").is_some())
        {
            // Collection may apply a Work change request. The Fleet result does
            // not confirm whether the original collection already applied it.
            return Ok(AgentRecovery::Unknown);
        }
        self.finish(id).await.map(AgentRecovery::Completed)
    }

    async fn agent(&self, invocation: AgentInvocation) -> Result<Value, String> {
        self.agent_with_cancel(invocation, &CancellationToken::new())
            .await
    }

    async fn agent_with_cancel(
        &self,
        invocation: AgentInvocation,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        let package = self.prepare(&invocation).map_err(error_text)?;
        let id = self
            .work
            .dispatch_workflow_batch(vec![package], vec![workflow_output(&invocation)], cancel)
            .await
            .map_err(error_text)?
            .remove(0);
        let _active = ActiveFleetAgents::new(self.work.fleet(), vec![id]);
        with_cancel(cancel, self.finish(id)).await
    }

    async fn command_step(
        &self,
        run_id: &str,
        node_id: &str,
        seq: u64,
        invocation: CommandInvocation,
        cancel: &CancellationToken,
    ) -> Result<crate::workflow::CommandStep, String> {
        self.governed_command(run_id, node_id, seq, invocation, cancel)
            .await
    }

    async fn command(&self, invocation: CommandInvocation) -> Result<CommandOutput, String> {
        self.command_with_cancel(invocation, &CancellationToken::new())
            .await
    }

    async fn command_with_cancel(
        &self,
        invocation: CommandInvocation,
        cancel: &CancellationToken,
    ) -> Result<CommandOutput, String> {
        self.check_revision().map_err(error_text)?;
        let host = self
            .command_host
            .as_ref()
            .ok_or("no Work command executor was authorized")?;
        let result = host.command_with_cancel(invocation, cancel).await?;
        self.check_revision().map_err(error_text)?;
        Ok(result)
    }

    async fn fleet(
        &self,
        members: Vec<AgentInvocation>,
        first_pass: bool,
    ) -> Result<Vec<Value>, String> {
        self.fleet_with_cancel(members, first_pass, &CancellationToken::new())
            .await
    }

    async fn fleet_with_cancel(
        &self,
        members: Vec<AgentInvocation>,
        first_pass: bool,
        cancel: &CancellationToken,
    ) -> Result<Vec<Value>, String> {
        if self.work.strategy() == WorkStrategy::UltraWork {
            return Ok(with_cancel(
                cancel,
                self.compare_hypotheses("fleet", members, first_pass),
            )
            .await?
            .outputs);
        }
        let packages = members
            .iter()
            .map(|member| self.prepare(member))
            .collect::<Result<Vec<_>, _>>()
            .map_err(error_text)?;
        let ids = self
            .work
            .dispatch_workflow_batch(
                packages,
                members.iter().map(workflow_output).collect(),
                cancel,
            )
            .await
            .map_err(error_text)?;
        let _active = ActiveFleetAgents::new(self.work.fleet(), ids.clone());
        let running = ids
            .into_iter()
            .zip(members)
            .map(|(id, member)| self.finish_member(id, member));
        with_cancel(cancel, async {
            if !first_pass {
                return futures::future::join_all(running)
                    .await
                    .into_iter()
                    .collect();
            }
            let mut pending = running.collect::<FuturesUnordered<_>>();
            let mut last_error = "fleet has no members".to_owned();
            while let Some(result) = pending.next().await {
                match result {
                    Ok(value) => return Ok(vec![value]),
                    Err(error) => last_error = error,
                }
            }
            Err(last_error)
        })
        .await
    }

    async fn fleet_step(
        &self,
        node_id: &str,
        members: Vec<AgentInvocation>,
        first_pass: bool,
        cancel: &CancellationToken,
    ) -> Result<FleetStep, String> {
        if self.work.strategy() == WorkStrategy::UltraWork {
            with_cancel(
                cancel,
                self.compare_hypotheses(node_id, members, first_pass),
            )
            .await
        } else {
            Ok(FleetStep {
                outputs: self.fleet_with_cancel(members, first_pass, cancel).await?,
                review: None,
            })
        }
    }
}

fn hypothesis_field(inputs: &Value, name: &str) -> Result<String, String> {
    inputs
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("Ultra-Work requires a string {name} in every candidate's inputs"))
}

fn output_schema(member: &AgentInvocation, value: Value) -> Result<Value, String> {
    check_schema(&member.output_schema, value)
}

fn workflow_output(member: &AgentInvocation) -> WorkflowOutputRetry {
    WorkflowOutputRetry {
        schema: member.output_schema.clone(),
        remaining: member.retries,
    }
}

fn error_text(error: impl std::fmt::Display) -> String {
    error.to_string()
}
