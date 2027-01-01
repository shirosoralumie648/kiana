//! A card is an immutable server-side proposal. Its public representation
//! contains no directory, confirmation capability or project binding. Clients
//! may return a token but cannot supply replacement project or policy fields.
use super::*;
mod budget;
mod editing;

const STALE: &str = "项目、工单或前置条件已改变，请重新核对。";

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct CardEditError(String);

impl From<String> for CardEditError {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for CardEditError {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchCard {
    project: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) suggestion: Option<String>,
    objective: String,
    objective_item: opinions::Item,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    origin: Vec<Quote>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery: Option<plan::Delivery>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parallel: Vec<plan::Peer>,
    checks: Vec<String>,
    check_items: Vec<opinions::Item>,
    opinions: Vec<opinions::Opinion>,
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
    #[serde(skip)]
    follow_up: Option<Quote>,
    #[serde(skip)]
    base_origin: Vec<Quote>,
    #[serde(skip)]
    running: bool,
    #[serde(skip)]
    queued_opinions: Vec<opinions::Opinion>,
}

/// Only the host can turn the exact reviewed ID/key into a child process.
/// A card with dependencies queues only. A second review must authorize it.
pub struct ConfirmedDispatch {
    pub id: String,
    pub review_key: Option<String>,
    pub parallel_ids: Vec<String>,
    /// 对 Running 工单追加要求时，追加后的 `origin` 长度（回执据此等 ack）；新派工为 `None`。
    pub follow_up_origin_len: Option<usize>,
    /// 这条追加要求与工单里已有的一模一样，没有新增 quote。
    pub follow_up_duplicate: bool,
}

/// Identity belongs to the immutable desk draft. Rebuild the card and its
/// project binding on every review, keeping edits local to each review.
pub(crate) struct ProposalItems {
    objective: opinions::Item,
    checks: Vec<opinions::Item>,
}

impl ProposalItems {
    pub(crate) fn new(request: &plan::Proposal) -> Self {
        Self {
            objective: opinions::Item {
                id: uuid::Uuid::new_v4().to_string(),
                text: request.objective.clone(),
            },
            checks: opinions::items(&request.acceptance_criteria),
        }
    }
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

    /// Ultra candidates do not run under the receiving Work's contract.
    /// Check the complete host data, never a truncated list of coverage rows.
    pub fn allows_comparison(&self) -> bool {
        use crate::work_d0::control::manual_acceptance::is_manual_review_criterion;
        self.draft.is_some()
            && !self.origin.is_empty()
            && self
                .origin
                .iter()
                .all(|quote| quote.valid() && quote.excerpt.is_none())
            && self.delivery.as_ref().is_some_and(|delivery| {
                delivery.valid()
                    && delivery.sources_match(&self.origin, plan::SCOPE_VERSION)
                    && delivery.frozen().is_empty()
            })
            && self.charter.as_ref().is_none_or(|c| c.must_not.is_empty())
            && self.opinions.is_empty()
            && !self.checks.is_empty()
            && !self
                .checks
                .iter()
                .any(|check| is_manual_review_criterion(check))
    }

    pub fn sources(&self) -> &[String] {
        &self.sources
    }

