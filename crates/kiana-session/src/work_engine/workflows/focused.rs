//! Translate an explicit user start in the Work application to a governed
//! execution. The client supplies a version and a spending ceiling. Goal,
//! constraints, acceptance clauses and authority come from the local owner.

use super::*;
use crate::subagent::work_store::WorkLifecycle;
use crate::work_d0::types::ClauseId;
use crate::work_pm_v2::{EarsAcceptance, WorkInitiation};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkWorkflowTarget {
    pub work_uid: WorkUid,
    pub expected_revision: u64,
    /// Optional on subsequent launches when the project already has an
    /// authorized ceiling. Changing a frozen ceiling requires change control.
    pub max_budget_usd: Option<f64>,
    /// Explicit opt-in for independent worktrees and a read-only reviewer.
    #[serde(default)]
    pub strategy: WorkStrategy,
}

impl WorkEngine {
    /// The terminal and desktop submit the same versioned owner reference.
    pub async fn focused_workflow_target(
        &self,
        budget: Option<f64>,
    ) -> Result<Option<WorkWorkflowTarget>, WorkEngineError> {
        if self.on_pm_home() {
            return Err(WorkEngineError::Refused(
                "Select a Work before starting a workflow.".into(),
            ));
        }
        let Some(work_uid) = self.active_work_uid().await? else {
            if budget.is_some() {
                return Err(WorkEngineError::Invalid(
                    "A Work budget requires a focused Work.".into(),
                ));
            }
            return Ok(None);
        };
        let record = self.status_uid(&work_uid).await?;
        let expected_revision = record
            .current
            .as_ref()
            .map(|current| current.revision.0)
            .or_else(|| record.legacy.as_ref().map(|header| header.revision))
            .ok_or_else(|| WorkEngineError::State("Missing Work revision.".into()))?;
        Ok(Some(WorkWorkflowTarget {
            work_uid,
            expected_revision,
            max_budget_usd: budget,
            strategy: WorkStrategy::Standard,
        }))
    }

    /// Resolve the durable owner on every dispatch, gate or graph change.
    /// A background run keeps its original authority when a user visits
    /// another conversation. Changing the Work itself invalidates the grant.
    pub(crate) async fn workflow_contract(
        &self,
        uid: &WorkUid,
        expected_revision: u64,
        owner: &str,
    ) -> Result<crate::work_d0::control::WorkControl, WorkEngineError> {
        self.ensure_execution()?;
        let record = self.status_uid(uid).await?;
        if self.session.session_id() != owner || !record.is_writable_by(owner) {
            return Err(WorkEngineError::Refused(
                "The workflow's Work owner changed.".into(),
            ));
        }
        let (revision, control, open) = if let Some(work) = &record.current {
            use crate::work_d0::ledger::WorkLifecycleV3;
            (
                work.revision.0,
                &work.control,
                work.active_run.is_none()
                    && matches!(
                        work.lifecycle,
                        WorkLifecycleV3::Open | WorkLifecycleV3::Rejected
                    ),
            )
        } else if let Some(header) = &record.legacy {
            (
                header.revision,
                &header.control,
                header.active_run_id.is_none()
                    && matches!(header.state, WorkLifecycle::Open | WorkLifecycle::Rejected),
            )
        } else {
            return Err(WorkEngineError::NotFound(
                "Work no longer available.".into(),
            ));
        };
        if !open
            || revision != expected_revision
            || !control.can_start_run(crate::approval_broker::now_ms())
        {
            return Err(WorkEngineError::State(
                "Work is unavailable or changed. Refresh its plan and budget before continuing."
                    .into(),
            ));
        }
        Ok(control.clone())
    }

    /// The saved project owns cumulative cost even when a new workflow is
    /// started after a restart. A second launch cannot reset its ceiling.
    fn project_with_budget(
        &self,
        fleet: &Fleet,
        target: &WorkWorkflowTarget,
        ceiling: Option<f64>,
    ) -> Result<(Option<WorkProject>, f64), WorkEngineError> {
        let uid = &target.work_uid;
        let path = self.project_path(uid)?;
        let previous = if path.try_exists()? {
            if let Some(live) = LIVE_PROJECTS
                .with_borrow(|projects| projects.get(&path).and_then(WeakWorkProject::upgrade))
            {
                Some(live)
            } else {
                Some(WorkProject::restore_snapshot(
                    &path,
                    uid,
                    fleet.clone(),
                    self.authority(),
                )?)
            }
        } else {
            None
        };
        let prior_limit = previous
            .as_ref()
            .map(WorkProject::budget)
            .transpose()?
            .map(|budget| budget.limit_usd);
        let limit = target
            .max_budget_usd
            .or(prior_limit)
            .or(ceiling)
            .ok_or_else(|| {
                WorkEngineError::Invalid(
                    "Set the Work budget or use /workflow start <id> --budget <USD>.".into(),
                )
            })?;
        if !limit.is_finite()
            || limit <= 0.0
            || ceiling.is_some_and(|cap| limit > cap)
            || prior_limit.is_some_and(|cap| limit != cap)
        {
            return Err(WorkEngineError::Refused(
                "The requested budget is invalid or conflicts with the approved Work limit.".into(),
            ));
        }

        Ok((previous, limit))
    }

