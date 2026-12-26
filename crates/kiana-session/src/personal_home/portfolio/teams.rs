//! A team may reserve a handoff identity before dispatch. The ledger still
//! owns the acceptance decision. Never import the optional project answer.
use super::*;
use crate::acceptance::AcceptanceStatus;

pub(super) const VERSION: u32 = 6;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct TeamAssignment {
    pub run: String,
    pub step: String,
    pub attempt: u32,
    pub member: String,
    pub tools: Vec<String>,
}

impl TeamAssignment {
    pub(super) fn valid(&self) -> bool {
        valid_alias(&self.run)
            && valid_alias(&self.step)
            && (1..=5).contains(&self.attempt)
            && valid_text(&self.member, 96)
            && !self.tools.is_empty()
            && crate::personal_home::team::valid_tools(&self.tools)
    }
}

fn pin(state: &Portfolio, alias: &str) -> Result<String> {
    let target = state
        .projects
        .get(alias)
        .ok_or_else(|| format!("项目 {alias} 未登记或已解除关联。"))?;
    let data = (&state.profile, alias, target, state.charters.get(alias));
    Ok(sha256_hex(&private_json(&data).map_err(error)?))
}

pub(crate) fn team_pin(root: &Path, alias: &str) -> Result<String> {
    pin(&projection::snapshot(root)?, alias)
}

pub(crate) struct AssignedTicket<'a> {
    pub id: &'a str,
    pub pin: &'a str,
    pub assignment: TeamAssignment,
}

impl AssignedTicket<'_> {
    pub(super) fn check(&self, state: &Portfolio, alias: &str) -> Result<()> {
        if !self.assignment.valid() || pin(state, alias)? != self.pin {
            return Err("成员、项目绑定或约定已变更，请核对后重新发起任务。".into());
        }
        Ok(())
    }
}

pub(crate) fn enqueue_team(
    root: &Path,
    alias: &str,
    objective: &str,
    checks: Vec<String>,
    after: Vec<String>,
    job: AssignedTicket<'_>,
) -> Result<String> {
    queue_request(
        root,
        Request {
            delivery: None,
            device: None,
            alias,
            objective,
            checks,
            after,
            incoming: Some(job.id),
            view: None,
            team: Some(job),
            origin: Vec::new(),
        },
    )
}

#[derive(Debug)]
pub(crate) enum ProjectState {
    Reserved,
    Pending(&'static str),
    Accepted { proof: String, tokens: u64 },
}

fn passed(ticket: &Ticket) -> Option<(&Receipt, &Progress)> {
    let r = ticket.receipt.as_ref()?;
    let p = r.progress.as_ref()?;
    (ticket.state == State::Accepted
        && !ticket.outdated
        && r.lifecycle == "accepted"
        && !p.escalated
        && r.run_id.is_some()
        && p.checks == Some(AcceptanceStatus::Passed))
    .then_some((r, p))
}

/// Automatic triggers cannot recursively activate one another. Only receipts
/// external to this engine, received after enrollment, can open a new run.
pub(crate) fn trigger_events(root: &Path, alias: &str) -> Result<Vec<String>> {
    let state = projection::snapshot(root)?;
    pin(&state, alias)?;
    Ok(state
        .tickets
        .iter()
        .filter(|t| t.project == alias && t.assignment.is_none() && passed(t).is_some())
        .map(|t| t.id.clone())
        .collect())
}

pub(crate) fn poll_team(
    root: &Path,
    alias: &str,
    job: &AssignedTicket<'_>,
    matches_objective: impl FnOnce(&str) -> Result<bool>,
    checks: &[String],
    after: &[String],
) -> Result<ProjectState> {
    let state = projection::snapshot(root)?;
    job.check(&state, alias)?;
    let Some(t) = state.tickets.iter().find(|t| t.id == job.id) else {
        if state
            .consumed_offers
            .as_ref()
            .is_some_and(|used| used.contains(job.id))
        {
            return Err("原派工历史已轮转，无法自动核对验收。".into());
        }
        return Ok(ProjectState::Reserved);
    };
    if t.assignment.as_ref() != Some(&job.assignment)
        || t.project != alias
        || !matches_objective(&t.objective)?
        || t.acceptance_criteria != checks
        || t.after != after
        || t.outdated
    {
        return Err("派工标识或上游版本已变更，原交付不能用于当前流程。".into());
    }
    match t.state {
        State::Queued => Ok(ProjectState::Pending("待项目接单")),
        State::Running => Ok(ProjectState::Pending("项目正在执行")),
        State::NeedsReview
            if t.receipt.as_ref().is_some_and(|r| {
                r.run_id.is_none() && r.progress.as_ref().is_some_and(|p| p.escalated)
            }) =>
        {
            Ok(ProjectState::Pending("待答复项目经理"))
        }
        State::Accepted => {
            let Some((r, p)) = passed(t) else {
                return Err("项目缺少独立验收记录。".into());
            };
            let mut proof = format!(
                "项目 {alias} · Work {} · {} · {} 项验收通过\n派工 {}\n版本 {}",
                r.work_id,
                r.run_id.as_deref().unwrap_or_default(),
                t.acceptance_criteria.len(),
                t.id,
                p.workspace_revision.as_deref().unwrap_or("无精确版本")
            );
            // Match the portfolio's evidence projection. Omit user-supplied
            // paths, commands, exact-match values, tool output and the reply.
            for (i, row) in p.check_results.iter().enumerate() {
                proof.push('\n');
                proof.push_str(&row.summary(i + 1));
            }
            let tokens = p
                .worker_tokens
                .unwrap_or(0)
                .saturating_add(p.lead_tokens.unwrap_or(0));
            Ok(ProjectState::Accepted { proof, tokens })
        }
        State::AcceptedManual => Err("该派工由人工验收通过，不作为自动验收证明。".into()),
        State::Reworked => Err("该派工已退回返工，请核对返工单。".into()),
        State::Cancelled => Err("该派工已在项目中取消。".into()),
        State::NeedsReview => Err("项目未通过验收，请核对原 Work，勿自动重复执行。".into()),
        State::Failed => Err("项目派工失败，请核对记录后再决定是否重试。".into()),
    }
}

/// Cancel only queued tickets belonging to the supplied run. A claimed
/// checkout stays under the authority of its own project PM.
pub(crate) fn cancel_team(
    root: &Path,
    run: &str,
    ids: &[String],
    rework: bool,
) -> Result<Vec<String>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    update(root, |state| {
        let mut running = vec![];
        for t in &mut state.tickets {
            if !ids.contains(&t.id) || t.assignment.as_ref().is_none_or(|a| a.run != run) {
                continue;
            }
            if t.state == State::Queued {
                t.state = State::Cancelled;
                t.updated_at_ms = timestamp();
            } else if t.state == State::Running {
                running.push(t.id.clone());
            }
        }
        if rework && !running.is_empty() {
            return Err("下游项目仍在执行，请先到项目中处理。".into());
        }
        Ok(running)
    })
}
