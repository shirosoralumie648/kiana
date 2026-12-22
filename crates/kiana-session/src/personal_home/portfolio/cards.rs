//! A card is an immutable server-side proposal. Its public representation
//! contains no directory, confirmation capability or project binding. Clients
//! may return a token but cannot supply replacement project or policy fields.
use super::*;

const STALE: &str = "项目、工单或前置条件已改变，请重新核对。";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchCard {
    project: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) suggestion: Option<String>,
    objective: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery: Option<plan::Delivery>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parallel: Vec<plan::Peer>,
    checks: Vec<String>,
    coverage: Vec<coverage::Row>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parallel_coverage: Vec<Vec<coverage::Row>>,
    after: Vec<String>,
    sources: Vec<String>,
    linked: bool,
    charter: Option<charter::Charter>,
    ticket: Option<String>,
    parent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    assignment: Option<TeamAssignment>,
    #[serde(skip)]
    pin: String,
    #[serde(skip)]
    pub(crate) draft: Option<String>,
}

/// Only the host can turn the exact reviewed ID/key into a child process.
/// A card with dependencies queues only. A second review must authorize it.
pub struct ConfirmedDispatch {
    pub id: String,
    pub review_key: Option<String>,
    pub parallel_ids: Vec<String>,
}

impl DispatchCard {
    pub fn project(&self) -> &str {
        &self.project
    }

    pub fn linked(&self) -> bool {
        self.linked
    }

    pub fn is_existing(&self) -> bool {
        self.ticket.is_some()
    }

    pub fn waits_for_review(&self) -> bool {
        self.ticket.is_none() && (!self.after.is_empty() || !self.parallel.is_empty())
    }

    pub fn sources(&self) -> &[String] {
        &self.sources
    }

    fn seal(&mut self, state: &Portfolio) -> Result<()> {
        self.charter = state.charters.get(&self.project).cloned();
        self.coverage = coverage::preview(
            &self.objective,
            &self.checks,
            self.charter.as_ref(),
            self.delivery.as_ref(),
        );
        self.parallel_coverage = self
            .parallel
            .iter()
            .map(|p| {
                coverage::preview(
                    &p.objective,
                    &p.checks,
                    state.charters.get(&p.project),
                    Some(&p.delivery),
                )
            })
            .collect();
        self.linked = state.projects.contains_key(&self.project);
        let mut pins = Vec::new();
        let mut sources = BTreeSet::new();
        for id in self
            .after
            .iter()
            .chain(self.ticket.iter())
            .chain(self.parent.iter())
        {
            let t = state.tickets.iter().find(|t| t.id == *id).ok_or(STALE)?;
            if t.outdated || state.projects.get(&t.project) != Some(&t.binding) {
                return Err(STALE.into());
            }
            if t.project != self.project {
                sources.insert(t.project.clone());
            }
            pins.push(dependencies::review_key(state, t));
        }
        self.sources = sources.into_iter().collect();
        let peers = self
            .parallel
            .iter()
            .map(|peer| {
                (
                    peer,
                    state.projects.get(&peer.project),
                    state.charters.get(&peer.project),
                )
            })
            .collect::<Vec<_>>();
        let bytes = private_json(&(
            &self.delivery,
            peers,
            &state.profile,
            state.projects.get(&self.project),
            &self.charter,
            pins,
        ))
        .map_err(error)?;
        self.pin = sha256_hex(&bytes);
        Ok(())
    }

    pub(crate) fn proposal(
        root: &Path,
        request: &plan::Proposal,
        key: &str,
        view: &DeskView,
    ) -> Result<Self> {
        check_proposal(root, &request.project, &request.after, view)?;
        let state = projection::snapshot(root)?;
        let mut card = Self {
            suggestion: None,
            coverage: Vec::new(),
            parallel_coverage: vec![],
            project: request.project.clone(),
            objective: request.objective.clone(),
            delivery: Some(request.delivery.clone()),
            parallel: request.parallel.clone(),
            checks: request.acceptance_criteria.clone(),
            after: request.after.clone(),
            draft: Some(key.into()),
            ticket: None,
            parent: None,
            assignment: None,
            linked: false,
            charter: None,
            sources: Vec::new(),
            pin: String::new(),
        };
        card.seal(&state)?;
        Ok(card)
    }

    pub(crate) fn existing(root: &Path, id: &str, instructions: Option<&str>) -> Result<Self> {
        let state = projection::snapshot(root)?;
        Self::existing_in(&state, id, instructions)
    }

