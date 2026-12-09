//! Static graph and write-scope validation.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::{
    WorkflowError,
    definition::{
        AgentSpec, Aggregate, Document, FanOut, LoopSpec, Node, NodeKind, Outcome, Transition,
        invalid,
    },
    expression,
};

pub(super) fn validate(document: &Document) -> Result<(), WorkflowError> {
    if document.schema_version != 1 {
        return Err(invalid("unsupported schema_version"));
    }
    validate_id(&document.id)?;
    validate_schema(&document.inputs)?;
    validate_nodes(&document.nodes, &document.entry, false)
}

fn validate_nodes(nodes: &[Node], entry: &str, in_loop: bool) -> Result<(), WorkflowError> {
    let mut by_id = BTreeMap::new();
    for node in nodes {
        validate_id(&node.id)?;
        if by_id.insert(node.id.as_str(), node).is_some() {
            return Err(invalid(format!("duplicate node `{}`", node.id)));
        }
        validate_node(node, in_loop)?;
    }

    if !by_id.contains_key(entry) {
        return Err(invalid(format!("missing entry node `{entry}`")));
    }
    for node in nodes {
        for target in targets(node) {
            if !by_id.contains_key(target) {
                return Err(invalid(format!(
                    "node `{}` points to unknown node `{target}`",
                    node.id
                )));
            }
        }
    }
    validate_edges(&by_id, entry)
}

fn validate_edges(nodes: &BTreeMap<&str, &Node>, entry: &str) -> Result<(), WorkflowError> {
    let mut visiting = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut stack = vec![(entry, false)];
    while let Some((id, exiting)) = stack.pop() {
        if exiting {
            visiting.remove(id);
            visited.insert(id);
            continue;
        }
        if visited.contains(id) {
            continue;
        }
        if !visiting.insert(id) {
            return Err(invalid(format!(
                "workflow graph contains a cycle at `{id}`"
            )));
        }
        stack.push((id, true));
        stack.extend(targets(nodes[id]).map(|target| (target, false)));
    }
    if let Some(id) = nodes.keys().find(|id| !visited.contains(*id)) {
        return Err(invalid(format!("node `{id}` is unreachable from entry")));
    }
    Ok(())
}

fn validate_node(node: &Node, in_loop: bool) -> Result<(), WorkflowError> {
    validate_schema(&node.output_schema)?;
    validate_transition(&node.transition)?;
    match &node.kind {
        NodeKind::Agent(spec) => validate_agent(spec),
        NodeKind::Fleet(spec) => {
            match &spec.fan_out {
                FanOut::Members(members) => {
                    if members.is_empty() {
                        return Err(invalid("fleet requires at least one fan-out member"));
                    }
                    for member in members {
                        validate_agent(&member.agent)?;
                    }
                }
                FanOut::Template(template) => {
                    validate_id(&template.binding)?;
                    if matches!(
                        template.binding.as_str(),
                        "inputs" | "incoming" | "nodes" | "state"
                    ) {
                        return Err(invalid("fan-out binding uses a reserved name"));
                    }
                    validate_agent(&template.member.agent)?;
                }
            }
            if (spec.aggregate == Aggregate::SynthesizerAgent) != spec.synthesizer_agent.is_some() {
                return Err(invalid(
                    "synthesizer_agent requires its matching aggregate strategy",
                ));
            }
            if let Some(member) = &spec.synthesizer_agent {
                validate_agent(&member.agent)?;
            }
            Ok(())
        }
        NodeKind::Command(spec) => {
            if !spec.argv.as_str().is_some_and(expression::is_template) {
                validate_argv(&spec.argv)?;
            }
            validate_timeout(spec.timeout_ms)
        }
        NodeKind::Router(spec) => {
            if node.transition.next.is_some() || node.transition.end.is_some() {
                return Err(invalid("router directs control with cases and default"));
            }
            for case in &spec.cases {
                validate_transition(&case.transition)?;
                expression::parse(&case.when)?;
            }
            validate_transition(&spec.default)
        }
        NodeKind::HumanGate { .. } if in_loop => {
            Err(invalid("human gates must be outside loop bodies"))
        }
        NodeKind::HumanGate { .. } => Ok(()),
        NodeKind::Loop(spec) => validate_loop(spec),
    }
}

fn validate_loop(spec: &LoopSpec) -> Result<(), WorkflowError> {
    if spec.max_iterations == 0 {
        return Err(invalid("loop requires a positive max_iterations"));
    }
    if spec.on_exhausted == Some(Outcome::Passed) {
        return Err(invalid("a loop cannot pass on exhaustion"));
    }
    expression::parse(&spec.until)?;
    validate_nodes(&spec.body, loop_entry(spec)?, true)
}

pub(super) fn loop_entry(spec: &LoopSpec) -> Result<&str, WorkflowError> {
    spec.entry
        .as_deref()
        .or_else(|| spec.body.first().map(|node| node.id.as_str()))
        .ok_or_else(|| invalid("loop body cannot be empty"))
}

