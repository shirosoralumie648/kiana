//! Optional host-provided field contracts. No tool description is trusted here.
use super::{ToolSearchMatch, is_searchable};
use kiana_ext_api::types::ToolInfo;
use std::collections::{HashMap, HashSet};

/// A host-attested field name and type. Values are never collected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedField {
    /// Field name, exact and case-sensitive.
    pub name: String,
    /// Host-defined type identifier, exact and case-sensitive.
    pub field_type: String,
}

/// Host-attested required input fields and produced output fields for a tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedToolFields {
    /// Globally registered tool name.
    pub name: String,
    /// Namespace as registered in the host catalog.
    pub namespace: String,
    /// All required inputs (an empty list means no required inputs).
    pub inputs: Vec<TrustedField>,
    /// Fields produced on success.
    pub outputs: Vec<TrustedField>,
}

/// Trusted snapshot for this turn; no actual parameter values are included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedSearchContext {
    /// Field names currently available to the model in this turn.
    pub known_fields: Vec<String>,
    /// Complete host-attested contracts for the relevant namespace.
    pub tools: Vec<TrustedToolFields>,
}

/// Preserve the BM25 prefix except possibly replacing its final slot with one
/// immediately executable producer. Any ambiguity keeps the original prefix.
pub(super) fn preserve_prerequisite(
    matches: &mut [ToolSearchMatch],
    ranked: &[ToolSearchMatch],
    all: &[ToolInfo],
    active: &[String],
    context: &TrustedSearchContext,
) {
    let Some(target) = matches.first() else {
        return;
    };
    let mut names = HashSet::new();
    // Activation and result rendering are keyed only by name. Ambiguous names
    // therefore cannot safely be resolved by namespace here.
    if all.iter().any(|tool| !names.insert(tool.name.as_str())) {
        return;
    }
    let Some(target_tool) = all.iter().find(|tool| tool.name == target.name) else {
        return;
    };
    let Some(namespace) = target_tool
        .namespace
        .as_ref()
        .map(|ns| ns.name.as_str())
        .filter(|ns| !ns.is_empty())
    else {
        return;
    };
    let specs: Vec<_> = context
        .tools
        .iter()
        .filter(|spec| spec.namespace == namespace)
        .collect();
    let Some(contracts) = validate(&specs, all, namespace) else {
        return;
    };
    let Some(target_contract) = contracts.get(target.name.as_str()) else {
        return;
    };
    if specs_has_cycle_reachable_from(&specs, target_contract.name.as_str()) {
        return;
    }
    let known: HashSet<_> = context.known_fields.iter().map(String::as_str).collect();
    if known.contains("") {
        return;
    }
    let missing: Vec<_> = target_contract
        .inputs
        .iter()
        .filter(|field| !known.contains(field.name.as_str()))
        .collect();
    if missing.is_empty() {
        return;
    }
    // An already-active producer is available to the model; do not displace
    // any BM25 hit merely to offer an alternative producer.
    let ready = |contract: &TrustedToolFields| {
        contract.name != target.name
            && contract
                .inputs
                .iter()
                .all(|field| known.contains(field.name.as_str()))
            && missing
                .iter()
                .all(|need| contract.outputs.iter().any(|output| output == *need))
    };
    // The producer need not share a word with a query about the consumer.
    // Prefer already available producers, then the highest BM25 score.
    // A name-only activation interface cannot safely address duplicate names.
    let mut best: Option<ToolSearchMatch> = None;
    for spec in specs.iter().filter(|s| ready(s)) {
        let Some(tool) = all.iter().find(|tool| tool.name == spec.name) else {
            continue;
        };
        if active.contains(&tool.name) {
            if is_searchable(tool.exposure)
                || tool.exposure == kiana_ext_api::tool_types::ToolExposure::Direct
            {
                return;
            }
            continue;
        }
        if !is_searchable(tool.exposure) {
            continue;
        }
        if matches.iter().any(|item| item.name == tool.name) {
            return;
        }
        let score = ranked
            .iter()
            .find(|m| m.name == tool.name)
            .map_or(0., |m| m.score);
        if best
            .as_ref()
            .is_none_or(|old| score > old.score || (score == old.score && tool.name < old.name))
        {
            best = Some(ToolSearchMatch {
                name: tool.name.clone(),
                score,
            });
        }
    }
    if let (Some(last), Some(producer)) = (matches.last_mut(), best) {
        *last = producer;
    }
}

fn validate<'a>(
    specs: &[&'a TrustedToolFields],
    all: &[ToolInfo],
    namespace: &str,
) -> Option<HashMap<&'a str, &'a TrustedToolFields>> {
    // This is a local hint for small trusted catalogs. Bound graph work,
    // including DFS depth, and leave larger catalogs on the ordinary ranker.
    if specs.len() > 128 || specs.iter().any(|s| s.inputs.len() + s.outputs.len() > 32) {
        return None;
    }
    let mut contracts = HashMap::new();
    let mut types = HashMap::new();
    for spec in specs {
        if spec.name.is_empty() || contracts.insert(spec.name.as_str(), *spec).is_some() {
            return None;
        }
        if !all.iter().any(|tool| {
            tool.name == spec.name
                && tool
                    .namespace
                    .as_ref()
                    .is_some_and(|ns| ns.name == namespace)
        }) {
            return None;
        }
        for fields in [&spec.inputs, &spec.outputs] {
            let mut seen = HashSet::new();
            for field in fields {
                if field.name.is_empty()
                    || field.field_type.is_empty()
                    || !seen.insert(field.name.as_str())
                {
                    return None;
                }
                if types
                    .insert(field.name.as_str(), field.field_type.as_str())
                    .is_some_and(|old| old != field.field_type.as_str())
                {
                    return None;
                }
            }
        }
    }
    Some(contracts)
}

// Only cycles on the input-producer chain of the first BM25 target can block
// its prerequisite replacement. Unrelated cycles elsewhere in the namespace
// must not evict a producer chain that is usable for this target.
fn specs_has_cycle_reachable_from(specs: &[&TrustedToolFields], target: &str) -> bool {
    fn visit(index: usize, specs: &[&TrustedToolFields], marks: &mut [u8]) -> bool {
        if marks[index] == 1 {
            return true;
        }
        if marks[index] == 2 {
            return false;
        }
        marks[index] = 1;
        for (next, producer) in specs.iter().enumerate() {
            if specs[index]
                .inputs
                .iter()
                .any(|input| producer.outputs.contains(input))
                && visit(next, specs, marks)
            {
                return true;
            }
        }
        marks[index] = 2;
        false
    }
    let Some(start) = specs.iter().position(|spec| spec.name == target) else {
        return true;
    };
    let mut marks = vec![0; specs.len()];
    visit(start, specs, &mut marks)
}
