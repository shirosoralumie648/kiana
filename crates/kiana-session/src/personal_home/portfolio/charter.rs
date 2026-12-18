//! User-confirmed project goals and boundaries. Each Work freezes the version
//! it received. Revising the charter never rewrites an old Work or verdict.
use super::*;
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Stamp {
    project_id: uuid::Uuid,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Charter {
    pub stamp: Stamp,
    pub goal: Option<String>,
    pub constraints: Vec<String>,
    pub must_not: Vec<String>,
}

impl Stamp {
    pub fn valid(&self) -> bool {
        !self.project_id.is_nil() && self.revision > 0
    }
}

impl Charter {
    fn valid(&self) -> bool {
        let text = |s: &str| {
            !s.is_empty() && s.len() <= 384 && s == s.trim() && !s.chars().any(char::is_control)
        };
        self.stamp.valid()
            && (self.goal.is_some() || self.constraints.is_empty() && self.must_not.is_empty())
            && self.goal.as_deref().is_none_or(text)
            && self.constraints.len() <= 6
            && self.must_not.len() <= 6
            && self
                .constraints
                .iter()
                .chain(&self.must_not)
                .all(|value| text(value))
    }

    /// The receiving Work stores these in its existing GoalContract. This
    /// text informs the plan. It grants neither access nor execution rights.
    pub fn contract(&self) -> (Vec<String>, Vec<String>) {
        let Some(goal) = &self.goal else {
            return Default::default();
        };
        let mut constraints = vec![format!(
            "Project {} · charter v{} · ongoing goal: {}",
            self.stamp.project_id, self.stamp.revision, goal,
        )];
        constraints.extend(self.constraints.iter().cloned());
        (constraints, self.must_not.clone())
    }
}

/// Compute invalidation in insertion order before any presentation sorting.
/// Backwards-only dependency edges make one pass sufficient even across projects.
pub(super) fn classify(state: &mut Portfolio) -> Result<()> {
    let mut identities = HashSet::new();
    for (alias, charter) in &state.charters {
        if !state.projects.contains_key(alias)
            || !charter.valid()
            || !identities.insert(charter.stamp.project_id)
        {
            return Err("Invalid project charter.".into());
        }
    }
    let mut obsolete = HashSet::new();
    for ticket in &mut state.tickets {
        if ticket.charter.as_ref().is_some_and(|stamp| !stamp.valid()) {
            return Err("Invalid handoff charter reference.".into());
        }
        let current = state.charters.get(&ticket.project).map(|c| &c.stamp);
        ticket.outdated = state.projects.get(&ticket.project) != Some(&ticket.binding)
            || ticket.charter.as_ref() != current
            || ticket.after.iter().any(|id| obsolete.contains(id.as_str()));
        if ticket.outdated {
            obsolete.insert(ticket.id.as_str());
        }
    }
    Ok(())
}

fn display(state: &Portfolio, alias: &str) -> Result<Value> {
    if !state.projects.contains_key(alias) {
        return Err("Register the project with kiana work link first.".into());
    }
    let current = state.charters.get(alias);
    Ok(json!({
        "project":alias, "revision":current.map_or(0, |c| c.stamp.revision),
        "projectId":current.map(|c| c.stamp.project_id),
        "goal":current.and_then(|c| c.goal.as_deref()),
        "constraints":current.map(|c| &c.constraints).cloned().unwrap_or_default(),
        "mustNot":current.map(|c| &c.must_not).cloned().unwrap_or_default(),
    }))
}

pub fn project_charter(root: &Path, alias: &str) -> Result<Value> {
    display(&projection::snapshot(root)?, alias)
}

/// Only an explicit local edit in the receiving project may change its charter.
/// The checked revision also covers clear, preventing a stale overwrite.
pub fn revise_charter(
    root: &Path,
    cwd: &Path,
    alias: &str,
    expected: u64,
    goal: Option<String>,
    constraints: Vec<String>,
    must_not: Vec<String>,
) -> Result<Value> {
    let target = binding(cwd)?;
    update(root, |state| {
        if state.projects.get(alias) != Some(&target) {
            return Err("Edit the charter in the registered project directory.".into());
        }
        let old = state.charters.get(alias);
        if old.map_or(0, |c| c.stamp.revision) != expected {
            return Err("The project charter changed. Check the current revision first.".into());
        }
        let next = Charter {
            stamp: Stamp {
                project_id: old.map_or_else(uuid::Uuid::new_v4, |c| c.stamp.project_id),
                revision: expected
                    .checked_add(1)
                    .ok_or("Project revision exhausted.")?,
            },
            goal,
            constraints,
            must_not,
        };
        if !next.valid() {
            return Err("Use one goal and up to six constraints and exclusions each. Each item must be a single line of 1–384 bytes.".into());
        }
        if old.map_or(next.goal.is_none(), |old| {
            old.goal == next.goal
                && old.constraints == next.constraints
                && old.must_not == next.must_not
        }) {
            return display(state, alias);
        }
        state.charters.insert(alias.to_owned(), next);
        let active = state
            .tickets
            .iter()
            .filter(|t| t.state == State::Running && !t.outdated)
            .map(|t| t.id.clone())
            .collect::<HashSet<_>>();
        classify(state)?;
        if state
            .tickets
            .iter()
            .any(|t| t.outdated && active.contains(&t.id))
        {
            return Err(
                "A running handoff relies on this charter. Finish or reconcile it first.".into(),
            );
        }
        display(state, alias)
    })
}
