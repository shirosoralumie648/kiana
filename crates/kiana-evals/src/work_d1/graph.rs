//! 计划图验证、保守并行宽度和串行派工安全点。

use std::collections::{BTreeMap, BTreeSet};

use super::types::{ArtifactId, PathScope, PlanRevision, StepId};

mod serial_dispatch;

pub use serial_dispatch::{
    BudgetLimits, BudgetReservation, ExecutionBudget, PersistedDispatch, SerialDispatchError,
    SerialDispatchGate, SerialStep, execute_serial_step,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StepBudgetEstimate {
    pub tokens: Option<u64>,
    pub cost_micros: Option<u64>,
    pub wall_clock_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStep {
    pub deps: BTreeSet<StepId>,
    pub external_deps: BTreeSet<ArtifactId>,
    pub produces: BTreeSet<ArtifactId>,
    pub reads: PathScope,
    pub writes: PathScope,
    pub policy_ref: Option<String>,
    pub estimated_cost: Option<StepBudgetEstimate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanGraph {
    pub revision: PlanRevision,
    pub steps: BTreeMap<StepId, PlanStep>,
    /// 由宿主提供已声明并解析的外部工件；计划步骤只能引用本集合中的工件。
    pub resolved_external_deps: BTreeSet<ArtifactId>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GraphValidationError {
    #[error("plan graph must contain at least one step")]
    EmptyGraph,
    #[error("step ID must not be empty")]
    EmptyStepId,
    #[error("step {step:?} depends on unknown step {dependency:?}")]
    DanglingDependency { step: StepId, dependency: StepId },
    #[error("step {0:?} depends on itself")]
    SelfDependency(StepId),
    #[error("dependency cycle blocks steps {0:?}")]
    Cycle(Vec<StepId>),
    #[error("artifact {artifact} has multiple producers: {first:?} and {second:?}")]
    MultipleProducers {
        artifact: ArtifactId,
        first: StepId,
        second: StepId,
    },
    #[error("invalid {access} scope for step {step:?}: {reason}")]
    InvalidPathScope {
        step: StepId,
        access: &'static str,
        reason: String,
    },
    #[error("step {step:?} has an undeclared or unresolved external dependency: {artifact}")]
    UnresolvedExternalDependency { step: StepId, artifact: ArtifactId },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedGraph {
    plan: PlanGraph,
    topological_order: Vec<StepId>,
}

pub fn validate_plan_graph(plan: PlanGraph) -> Result<ValidatedGraph, GraphValidationError> {
    if plan.steps.is_empty() {
        return Err(GraphValidationError::EmptyGraph);
    }
    if plan.steps.keys().any(|step| step.0.trim().is_empty()) {
        return Err(GraphValidationError::EmptyStepId);
    }

    let mut producers = BTreeMap::new();
    let mut in_degree = BTreeMap::new();
    let mut dependents = BTreeMap::<_, Vec<_>>::new();
    let mut ready = BTreeSet::new();
    for (id, step) in &plan.steps {
        for dep in &step.deps {
            if dep == id {
                return Err(GraphValidationError::SelfDependency(id.clone()));
            }
            if !plan.steps.contains_key(dep) {
                return Err(GraphValidationError::DanglingDependency {
                    step: id.clone(),
                    dependency: dep.clone(),
                });
            }
            dependents.entry(dep).or_default().push(id);
        }
        for artifact in &step.external_deps {
            if artifact.as_str().trim().is_empty()
                || !plan.resolved_external_deps.contains(artifact)
            {
                return Err(GraphValidationError::UnresolvedExternalDependency {
                    step: id.clone(),
                    artifact: artifact.clone(),
                });
            }
        }
        for artifact in &step.produces {
            if let Some(first) = producers.insert(artifact, id) {
                return Err(GraphValidationError::MultipleProducers {
                    artifact: artifact.clone(),
                    first: first.clone(),
                    second: id.clone(),
                });
            }
        }
        validate_scope(id, "read", &step.reads)?;
        validate_scope(id, "write", &step.writes)?;
        in_degree.insert(id, step.deps.len());
        if step.deps.is_empty() {
            ready.insert(id);
        }
    }

    let mut topological_order = Vec::with_capacity(plan.steps.len());
    while let Some(id) = ready.pop_first() {
        topological_order.push(id.clone());
        for &dependent in dependents.get(id).into_iter().flatten() {
            let count = in_degree.get_mut(dependent).expect("known dependent step");
            *count -= 1;
            if *count == 0 {
                ready.insert(dependent);
            }
        }
    }
    if topological_order.len() != plan.steps.len() {
        let blocked = in_degree
            .into_iter()
            .filter(|(_, count)| *count > 0)
            .map(|(id, _)| id.clone())
            .collect();
        return Err(GraphValidationError::Cycle(blocked));
    }
    Ok(ValidatedGraph {
        plan,
        topological_order,
    })
}

fn validate_scope(
    step: &StepId,
    access: &'static str,
    scope: &PathScope,
) -> Result<(), GraphValidationError> {
    let invalid = |reason| GraphValidationError::InvalidPathScope {
        step: step.clone(),
        access,
        reason,
    };
    scope.validate().map_err(invalid)?;
    if let PathScope::Paths { entries } = scope {
        for entry in entries {
            let drive_prefix =
                matches!(entry.as_bytes(), [first, b':', ..] if first.is_ascii_alphabetic());
            if drive_prefix || entry.split('/').any(|part| part.is_empty() || part == ".") {
                return Err(invalid(format!("non-canonical relative path `{entry}`")));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatibleWidthReport {
    pub ready_steps: Vec<StepId>,
    /// 按步骤 ID 贪心选出的两两兼容集合；宽度是可实现下界。
    pub compatible_steps: Vec<StepId>,
    pub width: usize,
    pub conflict_pairs: Vec<(StepId, StepId)>,
    /// 冲突对占全部无序就绪步骤对的比例，向上取整为基点。
    pub coupling_bps: u16,
}

impl ValidatedGraph {
    pub fn revision(&self) -> PlanRevision {
        self.plan.revision
    }

    pub fn steps(&self) -> &BTreeMap<StepId, PlanStep> {
        &self.plan.steps
    }

    pub fn topological_order(&self) -> &[StepId] {
        &self.topological_order
    }

    pub fn compatible_ready_width(&self, completed: &BTreeSet<StepId>) -> CompatibleWidthReport {
        let ready: Vec<_> = self
            .steps()
            .iter()
            .filter(|(id, step)| !completed.contains(*id) && step.deps.is_subset(completed))
            .collect();
        let mut selected = vec![false; ready.len()];
        let mut compatible_steps = Vec::new();
        let mut conflict_pairs = Vec::new();
        for (i, (id, step)) in ready.iter().enumerate() {
            let mut compatible = true;
            for (j, (previous_id, previous)) in ready[..i].iter().enumerate() {
                if scopes_conflict(previous, step) {
                    conflict_pairs.push(((*previous_id).clone(), (*id).clone()));
                    compatible &= !selected[j];
                }
            }
            if compatible {
                selected[i] = true;
                compatible_steps.push((*id).clone());
            }
        }
        conflict_pairs.sort_unstable();
        let pairs = (ready.len() as u128) * (ready.len().saturating_sub(1) as u128) / 2;
        let coupling_bps = if pairs == 0 {
            0
        } else {
            ((conflict_pairs.len() as u128) * 10_000).div_ceil(pairs) as u16
        };
        CompatibleWidthReport {
            ready_steps: ready.into_iter().map(|(id, _)| id.clone()).collect(),
            width: compatible_steps.len(),
            compatible_steps,
            conflict_pairs,
            coupling_bps,
        }
    }
}

fn scopes_conflict(left: &PlanStep, right: &PlanStep) -> bool {
    left.reads.is_unknown()
        || left.writes.is_unknown()
        || right.reads.is_unknown()
        || right.writes.is_unknown()
        || left.writes.overlaps(&right.reads)
        || left.writes.overlaps(&right.writes)
        || right.writes.overlaps(&left.reads)
}