fn validate_timeout(timeout_ms: Option<u64>) -> Result<(), WorkflowError> {
    if timeout_ms == Some(0) {
        return Err(invalid("timeout_ms must be positive"));
    }
    Ok(())
}

fn validate_agent(spec: &AgentSpec) -> Result<(), WorkflowError> {
    if !expression::is_template(&spec.role) {
        validate_id(&spec.role)?;
    }
    if spec
        .model
        .as_ref()
        .is_some_and(|model| model.trim().is_empty())
    {
        return Err(invalid("agent model cannot be empty"));
    }
    if let Some(thinking) = &spec.thinking
        && !expression::is_template(thinking)
    {
        validate_thinking(thinking)?;
    }
    if let Some(isolation) = &spec.isolation
        && !expression::is_template(isolation)
    {
        validate_isolation(isolation)?;
    }
    if let Some(scope) = &spec.write_scope
        && !contains_scope_template(scope)
    {
        scope_list(scope)?;
    }
    validate_timeout(spec.timeout_ms)
}

fn contains_scope_template(value: &Value) -> bool {
    value.as_str().is_some_and(|text| text.contains("${"))
        || value
            .as_array()
            .is_some_and(|items| items.iter().any(contains_scope_template))
}

pub(super) fn validate_thinking(value: &str) -> Result<(), WorkflowError> {
    if matches!(
        value,
        "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
    ) {
        Ok(())
    } else {
        Err(invalid(format!("invalid agent thinking level `{value}`")))
    }
}

pub(super) fn validate_isolation(value: &str) -> Result<(), WorkflowError> {
    if matches!(value, "shared" | "worktree") {
        Ok(())
    } else {
        Err(invalid(format!("invalid agent isolation `{value}`")))
    }
}

pub(super) fn validate_id(id: &str) -> Result<(), WorkflowError> {
    if !id.is_empty()
        && id
            .chars()
            .all(|letter| letter.is_ascii_alphanumeric() || matches!(letter, '-' | '_'))
    {
        Ok(())
    } else {
        Err(invalid(format!("invalid workflow identifier `{id}`")))
    }
}

fn validate_schema(value: &Value) -> Result<(), WorkflowError> {
    if value.is_null() || value.is_object() || value.is_boolean() {
        Ok(())
    } else {
        Err(invalid("schema must be an object or boolean"))
    }
}

fn validate_transition(transition: &Transition) -> Result<(), WorkflowError> {
    if transition.next.is_some() && transition.end.is_some() {
        Err(invalid("a transition can set next or end"))
    } else {
        Ok(())
    }
}

pub(super) fn targets(node: &Node) -> impl Iterator<Item = &str> {
    let router = match &node.kind {
        NodeKind::Router(spec) => Some(spec),
        _ => None,
    };
    node.transition
        .next
        .as_deref()
        .into_iter()
        .chain(router.into_iter().flat_map(|spec| {
            spec.cases
                .iter()
                .filter_map(|case| case.transition.next.as_deref())
                .chain(spec.default.next.as_deref())
        }))
}

pub(super) fn find_node<'a>(nodes: &'a [Node], id: &str) -> Result<&'a Node, WorkflowError> {
    nodes
        .iter()
        .find(|node| node.id == id)
        .ok_or_else(|| invalid(format!("unknown node `{id}`")))
}

pub(super) fn descendants(nodes: &[Node], root: &str) -> Result<Vec<String>, WorkflowError> {
    let mut pending = vec![root];
    let mut result = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if result.insert(id.to_owned()) {
            pending.extend(targets(find_node(nodes, id)?));
        }
    }
    Ok(result.into_iter().collect())
}

pub(super) fn validate_argv(value: &Value) -> Result<Vec<String>, WorkflowError> {
    let args = string_list(value, "argv")?;
    if args.first().is_none_or(String::is_empty) || args.iter().any(|arg| arg.contains('\0')) {
        return Err(invalid(
            "argv requires a program name and arguments without NUL characters",
        ));
    }
    Ok(args)
}

pub(super) fn scope_list(value: &Value) -> Result<Vec<String>, WorkflowError> {
    let entries = string_list(value, "write_scope")?;
    validate_scope(&[], &entries)?;
    Ok(entries)
}

fn string_list(value: &Value, field: &str) -> Result<Vec<String>, WorkflowError> {
    value
        .as_array()
        .ok_or_else(|| invalid(format!("{field} must be an array")))?
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| invalid(format!("{field} must contain strings")))
        })
        .collect()
}

pub(super) fn validate_scope(scope: &[String], allowed: &[String]) -> Result<(), WorkflowError> {
    use crate::fleet::scope;
    scope::validate_scope(allowed).map_err(|error| WorkflowError::Boundary(error.to_string()))?;
    scope::validate_scope(scope).map_err(|error| WorkflowError::Boundary(error.to_string()))?;
    if !scope::within(scope, allowed) {
        return Err(WorkflowError::Boundary(format!(
            "write scope {scope:?} exceeds workflow authority"
        )));
    }
    Ok(())
}