    fn seal(&mut self, state: &Portfolio) -> Result<()> {
        self.charter = state.charters.get(&self.project).cloned();
        self.coverage = coverage::preview(
            &self.objective,
            &self.origin,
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
                    &self.origin,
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
            &self.origin,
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

    #[cfg(test)]
    pub(crate) fn proposal(
        root: &Path,
        request: &plan::Proposal,
        key: &str,
        view: &DeskView,
    ) -> Result<Self> {
        Self::review_proposal(root, request, key, view, &ProposalItems::new(request))
    }

    pub(crate) fn review_proposal(
        root: &Path,
        request: &plan::Proposal,
        key: &str,
        view: &DeskView,
        items: &ProposalItems,
    ) -> Result<Self> {
        if !opinions::valid(
            Some(&items.objective),
            &request.objective,
            &items.checks,
            &[],
            &request.acceptance_criteria,
        ) {
            return Err(STALE.into());
        }
        check_proposal(root, &request.project, &request.after, view)?;
        let state = projection::snapshot(root)?;
        let mut card = Self {
            suggestion: None,
            coverage: Vec::new(),
            parallel_coverage: vec![],
            project: request.project.clone(),
            objective: request.objective.clone(),
            objective_item: items.objective.clone(),
            origin: request.origin.clone(),
            delivery: Some(request.delivery.clone()),
            parallel: request.parallel.clone(),
            checks: request.acceptance_criteria.clone(),
            check_items: items.checks.clone(),
            opinions: Vec::new(),
            after: request.after.clone(),
            draft: Some(key.into()),
            ticket: None,
            parent: None,
            assignment: None,
            linked: false,
            charter: None,
            sources: Vec::new(),
            pin: String::new(),
            follow_up: None,
            base_origin: Vec::new(),
            running: false,
            queued_opinions: Vec::new(),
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
            objective_item: opinions::Item {
                id: uuid::Uuid::new_v4().to_string(),
                text: t.objective.clone(),
            },
            origin: t.origin.clone(),
            delivery: t.delivery.clone(),
            parallel: Vec::new(),
            checks: t.acceptance_criteria.clone(),
            check_items: opinions::items(&t.acceptance_criteria),
            opinions: Vec::new(),
            after: t.after.clone(),
            draft: None,
            ticket: None,
            parent: None,
            assignment: None,
            linked: false,
            charter: None,
            sources: Vec::new(),
            pin: String::new(),
            follow_up: None,
            base_origin: t.origin.clone(),
            running: t.state == State::Running,
            queued_opinions: if t.state == State::Queued {
                t.opinions.clone()
            } else {
                Vec::new()
            },
        };
        if let Some(note) = instructions {
            if t.state == State::Cancelled || !valid_text(note, 2048) {
                return Err("请为未取消的工单填写追加要求。".into());
            }
            if t.assignment.is_some() {
                return Err("团队成员的工具权限由原分工限定，请在团队任务中重新分派。".into());
            }
            let task = task_text(&t.objective, &t.acceptance_criteria);
            let quote = origin::capture(timestamp(), "follow-up", note, &task)
                .ok_or("请填写有效的追加要求。")?;
            if let Some(delivery) = &mut card.delivery {
                delivery.add_exclusions(&quote)?;
                if t.state == State::Running && t.delivery.as_ref() != Some(delivery) {
                    return Err("开工后不能追加禁止事项，请核对当前执行并重新派工。".into());
                }
            }
            match t.state {
                State::Accepted | State::NeedsReview | State::Failed => {
                    card.parent = Some(id.to_owned());
                    card.objective = format!("{}\n\n追加要求：{}", t.objective, quote.text);
                    validate_brief(&card.objective, &card.checks)?;
                    card.origin.push(quote);
                }
                State::Queued | State::Running => {
                    card.ticket = Some(id.to_owned());
                    card.origin.push(quote.clone());
                    card.follow_up = Some(quote);
                }
                _ => return Err("此工单不能在这里追加要求。".into()),
            }
            dispatch_target(state, &t.project, &t.after, None)?;
        } else {
            if t.state != State::Queued || !dependencies::waiting_for(state, t).is_empty() {
                return Err("请选择前置已通过、尚未接单的工单。".into());
            }
            card.assignment = t.assignment.clone();
            card.ticket = Some(id.to_owned());
        }
        card.objective_item.text = card.objective.clone();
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
            let wait_parallel = self.waits_for_review();
            let reviewed_route = (launch && !wait_parallel).then(|| self.auto_project());
            if !self.parallel.is_empty() {
                plan::validate_group(state, &self.project, &self.parallel, view.ok_or(STALE)?)?;
            }
            let follow_up = self.follow_up.clone();
            let track_items = self.draft.is_some();
            let id = match self.ticket.clone() {
                Some(id) => {
                    let index = state.tickets.iter().position(|t| t.id == id).ok_or(STALE)?;
                    if state.tickets[index].origin != self.base_origin {
                        return Err(STALE.into());
                    }
                    if let Some(quote) = follow_up {
                        if let FollowUp::Running {
                            origin_len,
                            duplicate,
                        } = apply_follow_up(state, index, quote)?
                        {
                            return Ok(ConfirmedDispatch {
                                id,
                                review_key: None,
                                parallel_ids: Vec::new(),
                                follow_up_origin_len: Some(origin_len),
                                follow_up_duplicate: duplicate,
                            });
                        }
                    } else if state.tickets[index].state != State::Queued {
                        return Err("已有同样的委托正在执行。".into());
                    }
                    id
                }
                None => {
                    let prior: BTreeSet<_> = state.tickets.iter().map(|t| t.id.clone()).collect();
                    let origin = self.origin.clone();
                    let device = parent_device(state, self.parent.as_deref());
                    let id = queue::enqueue_locked(
                        state,
                        Request {
                            device,
                            alias: &self.project,
                            objective: &self.objective,
                            delivery: self.delivery,
                            checks: self.checks,
                            incoming: None,
                            after: self.after,
                            view,
                            team: None,
                            origin: origin.clone(),
                        },
                    )?;
                    if track_items {
                        editing::persist(
                            state,
                            &prior,
                            &id,
                            &self.objective,
                            self.objective_item,
                            self.check_items,
                            self.opinions,
                        )?;
                    }
                    if let Some(parent) = self.parent {
                        link_rework(state, &prior, &id, parent)?;
                    }
                    id
                }
            };
            let t = state.tickets.iter().find(|t| t.id == id).ok_or(STALE)?;
            if t.state != State::Queued || t.outdated {
                return Err("已有同样的委托正在执行。".into());
            }
            let wait = wait_parallel || !dependencies::waiting_for(state, t).is_empty();
            // Merging an equivalent queued brief may add earlier quotes or opinions.
            // Never launch a different automatic route under the reviewed limits.
            if !wait && reviewed_route.is_some_and(|route| route != budget::auto_project(t)) {
                return Err(STALE.into());
            }
            let review_key = (!wait).then(|| dependencies::review_key(state, t));
            if !wait && launch {
                state
                    .activity
                    .entry(id.clone())
                    .or_default()
                    .confirm_requested = true;
            }
            let parallel_ids = enqueue_peers(state, self.parallel, &self.origin)?;
            Ok(ConfirmedDispatch {
                id,
                review_key,
                parallel_ids,
                follow_up_origin_len: None,
                follow_up_duplicate: false,
            })
        })
    }
}

// The group and bindings were checked in the same writer transaction. Any
// failure discards the complete uncommitted state.
fn enqueue_peers(
    state: &mut Portfolio,
    peers: Vec<plan::Peer>,
    origin: &[Quote],
) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for peer in peers {
        let id = queue::enqueue_locked(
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
                origin: origin.to_vec(),
            },
        )?;
        if !state
            .tickets
            .iter()
            .any(|t| t.id == id && t.state == State::Queued && !t.outdated)
        {
            return Err("同行任务已有执行中的工单，整组未提交。".into());
        }
        ids.push(id);
    }
    Ok(ids)
}

