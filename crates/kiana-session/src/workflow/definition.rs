//! Workflow document decoding and typed node configuration.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{WorkflowError, graph};

/// Validated YAML/JSON configuration. The original JSON data is kept for editing and export,
/// including annotations and other fields that the executor does not interpret.
#[derive(Debug, Clone)]
pub struct WorkflowDefinition {
    pub(super) source: Value,
    pub(super) document: Document,
}

impl WorkflowDefinition {
    /// Reads a UTF-8 workflow definition in YAML or JSON.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, WorkflowError> {
        Self::from_yaml(&std::fs::read_to_string(path)?)
    }

    /// Read a named workflow from the workspace's `.kiana/workflows` directory.
    pub fn load_workspace(workspace: impl AsRef<Path>, id: &str) -> Result<Self, WorkflowError> {
        graph::validate_id(id)?;
        let path = workspace
            .as_ref()
            .join(".kiana/workflows")
            .join(format!("{id}.yaml"));
        let workflow = Self::load(path)?;
        if workflow.id() != id {
            return Err(invalid("workflow id does not match its filename"));
        }
        Ok(workflow)
    }

    /// Parses YAML and validates the resulting workflow graph.
    pub fn from_yaml(yaml: &str) -> Result<Self, WorkflowError> {
        let yaml = kiana_json::strip_utf8_bom(yaml);
        if let Ok(value) = kiana_json::parse_native(yaml) {
            return Self::from_value(value);
        }
        Self::from_value(parse_workflow_yaml(yaml)?)
    }

    /// Parses JSON and validates the resulting workflow graph.
    pub fn from_json(json: &str) -> Result<Self, WorkflowError> {
        let value = kiana_json::parse_native(json).map_err(|error| invalid(error.to_string()))?;
        Self::from_value(value)
    }

    /// Validates a decoded workflow document and retains its source value.
    pub fn from_value(source: Value) -> Result<Self, WorkflowError> {
        let document: Document =
            serde_json::from_value(source.clone()).map_err(|error| invalid(error.to_string()))?;
        graph::validate(&document)?;
        Ok(Self { source, document })
    }

    /// Returns the identifier declared in the workflow document.
    pub fn id(&self) -> &str {
        &self.document.id
    }

    /// Borrows the source document used for validation and serialization.
    pub fn as_value(&self) -> &Value {
        &self.source
    }

    /// Collect static roles from executable nodes only. Inputs and arbitrary
    /// metadata are untrusted and must not cause a charter to be issued.
    pub(crate) fn work_roles(&self, reviewed: bool) -> Result<Vec<&str>, String> {
        fn collect<'a>(
            nodes: &'a [Node],
            roles: &mut Vec<&'a str>,
            reviewed: bool,
        ) -> Result<usize, String> {
            let mut comparisons = 0;
            for node in nodes {
                match &node.kind {
                    NodeKind::Agent(agent) => roles.push(&agent.role),
                    NodeKind::Fleet(fleet) => {
                        if reviewed {
                            fleet.validate_comparison()?;
                            // Reserve a reviewer share for each comparison. A
                            // reviewer cannot inherit a builder's write scope.
                            roles.push("reviewer");
                            comparisons += 1;
                        }
                        match &fleet.fan_out {
                            FanOut::Members(members) => roles
                                .extend(members.iter().map(|member| member.agent.role.as_str())),
                            FanOut::Template(template) => roles.push(&template.member.agent.role),
                        }
                        if let Some(synthesizer) = &fleet.synthesizer_agent {
                            roles.push(&synthesizer.agent.role);
                        }
                    }
                    NodeKind::Loop(spec) => comparisons += collect(&spec.body, roles, reviewed)?,
                    _ => {}
                }
            }
            Ok(comparisons)
        }
        let mut roles = Vec::new();
        if collect(&self.document.nodes, &mut roles, reviewed)? == 0 && reviewed {
            return Err("Ultra-Work needs a fleet node with competing hypotheses.".into());
        }
        Ok(roles)
    }

    /// Serializes the retained workflow document to JSON.
    pub fn to_json(&self) -> String {
        kiana_json::stringify_native_pretty(&self.source, 2)
    }

    /// Emit the JSON-compatible flow style of YAML 1.2. It preserves the document's
    /// data model, including native integer values and extension fields.
    pub fn to_yaml(&self) -> String {
        format!("{}\n", self.to_json())
    }
}

