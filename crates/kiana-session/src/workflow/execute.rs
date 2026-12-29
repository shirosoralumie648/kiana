//! Node evaluation and transition selection.

use futures::future::LocalBoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::subagent::IsolationMode;

use super::{
    WorkflowError,
    definition::{
        AgentMember, AgentSpec, Aggregate, FanOut, FleetSpec, LoopSpec, Node, NodeKind, Outcome,
        Transition,
    },
    expression::{self, resolve, resolve_string},
    graph,
    host::{
        AgentInvocation, CANCELLED_MESSAGE, CommandInvocation, WorkflowHost, check_schema,
        invoke_agent_with_cancel, mark_workflow_may_write, run_with_timeout_and_cancel,
    },
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Choice {
    Next,
    Case(usize),
    Default,
    Exhausted,
    CommandFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Destination {
    Node(String),
    End(Outcome),
}

impl Choice {
    pub(super) fn destination(self, node: &Node) -> Result<Destination, WorkflowError> {
        let transition = match (self, &node.kind) {
            (Self::Next, _) => &node.transition,
            (Self::Case(index), NodeKind::Router(spec)) => {
                &spec
                    .cases
                    .get(index)
                    .ok_or_else(|| failure(node, "recorded router case is unavailable"))?
                    .transition
            }
            (Self::Default, NodeKind::Router(spec)) => &spec.default,
            (Self::Exhausted, NodeKind::Loop(spec)) => {
                return Ok(Destination::End(
                    spec.on_exhausted.unwrap_or(Outcome::Failed),
                ));
            }
            (Self::CommandFailed, NodeKind::Command(_)) => {
                if node.transition.next.is_none() && node.transition.end.is_none() {
                    return Ok(Destination::End(Outcome::Failed));
                }
                &node.transition
            }
            _ => return Err(failure(node, "incompatible checkpoint transition")),
        };
        Ok(transition_destination(transition))
    }
}

fn transition_destination(transition: &Transition) -> Destination {
    transition.next.clone().map_or(
        Destination::End(transition.end.unwrap_or(Outcome::Passed)),
        Destination::Node,
    )
}

#[derive(Clone)]
pub(super) struct Evaluation {
    pub output: Value,
    pub choice: Choice,
    pub reviews: Vec<super::FleetReview>,
    pub checks: Vec<super::CommandProof>,
}

pub(super) struct Executor<'a> {
    pub host: &'a dyn WorkflowHost,
    pub run_id: &'a str,
    pub graph_revision: u64,
    pub command_seq: std::cell::Cell<u64>,
    pub allowed_scope: &'a [String],
    pub feedback: Option<&'a str>,
    pub cancel: &'a CancellationToken,
    pub begin_dispatch: &'a dyn Fn() -> Result<(), WorkflowError>,
}

impl Executor<'_> {
    pub(super) fn execute<'a>(
        &'a self,
        node: &'a Node,
        inputs: &'a Value,
        context: &'a Map<String, Value>,
    ) -> LocalBoxFuture<'a, Result<Evaluation, WorkflowError>> {
        Box::pin(crate::fleet::within_node(
            self.run_id,
            &node.id,
            self.graph_revision,
            async move {
                if self.cancel.is_cancelled() {
                    return Err(failure(node, CANCELLED_MESSAGE));
                }
                let mut reviews = Vec::new();
                let mut checks = Vec::new();
                let (output, choice) = match &node.kind {
                    NodeKind::Agent(spec) => {
                        (self.agent(node, spec, inputs, context).await?, Choice::Next)
                    }
                    NodeKind::Fleet(spec) => (
                        self.fleet(node, spec, inputs, context, &mut reviews)
                            .await?,
                        Choice::Next,
                    ),
                    NodeKind::Command(spec) => {
                        let argv = graph::validate_argv(&resolve(&spec.argv, context)?)?;
                        let snapshot = spec
                            .snapshot
                            .as_ref()
                            .map(|value| resolve(value, context))
                            .transpose()?;
                        let request = CommandInvocation {
                            argv,
                            snapshot,
                            timeout_ms: spec.timeout_ms,
                        };
                        let seq = self.command_seq.get() + 1;
                        (self.begin_dispatch)()?;
                        mark_workflow_may_write();
                        let step = run_with_timeout_and_cancel(
                            spec.timeout_ms,
                            self.cancel,
                            |child| async move {
                                self.host
                                    .command_step(self.run_id, &node.id, seq, request, &child)
                                    .await
                            },
                        )
                        .await
                        .map_err(|error| failure(node, error))?;
                        if let Some(proof) = step.proof {
                            self.command_seq.set(seq);
                            checks.push(proof);
                        }
                        let output = step.output;
                        let choice =
                            if !context.contains_key("state") && output.exit_code != Some(0) {
                                Choice::CommandFailed
                            } else {
                                Choice::Next
                            };
                        (
                            json!({
                                "snapshot": output.snapshot, "stdout": output.stdout, "stderr": output.stderr,
                                "exit_code": output.exit_code, "receipt": output.receipt, "tokens": 0, "cost_usd": 0,
                            }),
                            choice,
                        )
                    }
                    NodeKind::Router(spec) => {
                        let mut choice = Choice::Default;
                        for (index, case) in spec.cases.iter().enumerate() {
                            if expression::parse(&case.when)?.test(context)? {
                                choice = Choice::Case(index);
                                break;
                            }
                        }
                        (context["incoming"].clone(), choice)
                    }
                    NodeKind::Loop(spec) => {
                        self.repeat(spec, context, &mut reviews, &mut checks)
                            .await?
                    }
                    NodeKind::HumanGate { .. } => {
                        return Err(failure(node, "human decision required"));
                    }
                };
                let output = check_schema(&node.output_schema, output)
                    .map_err(|error| failure(node, error))?;
                Ok(Evaluation {
                    output,
                    choice,
                    reviews,
                    checks,
                })
            },
        ))
    }

    async fn agent(
        &self,
        node: &Node,
        spec: &AgentSpec,
        inputs: &Value,
        context: &Map<String, Value>,
    ) -> Result<Value, WorkflowError> {
        let agent = self.invocation(spec, inputs.clone(), node.output_schema.clone(), context)?;
        (self.begin_dispatch)()?;
        invoke_agent_with_cancel(self.host, agent, self.cancel)
            .await
            .map_err(|error| failure(node, error))
    }

    fn invocation(
        &self,
        spec: &AgentSpec,
        inputs: Value,
        output_schema: Value,
        context: &Map<String, Value>,
    ) -> Result<AgentInvocation, WorkflowError> {
        let write_scope = spec
            .write_scope
            .as_ref()
            .map(|value| graph::scope_list(&resolve(value, context)?))
            .transpose()?
            .unwrap_or_default();
        graph::validate_scope(&write_scope, self.allowed_scope)?;
        let role = resolve_string(&spec.role, context)?;
        graph::validate_id(&role)?;
        let model = spec
            .model
            .as_deref()
            .map(|model| resolve_string(model, context))
            .transpose()?;
        if model.as_ref().is_some_and(|model| model.trim().is_empty()) {
            return Err(failure_role(&role, "model cannot be empty"));
        }
        let thinking = spec
            .thinking
            .as_deref()
            .map(|thinking| resolve_string(thinking, context))
            .transpose()?;
        if let Some(value) = &thinking {
            graph::validate_thinking(value)?;
        }
        let isolation = spec
            .isolation
            .as_deref()
            .map(|isolation| {
                let isolation = resolve_string(isolation, context)?;
                graph::validate_isolation(&isolation)?;
                Ok::<_, WorkflowError>(IsolationMode::parse(&isolation))
            })
            .transpose()?
            .flatten();
        let mut prompt = resolve_string(&spec.prompt, context)?;
        if let Some(feedback) = self.feedback {
            prompt.push_str("\n\nHuman review feedback:\n");
            prompt.push_str(feedback);
        }
        Ok(AgentInvocation {
            role,
            model,
            thinking,
            isolation,
            write_scope,
            prompt,
            inputs,
            output_schema,
            timeout_ms: spec.timeout_ms,
            retries: spec.retries,
        })
    }

    async fn fleet(
        &self,
        node: &Node,
        spec: &FleetSpec,
        inputs: &Value,
        context: &Map<String, Value>,
        reviews: &mut Vec<super::FleetReview>,
    ) -> Result<Value, WorkflowError> {
        let mut invocations = Vec::new();
        match &spec.fan_out {
            FanOut::Members(members) => {
                for member in members {
                    invocations.push(self.member(member, inputs, context)?);
                }
            }
            FanOut::Template(template) => {
                let items = resolve(&template.items, context)?;
                let items = items
                    .as_array()
                    .ok_or_else(|| failure(node, "fleet items must be an array"))?;
                for item in items {
                    let mut bound = context.clone();
                    bound.insert(template.binding.clone(), item.clone());
                    invocations.push(self.member(&template.member, inputs, &bound)?);
                }
            }
        }
        if invocations.is_empty() {
            return Err(failure(node, "fleet has no members"));
        }
        let count = invocations.len();
        let first_pass = spec.aggregate == Aggregate::FirstPass;
        if first_pass && !node.output_schema.is_null() {
            for invocation in &mut invocations {
                invocation.output_schema.clone_from(&node.output_schema);
            }
        }
        (self.begin_dispatch)()?;
        if !self.host.tracks_agent_effects() {
            mark_workflow_may_write();
        }
        let step = self
            .host
            .fleet_step(&node.id, invocations, first_pass, self.cancel)
            .await
            .map_err(|error| failure(node, error))?;
        reviews.extend(step.review);
        let mut outputs = step.outputs;
        if outputs.len() != if first_pass { 1 } else { count } {
            return Err(failure(
                node,
                "fleet returned an unexpected number of results",
            ));
        }
        if first_pass {
            return Ok(outputs.remove(0));
        }
        let outputs = Value::Array(outputs);
        if let Some(synthesizer) = &spec.synthesizer_agent {
            let mut context = context.clone();
            context.insert("incoming".to_owned(), outputs.clone());
            let mut invocation = self.member(synthesizer, &outputs, &context)?;
            if !node.output_schema.is_null() {
                invocation.output_schema.clone_from(&node.output_schema);
            }
            return invoke_agent_with_cancel(self.host, invocation, self.cancel)
                .await
                .map_err(|error| failure(node, error));
        }
        Ok(outputs)
    }

    fn member(
        &self,
        member: &AgentMember,
        fallback_inputs: &Value,
        context: &Map<String, Value>,
    ) -> Result<AgentInvocation, WorkflowError> {
        let inputs = member
            .inputs
            .as_ref()
            .map(|value| resolve(value, context))
            .transpose()?
            .unwrap_or_else(|| fallback_inputs.clone());
        self.invocation(
            &member.agent,
            inputs,
            member.output_schema.clone().unwrap_or(Value::Null),
            context,
        )
    }

    async fn repeat(
        &self,
        spec: &LoopSpec,
        context: &Map<String, Value>,
        reviews: &mut Vec<super::FleetReview>,
        checks: &mut Vec<super::CommandProof>,
    ) -> Result<(Value, Choice), WorkflowError> {
        let mut state = context["incoming"].clone();
        let until = expression::parse(&spec.until)?;
        for _ in 0..spec.max_iterations {
            let (outcome, output, iteration_context) = self
                .loop_iteration(spec, context, state, reviews, checks)
                .await?;
            state = output;
            if outcome == Outcome::Failed {
                break;
            }
            if until.test(&iteration_context)? {
                return Ok((state, Choice::Next));
            }
        }
        Ok((state, Choice::Exhausted))
    }

    async fn loop_iteration(
        &self,
        spec: &LoopSpec,
        context: &Map<String, Value>,
        state: Value,
        reviews: &mut Vec<super::FleetReview>,
        checks: &mut Vec<super::CommandProof>,
    ) -> Result<(Outcome, Value, Map<String, Value>), WorkflowError> {
        let mut node_id = graph::loop_entry(spec)?.to_owned();
        let mut context = context.clone();
        context.insert("state".to_owned(), state.clone());
        context.insert("incoming".to_owned(), state);
        loop {
            let node = graph::find_node(&spec.body, &node_id)?;
            let inputs = resolve_inputs(node, &context)?;
            let result = self.execute(node, &inputs, &context).await?;
            reviews.extend(result.reviews);
            checks.extend(result.checks);
            let local_nodes = context
                .get_mut("nodes")
                .and_then(Value::as_object_mut)
                .ok_or_else(|| failure(node, "missing loop node context"))?;
            local_nodes.insert(
                node.id.clone(),
                json!({ "inputs": inputs, "output": result.output }),
            );
            match result.choice.destination(node)? {
                Destination::Node(next) => {
                    context.insert("incoming".to_owned(), result.output);
                    node_id = next;
                }
                Destination::End(outcome) => {
                    context.insert("state".to_owned(), result.output.clone());
                    return Ok((outcome, result.output, context));
                }
            }
        }
    }
}

pub(super) fn resolve_inputs(
    node: &Node,
    context: &Map<String, Value>,
) -> Result<Value, WorkflowError> {
    match &node.inputs {
        Some(inputs) => resolve(inputs, context),
        None => Ok(context["incoming"].clone()),
    }
}

pub(super) fn failure(node: &Node, message: impl Into<String>) -> WorkflowError {
    failure_role(&node.id, message)
}

fn failure_role(id: &str, message: impl Into<String>) -> WorkflowError {
    WorkflowError::Execution {
        node_id: id.to_owned(),
        message: message.into(),
    }
}
