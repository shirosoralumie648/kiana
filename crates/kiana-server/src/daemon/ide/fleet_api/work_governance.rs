//! Validates workspace ownership for Work start, acceptance, and release operations.

use std::cell::RefCell;
use std::collections::BTreeMap;

use hyper::StatusCode;
use kiana_session::fleet::{AgentId, Fleet};
use kiana_session::role_charter::RoleCharter;
use kiana_session::subagent::IsolationMode;
use kiana_session::subagent::work_store::{WorkHeader, WorkLifecycle};
use kiana_session::work_d0::intent::GoalContract;
use kiana_session::work_d0::types::{ClauseId, WorkUid};
use kiana_session::work_engine::WorkEngine;
use kiana_session::work_pm_v2::host_authority::WorkflowCheckpointStore;
use kiana_session::work_pm_v2::{
    EarsAcceptance, FrozenInterface, WorkInitiation, WorkPackage, WorkProject, WorkProjectError,
    WorkStrategy, WorkWorkflowRequest,
};
use kiana_session::workflow::{WorkflowDefinition, WorkflowRun};
use serde::Deserialize;
use serde_json::Value;

use super::catalog::Catalog;
use super::{IdeError, engine_error, fleet_error, wire_error};

#[derive(Default)]
pub(super) struct WorkGovernance {
    projects: RefCell<BTreeMap<WorkUid, WorkProject>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkStart {
    work_uid: Option<WorkUid>,
    objective: Option<String>,
    goal: GoalContract,
    acceptance: Vec<AcceptanceInput>,
    max_budget_usd: f64,
    #[serde(default)]
    strategy: WorkStrategy,
    frozen_interfaces: BTreeMap<String, FrozenInterface>,
    packages: Vec<PackageInput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AcceptanceInput {
    id: ClauseId,
    statement: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PackageInput {
    charter_id: String,
    task: String,
    max_budget_usd: f64,
    isolation: Option<IsolationMode>,
}

pub(super) struct WorkflowStart {
    pub(super) definition: WorkflowDefinition,
    pub(super) run_id: String,
    pub(super) inputs: Value,
    pub(super) checkpoints: WorkflowCheckpointStore,
}

impl WorkGovernance {
    pub(super) fn remember(&self, uid: WorkUid, project: WorkProject) {
        self.projects.borrow_mut().insert(uid, project);
    }

    pub(super) fn project_for_agent(&self, agent: AgentId) -> Option<WorkProject> {
        self.projects
            .borrow()
            .values()
            .find(|project| project.owns_agent(agent))
            .cloned()
    }

    pub(super) fn agent_charters(&self) -> Vec<(AgentId, RoleCharter)> {
        self.projects
            .borrow()
            .values()
            .flat_map(WorkProject::agent_charters)
            .collect()
    }

    pub(super) async fn start(
        &self,
        engine: &WorkEngine,
        owner: &str,
        fleet: &Fleet,
        catalog: &Catalog,
        request: WorkStart,
        workflow: WorkflowStart,
    ) -> Result<(WorkflowRun, WorkUid, WorkProject), IdeError> {
        let packages = request
            .packages
            .iter()
            .map(|package| package.resolve(catalog))
            .collect::<Result<_, _>>()?;
        let header = match &request.work_uid {
            Some(uid) => owned_work(engine, owner, uid).await?,
            None => request.create_work(engine).await?,
        };
        request.validate_contract(&header)?;
        let uid = WorkUid(header.work_uid);
        let project = self.project(fleet, catalog, &uid, request)?;
        let run = engine
            .start_recorded_workflow(
                &project,
                WorkWorkflowRequest {
                    definition: workflow.definition,
                    run_id: workflow.run_id,
                    inputs: workflow.inputs,
                    checkpoints: workflow.checkpoints,
                    packages,
                },
                header.revision,
            )
            .map_err(engine_error)?;
        self.projects
            .borrow_mut()
            .insert(uid.clone(), project.clone());
        Ok((run, uid, project))
    }

    fn project(
        &self,
        fleet: &Fleet,
        catalog: &Catalog,
        uid: &WorkUid,
        request: WorkStart,
    ) -> Result<WorkProject, IdeError> {
        let acceptance: Vec<_> = request
            .acceptance
            .into_iter()
            .map(|clause| EarsAcceptance {
                id: clause.id,
                statement: clause.statement,
            })
            .collect();
        if let Some(project) = self.projects.borrow().get(uid) {
            let ready = project
                .plan()
                .is_some_and(|plan| plan.interfaces == request.frozen_interfaces)
                && project.goal() == request.goal
                && project.acceptance() == acceptance
                && project.strategy() == request.strategy
                && project.budget().map_err(work_error)?.limit_usd.to_bits()
                    == request.max_budget_usd.to_bits();
            return if ready {
                Ok(project.clone())
            } else {
                Err(IdeError::new(
                    StatusCode::CONFLICT,
                    "E_WORK_PLAN_CONFLICT",
                    "The Work already has a frozen plan, budget and strategy",
                ))
            };
        }
        let mut authority = catalog.authority().clone();
        authority
            .rules
            .verification_checks
            .extend(acceptance.iter().map(|check| check.id.as_str().to_owned()));
        let project = WorkProject::new(
            fleet.clone(),
            authority,
            WorkInitiation {
                work: uid.clone(),
                goal: request.goal,
                acceptance,
                max_budget_usd: request.max_budget_usd,
                strategy: request.strategy,
            },
        )
        .map_err(work_error)?;
        project
            .freeze_plan(request.frozen_interfaces)
            .map_err(work_error)?;
        Ok(project)
    }
}

impl WorkStart {
    async fn create_work(&self, engine: &WorkEngine) -> Result<WorkHeader, IdeError> {
        let objective = self
            .objective
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| IdeError::invalid("A new Work requires an explicit objective"))?;
        if !self.has_objective(objective)
            || self.acceptance.is_empty()
            || self.acceptance.iter().any(|check| {
                check.id.as_str().trim().is_empty()
                    || !check.statement.to_ascii_lowercase().contains(" shall ")
            })
            || !self.max_budget_usd.is_finite()
            || self.max_budget_usd <= 0.0
        {
            return Err(IdeError::invalid(
                "A new Work requires a confirmed goal, EARS checks and a positive budget",
            ));
        }
        let criteria = self
            .acceptance
            .iter()
            .map(|clause| clause.statement.clone())
            .collect();
        engine
            .create(objective, criteria)
            .await
            .map_err(|error| wire_error(StatusCode::CONFLICT, "E_WORK_UNAVAILABLE", error))
    }

    fn has_objective(&self, objective: &str) -> bool {
        self.goal
            .clauses()
            .values()
            .any(|clause| clause.text == objective)
    }

    fn validate_contract(&self, header: &WorkHeader) -> Result<(), IdeError> {
        if !self.has_objective(&header.objective)
            || self
                .objective
                .as_ref()
                .is_some_and(|objective| objective.trim() != header.objective)
            || header.constraints.iter().any(|constraint| {
                !self
                    .goal
                    .must_not()
                    .values()
                    .any(|clause| clause.text() == constraint)
            })
            || !self
                .acceptance
                .iter()
                .map(|clause| &clause.statement)
                .eq(&header.acceptance_criteria)
        {
            return Err(IdeError::new(
                StatusCode::CONFLICT,
                "E_WORK_CONTRACT_CONFLICT",
                "The goal, constraints and EARS checks must match the owned Work",
            ));
        }
        Ok(())
    }
}

impl PackageInput {
    fn resolve(&self, catalog: &Catalog) -> Result<WorkPackage, IdeError> {
        Ok(WorkPackage {
            charter: catalog.saved_charter(&self.charter_id)?,
            task: self.task.clone(),
            max_budget_usd: self.max_budget_usd,
            isolation: self.isolation,
        })
    }
}

async fn owned_work(
    engine: &WorkEngine,
    owner: &str,
    uid: &WorkUid,
) -> Result<WorkHeader, IdeError> {
    let header = engine
        .list()
        .await
        .map_err(|error| wire_error(StatusCode::CONFLICT, "E_WORK_UNAVAILABLE", error))?
        .into_iter()
        .find(|header| {
            header.work_uid == uid.as_str()
                && header.owner_conversation_id == owner
                && !header.detached
                && !header.reference_only
        })
        .ok_or_else(|| IdeError::not_found("Unknown owned Work"))?;
    if !matches!(header.state, WorkLifecycle::Open | WorkLifecycle::Rejected) {
        return Err(IdeError::new(
            StatusCode::CONFLICT,
            "E_WORK_UNAVAILABLE",
            "The Work must be open for execution",
        ));
    }
    Ok(header)
}

pub(super) fn work_error(error: WorkProjectError) -> IdeError {
    if let WorkProjectError::Fleet(error) = error {
        return fleet_error(error);
    }
    let (status, code) = match &error {
        WorkProjectError::Blocked(_) => (StatusCode::CONFLICT, "E_WORK_PLAN_CONFLICT"),
        WorkProjectError::Budget(_) => (StatusCode::FORBIDDEN, "E_WORK_BUDGET"),
        WorkProjectError::Charter(_) => (StatusCode::FORBIDDEN, "E_WORK_CHARTER"),
        _ => (StatusCode::BAD_REQUEST, "E_WORK_INVALID"),
    };
    wire_error(status, code, error)
}
