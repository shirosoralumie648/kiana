//! Mutable run state, checkpoint decoding, and template context projection.

use std::collections::BTreeMap;

use kiana_core::storage::workflow_checkpoint::WorkflowCheckpoint;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{
    WorkflowDefinition, WorkflowError,
    execute::{Choice, Destination},
    graph::find_node,
    patch,
    run::{GateRequest, WorkflowStatus},
};

pub(super) struct State {
    pub(super) definition: WorkflowDefinition,
    pub(super) revision: u64,
    pub(super) replay_id: String,
    pub(super) trail: Vec<String>,
    pub(super) history: BTreeMap<String, Artifact>,
    pub(super) destination: Destination,
    pub(super) active: Option<String>,
    pub(super) paused: bool,
    pub(super) gate: Option<GateRequest>,
    pub(super) failure: Option<(String, String)>,
    pub(super) feedback: Option<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Artifact {
    pub(super) config_identity: String,
    pub(super) input_identity: String,
    pub(super) previous: Option<String>,
    pub(super) inputs: Value,
    pub(super) output: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) reviews: Vec<super::FleetReview>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) checks: Vec<super::CommandProof>,
    pub(super) choice: Choice,
}

pub(super) struct PassedStep {
    pub(super) node_id: String,
    pub(super) destination: Destination,
    pub(super) artifact: Artifact,
}

impl State {
    pub(super) fn restore(
        definition: WorkflowDefinition,
        revision: u64,
        input_identity: &str,
        saved: BTreeMap<String, WorkflowCheckpoint>,
    ) -> Result<Self, WorkflowError> {
        let destination = Destination::Node(definition.document.entry.clone());
        let mut state = Self {
            definition,
            revision,
            replay_id: String::new(),
            destination,
            trail: Vec::new(),
            history: BTreeMap::new(),
            active: None,
            paused: false,
            gate: None,
            failure: None,
            feedback: None,
        };
        while let Destination::Node(id) = &state.destination {
            let Some(checkpoint) = saved.get(id) else {
                break;
            };
            let artifact = decode_artifact(
                &state.definition,
                revision,
                input_identity,
                id,
                state.trail.last().map(String::as_str),
                (checkpoint.graph_revision, &checkpoint.artifact),
            )?;
            let destination = artifact
                .choice
                .destination(find_node(&state.definition.document.nodes, id)?)?;
            state.accept(PassedStep {
                node_id: id.clone(),
                destination,
                artifact,
            });
        }
        Ok(state)
    }

    pub(super) fn accept(&mut self, passed: PassedStep) {
        if self
            .feedback
            .as_ref()
            .is_some_and(|(id, _)| id == &passed.node_id)
        {
            self.feedback = None;
        }
        self.history.insert(passed.node_id.clone(), passed.artifact);
        self.trail.push(passed.node_id);
        self.destination = passed.destination;
    }

    pub(super) fn successor(
        &self,
        definition: &WorkflowDefinition,
    ) -> Result<Destination, WorkflowError> {
        if let Some(previous) = self.trail.last() {
            let node = find_node(&definition.document.nodes, previous)?;
            self.history[previous].choice.destination(node)
        } else {
            Ok(Destination::Node(definition.document.entry.clone()))
        }
    }

    pub(super) fn status(&self) -> WorkflowStatus {
        if let Some(node_id) = &self.active {
            return WorkflowStatus::Running {
                node_id: node_id.clone(),
            };
        }
        if let Some(gate) = &self.gate {
            return WorkflowStatus::AwaitingHuman(gate.clone());
        }
        if let Some((node_id, message)) = &self.failure {
            return WorkflowStatus::Failed {
                node_id: node_id.clone(),
                message: message.clone(),
            };
        }
        if let Destination::End(outcome) = self.destination {
            return WorkflowStatus::Finished {
                outcome,
                output: self.last_output().cloned().unwrap_or(Value::Null),
            };
        }
        if self.paused {
            WorkflowStatus::Paused
        } else {
            WorkflowStatus::Ready
        }
    }

    fn last_output(&self) -> Option<&Value> {
        self.trail.last().map(|id| &self.history[id].output)
    }

    pub(super) fn context(&self, inputs: &Value) -> Map<String, Value> {
        let mut context = Map::new();
        let nodes = self
            .history
            .iter()
            .map(|(id, artifact)| {
                (
                    id.clone(),
                    json!({ "inputs": artifact.inputs, "output": artifact.output }),
                )
            })
            .collect();
        context.insert("nodes".to_owned(), Value::Object(nodes));
        context.insert("inputs".to_owned(), inputs.clone());
        context.insert(
            "incoming".to_owned(),
            self.last_output().unwrap_or(inputs).clone(),
        );
        if let Some((_, feedback)) = &self.feedback {
            context.insert("feedback".to_owned(), json!(feedback));
        }
        context
    }
}

pub(super) fn decode_artifact(
    definition: &WorkflowDefinition,
    revision: u64,
    input_identity: &str,
    id: &str,
    previous: Option<&str>,
    checkpoint: (u64, &Value),
) -> Result<Artifact, WorkflowError> {
    let (graph_revision, artifact) = checkpoint;
    let artifact: Artifact = serde_json::from_value(artifact.clone())
        .map_err(|error| state_error(format!("invalid checkpoint for `{id}`: {error}")))?;
    if graph_revision > revision
        || artifact.input_identity != input_identity
        || artifact.config_identity != patch::execution_digest(definition, id)?
        || artifact.previous.as_deref() != previous
    {
        return Err(state_error(format!(
            "checkpoint for `{id}` does not match its workflow context"
        )));
    }
    Ok(artifact)
}

pub(super) fn state_error(message: impl Into<String>) -> WorkflowError {
    WorkflowError::State(message.into())
}
