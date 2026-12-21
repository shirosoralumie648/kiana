//! Persist the actual graph supplied with a replan. A disposition belongs
//! to its graph revision, not to a later approval of another revision.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphStep {
    #[serde(alias = "id")]
    pub node_id: String,
    pub title: String,
    #[serde(default)]
    pub prerequisites: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanVersion {
    pub objective: Option<String>,
    pub steps: Option<Vec<GraphStep>>,
    pub disposition: PlanDisposition,
}

impl WorkControl {
    pub fn plan_version(&self) -> PlanVersion {
        PlanVersion {
            objective: self.objective.clone(),
            steps: self.steps.clone(),
            disposition: self.plan,
        }
    }

    /// Only v2 needs to save a version before the header is replaced. The
    /// reducer for v3 must not change the historical serialization on replay.
    pub(crate) fn apply_legacy(
        &mut self,
        lifecycle: &mut WorkLifecycleV3,
        active_run: Option<&str>,
        change: &WorkControlChange,
    ) -> Result<(), CommitError> {
        let previous = self.graph_revision;
        let version = self.plan_version();
        self.apply(lifecycle, active_run, change)?;
        if self.graph_revision != previous {
            self.plan_versions.insert(previous, version);
        }
        Ok(())
    }
}

pub(super) fn validated(input: &Value) -> Result<Vec<GraphStep>, CommitError> {
    use std::collections::BTreeSet;
    let list = input
        .as_array()
        .filter(|list| list.len() <= 128)
        .ok_or_else(|| invalid("steps must be an array of up to 128 nodes"))?;
    let mut pending = BTreeMap::new();
    let mut steps = Vec::with_capacity(list.len());
    for item in list {
        let step: GraphStep = serde_json::from_value(item.clone())
            .map_err(|_| invalid("each step requires node_id, title and optional prerequisites"))?;
        let id = &step.node_id;
        let deps: BTreeSet<_> = step.prerequisites.iter().cloned().collect();
        if id.trim().is_empty()
            || id.len() > 128
            || id.trim() != id
            || id.chars().any(char::is_control)
            || step.title.trim().is_empty()
            || step.title.len() > 512
            || step.title.chars().any(char::is_control)
            || deps.len() > 16
            || deps.len() != step.prerequisites.len()
            || pending.insert(id.clone(), deps).is_some()
        {
            return Err(invalid("invalid or duplicate plan node"));
        }
        steps.push(step);
    }
    while !pending.is_empty() {
        let ready = pending
            .iter()
            .find(|(_, deps)| deps.is_empty())
            .map(|(id, _)| id.clone())
            .ok_or_else(|| invalid("plan prerequisites contain a cycle or missing node"))?;
        pending.remove(&ready);
        for deps in pending.values_mut() {
            deps.remove(&ready);
        }
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rejects_bad_graphs_without_inventing_nodes() {
        let a = json!({"node_id":"a","title":"first"});
        for steps in [
            json!([a, a]),
            json!([{"id":"b","title":"second","prerequisites":["missing"]}]),
            json!([{"id":"b","title":"second","prerequisites":["b"]}]),
            json!([{"id":"b","title":"second","state":"Complete"}]),
        ] {
            assert!(validated(&steps).is_err());
        }
        let steps =
            validated(&json!([a,{"id":"b","title":"second","prerequisites":["a"]}])).unwrap();
        assert_eq!(steps[1].prerequisites, ["a"]);
    }
}
