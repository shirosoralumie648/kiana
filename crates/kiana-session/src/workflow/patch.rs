//! Atomic configuration edits for the live workflow graph.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    WorkflowDefinition, WorkflowError,
    definition::{AgentSpec, FanOut, Node, NodeKind, invalid, node_object},
    graph::{self, find_node},
};

/// Atomic graph edit submitted to a live workflow.
#[derive(Debug, Clone)]
pub enum GraphEdit {
    /// Splice a node into the ordinary successor edge of `after`.
    InsertAfter { after: String, node: Value },
    /// Redirect incoming edges to the removed node's ordinary successor.
    Remove { node_id: String },
    /// Replace the entry and node list for edits that change multiple edges or router branches.
    ReplaceGraph { entry: String, nodes: Vec<Value> },
    /// Adjust agent configuration. A fleet applies the changes to each member.
    Update { node_id: String, patch: NodePatch },
}

/// Optional agent configuration updates applied by a live graph edit.
#[derive(Debug, Clone, Default)]
pub struct NodePatch {
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub prompt: Option<String>,
    pub write_scope: Option<Vec<String>>,
}

pub(super) fn apply(
    base: &WorkflowDefinition,
    edits: &[GraphEdit],
    allowed_scope: &[String],
    protected: &BTreeSet<&str>,
) -> Result<WorkflowDefinition, WorkflowError> {
    if edits.is_empty() {
        return Err(invalid("live patch has no edits"));
    }
    let mut source = base.source.clone();
    for edit in edits {
        match edit {
            GraphEdit::ReplaceGraph { entry, nodes } => {
                source["entry"] = json!(entry);
                source["nodes"] = json!(nodes);
            }
            GraphEdit::InsertAfter { after, node } => {
                insert_after(&mut source, after, node.clone())?
            }
            GraphEdit::Remove { node_id } if !protected.contains(node_id.as_str()) => {
                remove(&mut source, node_id)?;
            }
            GraphEdit::Update { node_id, patch } if !protected.contains(node_id.as_str()) => {
                apply_update(&mut source, node_id, patch)?;
            }
            GraphEdit::Remove { node_id } | GraphEdit::Update { node_id, .. } => {
                return Err(WorkflowError::State(format!(
                    "node `{node_id}` has already started"
                )));
            }
        }
    }
    let patched = WorkflowDefinition::from_value(source)?;
    validate_allowed_scopes(&patched.document.nodes, allowed_scope)?;
    for id in protected {
        if execution_digest(base, id)? != execution_digest(&patched, id)? {
            return Err(WorkflowError::State(format!(
                "patch changes started node `{id}`"
            )));
        }
    }
    Ok(patched)
}

fn insert_after(source: &mut Value, after: &str, mut node: Value) -> Result<(), WorkflowError> {
    let id = node["id"]
        .as_str()
        .ok_or_else(|| invalid("inserted node requires id"))?
        .to_owned();
    let is_router = node["type"] == "router";
    let object = node_object(&mut node)?;
    if object.contains_key("next") || object.contains_key("end") || is_router {
        return Err(invalid("inserted node must use its inherited successor"));
    }
    let nodes = source["nodes"]
        .as_array_mut()
        .ok_or_else(|| invalid("workflow requires nodes"))?;
    let index = node_index(nodes, after)?;
    let predecessor = node_object(&mut nodes[index])?;
    if predecessor.get("type").is_some_and(|kind| kind == "router") {
        return Err(invalid(
            "insertion after a router requires an unambiguous ordinary edge",
        ));
    }
    for field in ["next", "end"] {
        if let Some(value) = predecessor.remove(field) {
            object.insert(field.to_owned(), value);
        }
    }
    predecessor.insert("next".to_owned(), Value::String(id));
    nodes.insert(index + 1, node);
    Ok(())
}

fn remove(source: &mut Value, id: &str) -> Result<(), WorkflowError> {
    let is_entry = source["entry"] == id;
    let nodes = source["nodes"]
        .as_array_mut()
        .ok_or_else(|| invalid("workflow requires nodes"))?;
    let index = node_index(nodes, id)?;
    if nodes[index]["type"] == "router" {
        return Err(invalid(
            "router removal requires an unambiguous ordinary edge",
        ));
    }
    let removed = nodes.remove(index);
    let next = removed.get("next").filter(|value| !value.is_null());
    let end = removed.get("end").filter(|value| !value.is_null());
    for node in nodes {
        redirect(node, id, next, end)?;
        if node["type"] == "router" {
            if let Some(cases) = node.get_mut("cases").and_then(Value::as_array_mut) {
                for case in cases {
                    redirect(case, id, next, end)?;
                }
            }
            if let Some(default) = node.get_mut("default") {
                redirect(default, id, next, end)?;
            }
        }
    }
    if is_entry {
        source["entry"] = next
            .cloned()
            .ok_or_else(|| invalid("cannot remove the only entry node"))?;
    }
    Ok(())
}