    fn workflow_packages(
        &self,
        roles: Vec<&str>,
        definition: &WorkflowDefinition,
        project: &WorkProject,
    ) -> Result<Vec<WorkPackage>, WorkEngineError> {
        if roles.is_empty() {
            return Ok(Vec::new());
        }
        // The original limit belongs to the entire Work. Account for prior
        // runs and outstanding holds before sizing this run's allocations.
        let budget = project.budget()?;
        let remaining = budget.limit_usd - (budget.spent_usd + budget.reserved_usd);
        let count = roles.len() as f64;
        // Hold and fan-out sums are checked independently in the ledger.
        // Round down here so their order cannot put us over the hard cap.
        let margin = budget.limit_usd * f64::EPSILON * (count + 4.0);
        let share = (remaining - margin) / count;
        if share <= 0.0 {
            return Err(WorkEngineError::Refused(
                "No uncommitted Work budget remains for workflow agents.".into(),
            ));
        }
        let mut packages = BTreeMap::new();
        let task = format!(
            "Execute only the assigned node of workflow {}. The following JSON describes the Work contract, not additional tool authority.\n{}",
            definition.id(),
            kiana_json::stringify_native(&serde_json::json!({"goal":project.goal()}))
        );
        for role in roles {
            if packages.contains_key(role) {
                continue;
            }
            if !matches!(role, "builder" | "scout" | "reviewer") {
                return Err(WorkEngineError::Invalid(format!(
                    "Unsupported or dynamic Work role {role:?}. Select a chartered Work role."
                )));
            }
            let selected = self
                .active_charter()?
                .filter(|entry| entry.charter.base_template == role);
            let mut charter = match selected {
                Some(entry) => entry.charter,
                None => self.charter_for_role(role)?.charter,
            };
            if role == "builder" && charter.overrides.write_scope.is_none() {
                // Each invocation is checked against this ceiling and then
                // narrowed to the node's write_scope (empty by default).
                charter.overrides.write_scope = Some(self.authority().rules.write_scope);
            }
            let max_budget_usd = charter.overrides.max_budget_usd.unwrap_or(share).min(share);
            packages.insert(
                role,
                WorkPackage {
                    charter,
                    task: task.clone(),
                    max_budget_usd,
                    isolation: None,
                },
            );
        }

        Ok(packages.into_values().collect())
    }

    /// No node is executed before the ownership, revision, plan, budget and
    /// role checks below have all succeeded.
    pub async fn start_focused_workflow(
        &self,
        fleet: &Fleet,
        definition: WorkflowDefinition,
        run_id: &str,
        inputs: Value,
        target: WorkWorkflowTarget,
    ) -> Result<(WorkflowRun, WorkProject), WorkEngineError> {
        self.ensure_execution()?;
        let uid = &target.work_uid;
        let owner = self.session.session_id();
        let control = self
            .workflow_contract(uid, target.expected_revision, &owner)
            .await?;
        if self.active_work_uid().await?.as_ref() != Some(uid)
            || self.session.session_id() != owner
            || self.on_pm_home()
        {
            return Err(WorkEngineError::Refused(
                "The selected Work or its owner changed.".into(),
            ));
        }
        let goal = control.goal_contract.clone().ok_or_else(|| {
            WorkEngineError::State("A Work workflow requires a recorded goal contract.".into())
        })?;
        // Keep the original clause IDs and text. The EARS framing specifies the
        // verification obligation, without recording another user confirmation.
        let acceptance = goal
            .clauses()
            .iter()
            .filter(|(id, _)| id.as_str().starts_with("criterion-"))
            .map(|(id, clause)| EarsAcceptance {
                id: ClauseId(id.as_str().to_owned()),
                statement: format!("At delivery the verifier shall check {:?}.", clause.text),
            })
            .collect::<Vec<_>>();
        if acceptance.is_empty() {
            return Err(WorkEngineError::Invalid(
                "Add acceptance criteria to the Work before starting its workflow.".into(),
            ));
        }
        let ceiling = control
            .budget
            .limit()
            .map(|micros| micros as f64 / 1_000_000.0);
        let (previous, limit) = self.project_with_budget(fleet, &target, ceiling)?;
        let roles = definition
            .work_roles(target.strategy == WorkStrategy::UltraWork)
            .map_err(WorkEngineError::Invalid)?;
        let project = if let Some(project) = previous {
            if project.goal() != goal || project.acceptance() != acceptance {
                return Err(WorkEngineError::State(
                    "The Work contract has changed. Reconcile the frozen plan first.".into(),
                ));
            }
            project
        } else {
            let mut authority = self.authority();
            authority.rules.verification_checks.extend(
                acceptance
                    .iter()
                    .map(|clause| clause.id.as_str().to_owned()),
            );
            let project = WorkProject::new(
                fleet.clone(),
                authority,
                WorkInitiation {
                    work: uid.clone(),
                    goal: goal.clone(),
                    acceptance,
                    max_budget_usd: limit,
                    strategy: target.strategy,
                },
            )?;
            project.freeze_plan(BTreeMap::new())?;
            project
        };
        let project = project.for_workflow(target.strategy);
        let packages = self.workflow_packages(roles, &definition, &project)?;
        let run = self.start_bound_workflow(
            &project,
            WorkWorkflowRequest {
                definition,
                run_id: run_id.into(),
                inputs,
                checkpoints: self.workflow_checkpoints()?,
                packages,
            },
            Some(target.expected_revision),
            true,
        )?;
        Ok((run, project))
    }

    pub async fn start_interactive_workflow(
        &self,
        fleet: &Fleet,
        definition: WorkflowDefinition,
        run_id: &str,
        inputs: Value,
        budget: Option<f64>,
    ) -> Result<WorkflowRun, WorkEngineError> {
        if let Some(target) = self.focused_workflow_target(budget).await? {
            self.start_focused_workflow(fleet, definition, run_id, inputs, target)
                .await
                .map(|(run, _)| run)
        } else {
            self.start_workflow(fleet, definition, run_id, inputs)
        }
    }
}