fn link_rework(
    state: &mut Portfolio,
    prior: &BTreeSet<String>,
    id: &str,
    parent: String,
) -> Result<()> {
    if !state.tickets.iter().any(|ticket| ticket.id == parent) {
        return Err("工单清单已满，无法保留原工单。".into());
    }
    if prior.contains(id) {
        return Err("已有同样的委托，请查看原工单。".into());
    }
    state.activity.entry(id.to_owned()).or_default().parent = Some(parent);
    Ok(())
}

fn parent_device(state: &Portfolio, parent: Option<&str>) -> Option<DeviceScope> {
    parent.and_then(|id| state.tickets.iter().find(|ticket| ticket.id == id)?.device)
}

enum FollowUp {
    Appended,
    Running { origin_len: usize, duplicate: bool },
}

/// 跨时间戳的同一句追加要求算重复：比 source 和（capture 已 trim/脱敏的）text，不比 at_ms。
fn same_follow_up(a: &Quote, b: &Quote) -> bool {
    a.source == b.source && a.text == b.text
}

fn has_follow_up(origin: &[Quote], quote: &Quote) -> bool {
    origin
        .iter()
        .any(|existing| same_follow_up(existing, quote))
}

fn apply_follow_up(state: &mut Portfolio, index: usize, quote: Quote) -> Result<FollowUp> {
    match state.tickets[index].state {
        State::Cancelled => Err("已取消的工单不能追加要求，请重新派工。".into()),
        State::Running => {
            let duplicate = has_follow_up(&state.tickets[index].origin, &quote);
            {
                let ticket = &mut state.tickets[index];
                if !duplicate {
                    ticket.origin.push(quote);
                    ticket.updated_at_ms = timestamp();
                }
            }
            state.version = state.version.max(origin::VERSION);
            Ok(FollowUp::Running {
                origin_len: state.tickets[index].origin.len(),
                duplicate,
            })
        }
        State::AcceptedManual | State::Reworked => {
            Err("已人工验收或退回返工的工单不能在这里追加要求。".into())
        }
        State::Accepted | State::NeedsReview | State::Failed => {
            Err("工单已结束，请重新核对返工卡。".into())
        }
        State::Queued => {
            {
                let ticket = &mut state.tickets[index];
                if !has_follow_up(&ticket.origin, &quote) {
                    if let Some(delivery) = &mut ticket.delivery {
                        delivery.add_exclusions(&quote)?;
                    }
                    ticket.origin.push(quote);
                    ticket.updated_at_ms = timestamp();
                }
            }
            state.version = state.version.max(origin::VERSION);
            Ok(FollowUp::Appended)
        }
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
