//! Direct Work exploration experiments using the production Fleet and reviewer.

use kiana_resources::system_prompt::PromptMode;
use kiana_session::fleet::AgentId;
use kiana_session::work_d0::PlanRevision;
use kiana_session::work_pm_v2::{
    ActiveFleetAgents, WorkActor, WorkPackage, WorkPhase, WorkProject, WorkProjectError,
    WorkStrategy,
};

pub use kiana_session::work_pm_v2::{DecisionCard, Exploration, ExplorationEvidence};

#[derive(Debug)]
pub struct UltraWorkResult {
    pub revision: PlanRevision,
    pub explorations: Vec<ExplorationEvidence>,
    pub reviewer: Option<AgentId>,
    pub decision: Option<DecisionCard>,
}

pub fn strategy_for_mode(mode: PromptMode, requested: WorkStrategy) -> WorkStrategy {
    if mode == PromptMode::WorkMasterPm {
        requested
    } else {
        WorkStrategy::Standard
    }
}

/// Compare isolated hypotheses in Ultra-Work, or dispatch the first proposal for Standard Work.
pub async fn explore(
    work: &WorkProject,
    alternatives: Vec<Exploration>,
    reviewer: WorkPackage,
) -> Result<UltraWorkResult, WorkProjectError> {
    if work.strategy() == WorkStrategy::UltraWork {
        let result = work
            .compare_explorations(alternatives, reviewer, &[])
            .await?;
        return Ok(UltraWorkResult {
            revision: result.revision,
            explorations: result.explorations,
            reviewer: Some(result.reviewer),
            decision: Some(result.decision),
        });
    }
    let plan = work
        .plan()
        .filter(|_| matches!(work.phase(), WorkPhase::Planned | WorkPhase::Executing))
        .ok_or_else(|| WorkProjectError::Blocked("an executable frozen plan is required".into()))?;
    let first = alternatives
        .into_iter()
        .next()
        .filter(|option| {
            !option.hypothesis.trim().is_empty() && !option.falsification.trim().is_empty()
        })
        .ok_or_else(|| {
            WorkProjectError::Invalid(
                "exploration requires a hypothesis and a falsification check".into(),
            )
        })?;
    let id = work
        .dispatch(WorkActor::MasterPm, first.work_package())
        .await?;
    let _worker = ActiveFleetAgents::new(work.fleet(), vec![id]);
    let (agent, read) = work.collect(WorkActor::MasterPm, id).await?;
    Ok(UltraWorkResult {
        revision: plan.revision,
        explorations: vec![ExplorationEvidence {
            hypothesis: first.hypothesis,
            falsification: first.falsification,
            agent,
            receipt: read.receipt,
            output: read.output,
        }],
        reviewer: None,
        decision: None,
    })
}