fn redirect(
    transition: &mut Value,
    removed: &str,
    next: Option<&Value>,
    end: Option<&Value>,
) -> Result<(), WorkflowError> {
    if transition["next"] == removed {
        let transition = node_object(transition)?;
        transition.remove("next");
        if let Some(next) = next {
            transition.insert("next".to_owned(), next.clone());
        } else {
            transition.insert(
                "end".to_owned(),
                end.cloned().unwrap_or_else(|| json!("passed")),
            );
        }
    }
    Ok(())
}

fn apply_update(source: &mut Value, id: &str, patch: &NodePatch) -> Result<(), WorkflowError> {
    let nodes = source["nodes"]
        .as_array_mut()
        .ok_or_else(|| invalid("workflow requires nodes"))?;
    let index = node_index(nodes, id)?;
    let node = &mut nodes[index];
    match node["type"].as_str() {
        Some("agent") => update_agent(node, patch),
        Some("fleet") => {
            if let Some(members) = node["fan_out"].as_array_mut() {
                for member in members {
                    update_agent(member, patch)?;
                }
                Ok(())
            } else {
                update_agent(&mut node["fan_out"], patch)
            }
        }
        _ => Err(invalid(
            "model, thinking, prompt and write scope patches target agents or fleets",
        )),
    }
}

fn update_agent(node: &mut Value, patch: &NodePatch) -> Result<(), WorkflowError> {
    let settings = node_object(node)?;
    for (key, value) in [
        ("model", patch.model.as_ref()),
        ("thinking", patch.thinking.as_ref()),
        ("prompt", patch.prompt.as_ref()),
    ] {
        if let Some(value) = value {
            settings.insert(key.to_owned(), json!(value));
        }
    }
    if let Some(scope) = &patch.write_scope {
        settings.insert("write_scope".to_owned(), json!(scope));
    }
    Ok(())
}

fn node_index(nodes: &[Value], id: &str) -> Result<usize, WorkflowError> {
    nodes
        .iter()
        .position(|node| node["id"] == id)
        .ok_or_else(|| invalid(format!("unknown node `{id}`")))
}

pub(super) fn validate_allowed_scopes(
    nodes: &[Node],
    allowed: &[String],
) -> Result<(), WorkflowError> {
    graph::validate_scope(&[], allowed)?;
    for node in nodes {
        match &node.kind {
            NodeKind::Agent(agent) => validate_agent_scope(agent, allowed)?,
            NodeKind::Fleet(spec) => {
                match &spec.fan_out {
                    FanOut::Members(members) => {
                        for member in members {
                            validate_agent_scope(&member.agent, allowed)?;
                        }
                    }
                    FanOut::Template(template) => {
                        validate_agent_scope(&template.member.agent, allowed)?
                    }
                }
                if let Some(member) = &spec.synthesizer_agent {
                    validate_agent_scope(&member.agent, allowed)?;
                }
            }
            NodeKind::Loop(spec) => validate_allowed_scopes(&spec.body, allowed)?,
            _ => {}
        }
    }
    Ok(())
}

fn validate_agent_scope(agent: &AgentSpec, allowed: &[String]) -> Result<(), WorkflowError> {
    if let Some(value) = &agent.write_scope {
        if let Some(items) = value.as_array() {
            let literals = items
                .iter()
                .filter(|item| !item.as_str().is_some_and(|scope| scope.contains("${")))
                .cloned()
                .collect();
            let scope = graph::scope_list(&Value::Array(literals))?;
            graph::validate_scope(&scope, allowed)?;
        } else if !value.as_str().is_some_and(|scope| scope.contains("${")) {
            return Err(invalid("write_scope must be an array or a template"));
        }
    }
    Ok(())
}

/// Edges can be redirected after execution. Content that controls the output,
/// including router predicates and loop bodies, stays tied to the checkpoint.
pub(super) fn execution_digest(
    definition: &WorkflowDefinition,
    id: &str,
) -> Result<String, WorkflowError> {
    let node = find_node(&definition.document.nodes, id)?;
    let nodes = definition.source["nodes"]
        .as_array()
        .ok_or_else(|| invalid("workflow requires nodes"))?;
    let mut content = nodes[node_index(nodes, id)?].clone();
    let root = node_object(&mut content)?;
    root.remove("next");
    root.remove("end");
    if matches!(node.kind, NodeKind::Router(_)) {
        if let Some(cases) = root.get_mut("cases").and_then(Value::as_array_mut) {
            for case in cases {
                node_object(case)?.remove("next");
                node_object(case)?.remove("end");
            }
        }
        root.remove("default");
    }
    Ok(digest(&content))
}

pub(super) fn digest(data: &Value) -> String {
    hex::encode(Sha256::digest(kiana_json::stringify_canonical_lexical(
        data,
    )))
}