    pub(super) fn existing_in(
        state: &Portfolio,
        id: &str,
        instructions: Option<&str>,
    ) -> Result<Self> {
        let t = state.tickets.iter().find(|t| t.id == id).ok_or(STALE)?;
        let mut card = Self {
            suggestion: None,
            coverage: Vec::new(),
            parallel_coverage: vec![],
            project: t.project.clone(),
            objective: t.objective.clone(),
            delivery: t.delivery.clone(),
            parallel: Vec::new(),
            checks: t.acceptance_criteria.clone(),
            after: t.after.clone(),
            draft: None,
            ticket: None,
            parent: None,
            assignment: None,
            linked: false,
            charter: None,
            sources: Vec::new(),
            pin: String::new(),
        };
        if let Some(note) = instructions {
            if !matches!(
                t.state,
                State::Accepted | State::NeedsReview | State::Failed
            ) || !valid_text(note, 2048)
            {
                return Err("请为已交付、待核对或失败的工单填写要求。".into());
            }
            if t.assignment.is_some() {
                return Err("团队成员的工具权限由原分工限定，请在团队任务中重新分派。".into());
            }
            card.parent = Some(id.to_owned());
            card.objective = format!("{}\n\n追加要求：{}", t.objective, note.trim());
            validate_brief(&card.objective, &card.checks)?;
            dispatch_target(state, &t.project, &t.after, None)?;
        } else {
            if t.state != State::Queued || !dependencies::waiting_for(state, t).is_empty() {
                return Err("请选择前置已通过、尚未接单的工单。".into());
            }
            card.assignment = t.assignment.clone();
            card.ticket = Some(id.to_owned());
        }
        card.seal(state)?;
        Ok(card)
    }

    /// Derive the expected key while the new row is still under the same
    /// writer lock. A second read in review_batch cannot silently adopt edits.
    pub(crate) fn confirm(
        mut self,
        root: &Path,
        view: Option<&DeskView>,
        launch: bool,
    ) -> Result<ConfirmedDispatch> {
        update(root, |state| {
            let previous = std::mem::take(&mut self.pin);
            self.seal(state)?;
            if !self.linked || previous != self.pin || self.draft.is_some() != view.is_some() {
                return Err(STALE.into());
            }
            let wait = self.waits_for_review();
            if !self.parallel.is_empty() {
                plan::validate_group(state, &self.project, &self.parallel, view.ok_or(STALE)?)?;
            }
            let id = match self.ticket {
                Some(id) => id,
                None => {
                    let prior: BTreeSet<_> = state.tickets.iter().map(|t| t.id.clone()).collect();
                    let id = queue::enqueue_locked(
                        state,
                        Request {
                            device: None,
                            alias: &self.project,
                            objective: &self.objective,
                            delivery: self.delivery,
                            checks: self.checks,
                            incoming: None,
                            after: self.after,
                            view,
                            team: None,
                        },
                    )?;
                    if let Some(parent) = self.parent {
                        if prior.contains(&id) {
                            return Err("已有同样的委托，请查看原工单。".into());
                        }
                        state.activity.entry(id.clone()).or_default().parent = Some(parent);
                    }
                    id
                }
            };
            let t = state.tickets.iter().find(|t| t.id == id).ok_or(STALE)?;
            if t.state != State::Queued || t.outdated {
                return Err("已有同样的委托正在执行。".into());
            }
            let review_key = (!wait).then(|| dependencies::review_key(state, t));
            if !wait && launch {
                state
                    .activity
                    .entry(id.clone())
                    .or_default()
                    .confirm_requested = true;
            }
            let mut parallel_ids = Vec::new();
            // The group and every binding were checked in this same writer
            // transaction. A failure discards the complete uncommitted state.
            for peer in self.parallel {
                let peer_id = queue::enqueue_locked(
                    state,
                    Request {
                        alias: &peer.project,
                        objective: &peer.objective,
                        checks: peer.checks,
                        delivery: Some(peer.delivery),
                        incoming: None,
                        after: Vec::new(),
                        view: None,
                        team: None,
                        device: None,
                    },
                )?;
                if !state
                    .tickets
                    .iter()
                    .any(|t| t.id == peer_id && t.state == State::Queued && !t.outdated)
                {
                    return Err("同行任务已有执行中的工单，整组未提交。".into());
                }
                parallel_ids.push(peer_id);
            }
            Ok(ConfirmedDispatch {
                id,
                review_key,
                parallel_ids,
            })
        })
    }
}

/// An unknown, well-formed alias may be shown as a registration hint but
/// cannot become executable by registering it behind an open review.
pub(crate) fn check_proposal(
    root: &Path,
    alias: &str,
    after: &[String],
    view: &DeskView,
) -> Result<()> {
    let state = projection::snapshot(root)?;
    if !valid_alias(alias) {
        return Err("请提供有效的项目别名。".into());
    }
    if state.projects.contains_key(alias) || !after.is_empty() {
        dispatch_target(&state, alias, after, Some(view)).map(|_| ())
    } else {
        projection::check_dispatch(&state, view, alias)
    }
}

#[cfg(test)]
mod tests;