fn parse_workflow_yaml(yaml: &str) -> Result<Value, WorkflowError> {
    let normalized = yaml.replace("\r\n", "\n").replace('\r', "\n");
    let mut region = String::from("---\nworkflow:\n");
    let mut document_started = false;
    let mut document_ended = false;
    for line in normalized.lines() {
        let content = line.trim_end();
        let is_comment = content.trim_start().starts_with('#');
        if content == "---" || content.starts_with("--- #") {
            if document_started || document_ended {
                return Err(invalid("expected exactly one YAML document"));
            }
            document_started = true;
        } else if content == "..." || content.starts_with("... #") {
            if document_ended {
                return Err(invalid("expected exactly one YAML document"));
            }
            document_ended = true;
        } else {
            if !content.is_empty() && !is_comment {
                if document_ended {
                    return Err(invalid("unexpected content after the YAML document"));
                }
                document_started = true;
            }
            region.push_str("  ");
            region.push_str(line);
            region.push('\n');
        }
    }
    region.push_str("---\n");
    let mut fields = kiana_core::frontmatter::parse_frontmatter(&region)
        .map_err(|error| invalid(error.to_string()))?
        .frontmatter;
    fields
        .remove("workflow")
        .ok_or_else(|| invalid("missing YAML workflow mapping"))
}

pub(super) fn invalid(message: impl Into<String>) -> WorkflowError {
    WorkflowError::Definition(message.into())
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Document {
    pub schema_version: u32,
    pub id: String,
    pub entry: String,
    #[serde(default)]
    pub inputs: Value,
    pub nodes: Vec<Node>,
}

/// Workflow outcome used to choose the next transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Passed,
    Failed,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct Transition {
    pub next: Option<String>,
    pub end: Option<Outcome>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Node {
    pub id: String,
    #[serde(flatten)]
    pub transition: Transition,
    #[serde(default)]
    pub inputs: Option<Value>,
    #[serde(default)]
    pub output_schema: Value,
    #[serde(flatten)]
    pub kind: NodeKind,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum NodeKind {
    Agent(AgentSpec),
    Fleet(Box<FleetSpec>),
    Command(CommandSpec),
    Router(RouterSpec),
    HumanGate {
        #[serde(default)]
        prompt: String,
    },
    Loop(LoopSpec),
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct AgentSpec {
    pub role: String,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub isolation: Option<String>,
    pub write_scope: Option<Value>,
    #[serde(default)]
    pub prompt: String,
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub retries: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct FleetSpec {
    pub fan_out: FanOut,
    #[serde(default)]
    pub aggregate: Aggregate,
    pub synthesizer_agent: Option<AgentMember>,
}

impl FleetSpec {
    /// Reject incomplete comparisons before the first node (including earlier
    /// commands) can run. The host rechecks resolved inputs at dispatch.
    fn validate_comparison(&self) -> Result<(), String> {
        let FanOut::Members(members) = &self.fan_out else {
            return Err("Ultra-Work requires a static list of candidates.".into());
        };
        let mut seen = std::collections::BTreeSet::new();
        if self.aggregate == Aggregate::FirstPass
            || members.len() < 2
            || members.iter().any(|member| {
                let field = |name: &str| member.inputs.as_ref()?.get(name)?.as_str().map(str::trim);
                member.agent.retries != 0
                    || !field("hypothesis")
                        .is_some_and(|text| !text.is_empty() && seen.insert(text))
                    || field("falsification").is_none_or(str::is_empty)
            })
        {
            return Err("Ultra-Work requires at least two distinct hypotheses, each with a falsification check. Use aggregate all without automatic retries.".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(super) enum FanOut {
    Members(Vec<AgentMember>),
    Template(Box<FanOutTemplate>),
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct AgentMember {
    #[serde(flatten)]
    pub agent: AgentSpec,
    pub inputs: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct FanOutTemplate {
    pub items: Value,
    #[serde(rename = "as")]
    pub binding: String,
    #[serde(flatten)]
    pub member: AgentMember,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Aggregate {
    #[default]
    All,
    FirstPass,
    SynthesizerAgent,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct CommandSpec {
    pub argv: Value,
    pub snapshot: Option<Value>,
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct RouterSpec {
    pub cases: Vec<RouterCase>,
    pub default: Transition,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct RouterCase {
    pub when: String,
    #[serde(flatten)]
    pub transition: Transition,
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct LoopSpec {
    pub max_iterations: u32,
    pub body: Vec<Node>,
    pub entry: Option<String>,
    pub until: String,
    pub on_exhausted: Option<Outcome>,
}

pub(super) fn node_object(value: &mut Value) -> Result<&mut Map<String, Value>, WorkflowError> {
    value
        .as_object_mut()
        .ok_or_else(|| invalid("node must be a mapping"))
}
