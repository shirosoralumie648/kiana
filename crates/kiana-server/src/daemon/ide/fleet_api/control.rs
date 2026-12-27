//! Fleet execution controls and agent tree projections for IDE clients.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use hyper::{Method, StatusCode};
use kiana_ai::utils::estimate::estimate_text_tokens;
use kiana_session::fleet::{
    AgentId, AgentPatch, AgentTree, CancelPolicy, Fleet, MessageAnchor, MessageKind, PatchOutcome,
    SpawnRequest, TaskSpec,
};
use kiana_session::projections::{BackgroundKnowledge, BackgroundProjection};
use kiana_session::role_charter::RoleCharter;
use kiana_session::subagent::IsolationMode;
use kiana_session::work_engine::{FleetTaskMutation, WorkEngine};
use kiana_session::work_pm_v2::{WorkActor, WorkPackage};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::event_feed::EventChannel;

use super::SpaceFeed;

use super::catalog::{Catalog, CharterView};
use super::{FleetAction, IdeError, State, engine_error, work_governance::work_error};
use crate::daemon::transport::ide::parse;

#[derive(Default)]
pub(super) struct Control {
    requested: RefCell<BTreeMap<AgentId, Requested>>,
    pending: RefCell<BTreeMap<AgentId, (AgentId, String)>>,
    published: RefCell<PublishedTree>,
    restored: BTreeSet<AgentId>,
    background: RefCell<BackgroundObserver>,
}

/// 记住最近一次成功确认后台状态的时间；断线或读取失败时保留，供投影显示。
#[derive(Default)]
struct BackgroundObserver {
    last_confirmed_at_ms: Option<u64>,
}

impl BackgroundObserver {
    fn record(&mut self, projection: &BackgroundProjection) {
        if projection.knowledge == BackgroundKnowledge::Known {
            self.last_confirmed_at_ms = projection.last_confirmed_at_ms;
        }
    }
}

#[derive(Default)]
struct PublishedTree {
    state: Option<Value>,
    elapsed_seconds: Vec<u64>,
}

struct Requested {
    thinking: String,
    charter_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spawn {
    parent_id: Option<String>,
    role: String,
    task: String,
    #[serde(default)]
    overrides: Patch,
    isolation: Option<IsolationMode>,
    charter: Option<RoleCharter>,
    charter_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SpawnBatch {
    Batch { requests: Vec<Spawn> },
    One(Box<Spawn>),
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    model: Option<String>,
    thinking: Option<String>,
    max_budget_usd: Option<f64>,
    write_scope: Option<Vec<String>>,
    #[serde(default)]
    additional_constraints: Vec<String>,
}

impl From<Patch> for AgentPatch {
    fn from(value: Patch) -> Self {
        Self {
            model: value.model,
            thinking: value.thinking,
            max_budget_usd: value.max_budget_usd,
            write_scope: value.write_scope,
            additional_constraints: value.additional_constraints,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Send {
    #[serde(alias = "to")]
    agent_id: String,
    kind: Option<MessageKind>,
    text: String,
    #[serde(default)]
    anchors: Vec<MessageAnchor>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchRequest {
    agent_id: String,
    patch: Option<Patch>,
    approval_id: Option<String>,
    approved: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    agent_id: String,
    request: Spawn,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentRequest {
    agent_id: String,
    policy: Option<CancelPolicy>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TaskAction {
    #[default]
    Create,
    Update,
    Claim,
    Complete,
    Note,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    #[serde(default)]
    action: TaskAction,
    id: String,
    description: Option<String>,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    write_scope: Vec<String>,
    agent_id: Option<String>,
    note: Option<String>,
}

impl Control {
    pub(super) fn new(fleet: &Fleet) -> Self {
        let mut restored = BTreeSet::new();
        let mut branches = fleet.list();
        while let Some(branch) = branches.pop() {
            restored.insert(branch.agent.agent_id);
            branches.extend(branch.children);
        }
        Self {
            restored,
            ..Self::default()
        }
    }

    pub(super) fn observe_work_charter(
        &self,
        catalog: &Catalog,
        agent: AgentId,
        charter: RoleCharter,
        feed: &SpaceFeed,
    ) {
        if self.requested.borrow().contains_key(&agent) {
            return;
        }
        let thinking = charter
            .overrides
            .thinking
            .clone()
            .or_else(|| catalog.definition(&charter.base_template).ok()?.thinking)
            .unwrap_or_else(|| catalog.authority().thinking.clone());
        let value = kiana_json::stringify_native(&json!(charter));
        let estimated_tokens = estimate_text_tokens(&value);
        self.remember(
            catalog,
            feed,
            agent,
            Requested {
                thinking,
                charter_id: Some(charter.charter_id.clone()),
            },
            Some(CharterView {
                charter,
                estimated_tokens,
            }),
        );
    }

    pub(super) fn tree(&self, fleet: &Fleet) -> Value {
        let metadata = self.requested.borrow();
        let tree = fleet
            .list()
            .into_iter()
            .map(|branch| tree_wire(branch, &metadata))
            .collect::<Vec<_>>();
        json!({"tree": tree})
    }

    pub(super) fn project(&self, fleet: &Fleet, feed: &SpaceFeed) {
        let current = self.tree(fleet);
        let mut state = current.clone();
        let mut elapsed_seconds = Vec::new();
        take_elapsed(&mut state["tree"], &mut elapsed_seconds);
        let mut published = self.published.borrow_mut();
        let channel = if published.state.as_ref() != Some(&state) {
            published.state = Some(state);
            EventChannel::Durable
        } else if published.elapsed_seconds != elapsed_seconds {
            EventChannel::Volatile
        } else {
            return;
        };
        published.elapsed_seconds = elapsed_seconds;
        feed.publish(channel, "fleet.tree_updated", current);
    }

    pub(super) async fn mutate(
        &self,
        state: &State,
        action: FleetAction,
        body: &[u8],
    ) -> Result<Value, IdeError> {
        let result = match action {
            FleetAction::Spawn => self.spawn(state, parse(body)?).await?,
            FleetAction::Send => send(&state.engine, parse(body)?)?,
            FleetAction::Patch => self.patch(&state.engine, parse(body)?)?,
            FleetAction::Handoff => self.handoff(state, parse(body)?).await?,
            FleetAction::Pause | FleetAction::Resume | FleetAction::Cancel => {
                transition(&state.engine, action, parse(body)?).await?
            }
        };
        state.project_fleet();
        self.refresh_background(state).await;
        Ok(result)
    }

    /// 观测当前后台工作并记住最近一次成功确认时间；断线时保留旧时间，不当作 0 个。
    async fn refresh_background(&self, state: &State) {
        let now = kiana_session::approval_broker::now_ms();
        let last_confirmed_at_ms = self.background.borrow().last_confirmed_at_ms;
        let projection = state
            .engine
            .background_projection(
                Some(state.feed.space_id.as_str()),
                now,
                last_confirmed_at_ms,
            )
            .await;
        self.background.borrow_mut().record(&projection);
    }

    async fn spawn(&self, state: &State, body: SpawnBatch) -> Result<Value, IdeError> {
        let plans = match body {
            SpawnBatch::Batch { requests } => requests,
            SpawnBatch::One(request) => vec![*request],
        };
        let mut requests = Vec::with_capacity(plans.len());
        let mut metadata = Vec::with_capacity(plans.len());
        for plan in plans {
            let (request, info, charter) = prepare(&state.catalog, plan, Some(&state.engine))?;
            if request.parent_id.is_some_and(|parent| {
                self.restored.contains(&parent)
                    || state.workflows.project_for_agent(parent).is_some()
            }) {
                return Err(IdeError::new(
                    StatusCode::FORBIDDEN,
                    "E_WORK_BUDGET",
                    "A Work worker must delegate through its governed plan and budget",
                ));
            }
            requests.push(request);
            metadata.push((info, charter));
        }
        let ids = state
            .engine
            .fleet_spawn_many(requests)
            .await
            .map_err(engine_error)?;
        for (&id, (info, charter)) in ids.iter().zip(metadata) {
            self.remember(&state.catalog, &state.feed, id, info, charter);
        }
        let agent_ids: Vec<_> = ids.into_iter().map(|id| id.to_string()).collect();
        Ok(json!({"agent_id": agent_ids.first(), "agent_ids": agent_ids}))
    }

    async fn handoff(&self, state: &State, body: Handoff) -> Result<Value, IdeError> {
        let id = agent_id(&body.agent_id)?;
        state
            .engine
            .check_fleet_target(&state.fleet, id)
            .map_err(engine_error)?;
        let (request, info, charter) = prepare(&state.catalog, body.request, None)?;
        let successor = if let Some(project) = state.workflows.project_for_agent(id) {
            project
                .handoff(WorkActor::MasterPm, id, handoff_package(request)?)
                .await
                .map_err(work_error)?
        } else if self.restored.contains(&id) {
            return Err(IdeError::new(
                StatusCode::CONFLICT,
                "E_FLEET_RESTORED",
                "The restored worker has no live delegation budget. Resume the original worker.",
            ));
        } else {
            let successor = state
                .engine
                .fleet_handoff(id, request)
                .await
                .map_err(engine_error)?;
            self.remember(&state.catalog, &state.feed, successor, info, charter);
            successor
        };
        self.pending.borrow_mut().remove(&id);
        Ok(json!({"agent_id": successor.to_string()}))
    }

    fn remember(
        &self,
        catalog: &Catalog,
        feed: &SpaceFeed,
        id: AgentId,
        info: Requested,
        charter: Option<CharterView>,
    ) {
        self.requested.borrow_mut().insert(id, info);
        if let Some(charter) = charter {
            catalog.issued(charter, feed);
        }
    }

    fn patch(&self, engine: &WorkEngine, body: PatchRequest) -> Result<Value, IdeError> {
        let id = agent_id(&body.agent_id)?;
        match (body.patch, body.approval_id, body.approved) {
            (Some(patch), None, None) => {
                let requested = patch.thinking.clone();
                match engine.fleet_patch(id, patch.into()).map_err(engine_error)? {
                    PatchOutcome::Applied(revision) => {
                        self.update_thinking(id, requested);
                        Ok(json!({"agent_revision": revision}))
                    }
                    PatchOutcome::NeedsApproval(approval) => {
                        let mut pending = self.pending.borrow_mut();
                        pending.remove(&id);
                        if let Some(thinking) = requested {
                            pending.insert(id, (approval, thinking));
                        }
                        Ok(json!({"approval_id": approval.to_string()}))
                    }
                }
            }
            (None, Some(approval), Some(approved)) => {
                let approval = agent_id(&approval)?;
                let revision = engine
                    .fleet_resolve_patch(id, approval, approved)
                    .map_err(engine_error)?;
                let requested = self.pending.borrow_mut().remove(&id);
                if let Some((recorded, thinking)) = requested
                    && recorded == approval
                    && revision.is_some()
                {
                    self.update_thinking(id, Some(thinking));
                }
                Ok(json!({"agent_revision": revision}))
            }
            _ => Err(IdeError::invalid(
                "Supply a patch or a decision for a pending patch",
            )),
        }
    }

    fn update_thinking(&self, id: AgentId, thinking: Option<String>) {
        if let Some(thinking) = thinking {
            let mut requested = self.requested.borrow_mut();
            let entry = requested.entry(id).or_insert_with(|| Requested {
                thinking: String::new(),
                charter_id: None,
            });
            entry.thinking = thinking;
        }
    }

    pub(super) fn tasks(
        &self,
        state: &State,
        method: &Method,
        body: &[u8],
    ) -> Result<Value, IdeError> {
        let tasks = if *method == Method::POST {
            let task: Task = parse(body)?;
            let spec = || {
                Ok::<_, IdeError>(TaskSpec {
                    id: task.id.clone(),
                    description: task
                        .description
                        .ok_or_else(|| IdeError::invalid("A task description is required"))?,
                    depends_on: task.depends_on,
                    write_scope: task.write_scope,
                })
            };
            let agent = || {
                task.agent_id
                    .as_deref()
                    .ok_or_else(|| IdeError::invalid("An agent ID is required"))
                    .and_then(agent_id)
            };
            let mutation = match task.action {
                TaskAction::Create => FleetTaskMutation::Create { spec: spec()? },
                TaskAction::Update => FleetTaskMutation::Update { spec: spec()? },
                TaskAction::Claim => FleetTaskMutation::Claim {
                    id: task.id,
                    agent_id: agent()?,
                },
                TaskAction::Complete => FleetTaskMutation::Complete {
                    id: task.id,
                    agent_id: agent()?,
                    note: task.note.unwrap_or_default(),
                },
                TaskAction::Note => FleetTaskMutation::Note {
                    id: task.id,
                    agent_id: agent()?,
                    note: task.note.unwrap_or_default(),
                },
            };
            state
                .engine
                .fleet_mutate_task(mutation)
                .map_err(engine_error)?
        } else {
            state.engine.fleet_list_tasks().map_err(engine_error)?
        };
        Ok(json!({"tasks": tasks}))
    }
}

fn prepare(
    catalog: &Catalog,
    plan: Spawn,
    engine: Option<&WorkEngine>,
) -> Result<(SpawnRequest, Requested, Option<CharterView>), IdeError> {
    let role = catalog.definition(&plan.role)?;
    let mut request = SpawnRequest::new(plan.role, plan.task);
    request.parent_id = plan.parent_id.as_deref().map(agent_id).transpose()?;
    request.isolation = plan.isolation;
    request.overrides = plan.overrides.into();
    request.charter = match (plan.charter, plan.charter_id) {
        (None, Some(id)) => Some(catalog.saved_charter(&id)?),
        (charter, None) => charter,
        _ => return Err(IdeError::invalid("Supply a charter or a saved charter ID")),
    };
    if let Some(engine) = engine {
        engine
            .prepare_dispatch(&mut request)
            .map_err(engine_error)?;
    }
    let validated = request
        .charter
        .clone()
        .filter(|_| request.parent_id.is_none())
        .map(|charter| catalog.validate(charter, &role))
        .transpose()?;
    let thinking = request
        .overrides
        .thinking
        .clone()
        .or_else(|| request.charter.as_ref()?.overrides.thinking.clone())
        .or(role.thinking)
        .unwrap_or_else(|| catalog.authority().thinking.clone());
    let metadata = Requested {
        thinking,
        charter_id: validated
            .as_ref()
            .map(|view| view.charter.charter_id.clone()),
    };
    Ok((request, metadata, validated))
}

fn handoff_package(request: SpawnRequest) -> Result<WorkPackage, IdeError> {
    let charter = request
        .charter
        .ok_or_else(|| IdeError::invalid("A Work handoff requires a current PM-issued charter"))?;
    let max_budget_usd = request
        .overrides
        .max_budget_usd
        .or(charter.overrides.max_budget_usd)
        .ok_or_else(|| IdeError::invalid("A Work handoff requires a package budget"))?;
    if request.parent_id.is_some()
        || request.overrides.model.is_some()
        || request.overrides.thinking.is_some()
        || request.overrides.write_scope.is_some()
        || !request.overrides.additional_constraints.is_empty()
    {
        return Err(IdeError::invalid(
            "Place Work handoff configuration in the role charter",
        ));
    }
    Ok(WorkPackage {
        charter,
        task: request.task,
        max_budget_usd,
        isolation: request.isolation,
    })
}

fn send(engine: &WorkEngine, request: Send) -> Result<Value, IdeError> {
    let id = agent_id(&request.agent_id)?;
    let kind = request.kind.unwrap_or(MessageKind::Send);
    let message = engine
        .fleet_send(None, id, kind, request.text, request.anchors)
        .map_err(engine_error)?;
    Ok(json!({"message_id": message.to_string()}))
}

async fn transition(
    engine: &WorkEngine,
    action: FleetAction,
    request: AgentRequest,
) -> Result<Value, IdeError> {
    let id = agent_id(&request.agent_id)?;
    let agent = match action {
        FleetAction::Pause => engine.fleet_pause(id).await,
        FleetAction::Resume => engine.fleet_resume(id),
        FleetAction::Cancel => {
            engine
                .fleet_cancel(id, request.policy.unwrap_or(CancelPolicy::Retain))
                .await
        }
        _ => unreachable!("only transition actions use the agent request"),
    }
    .map_err(engine_error)?;
    Ok(json!({"agent": agent}))
}

fn agent_id(value: &str) -> Result<AgentId, IdeError> {
    AgentId::parse_str(value).map_err(|_| IdeError::invalid("Invalid fleet identifier"))
}

fn tree_wire(branch: AgentTree, metadata: &BTreeMap<AgentId, Requested>) -> Value {
    let requested = metadata.get(&branch.agent.agent_id);
    let mut wire = json!(branch.agent);
    wire["requested_thinking"] = json!(requested.map(|entry| &entry.thinking));
    wire["charter_id"] = json!(requested.and_then(|entry| entry.charter_id.as_ref()));
    wire["children"] = json!(
        branch
            .children
            .into_iter()
            .map(|child| tree_wire(child, metadata))
            .collect::<Vec<_>>()
    );
    wire
}

fn take_elapsed(nodes: &mut Value, elapsed_seconds: &mut Vec<u64>) {
    for node in nodes.as_array_mut().into_iter().flatten() {
        let elapsed = node["elapsed_ms"].take().as_u64().unwrap_or_default();
        elapsed_seconds.push(elapsed / 1_000);
        take_elapsed(&mut node["children"], elapsed_seconds);
    }
}

#[cfg(test)]
mod tests {
    use kiana_session::projections::{
        BackgroundKnowledge, BackgroundProjection, ExecutionIdentity,
    };

    use super::BackgroundObserver;

    fn projection(
        knowledge: BackgroundKnowledge,
        last_confirmed_at_ms: Option<u64>,
    ) -> BackgroundProjection {
        BackgroundProjection {
            identity: ExecutionIdentity::for_session("session-1"),
            observed_at_ms: 500,
            last_confirmed_at_ms,
            knowledge,
            can_continue: true,
            main_turn_active: false,
            keep_in_list: true,
            running: None,
            waiting_approval: None,
            items: Vec::new(),
            workflow_runs: Vec::new(),
            summary: String::new(),
        }
    }

    #[test]
    fn background_observer_keeps_last_confirmation_across_unknown() {
        let mut observer = BackgroundObserver::default();
        observer.record(&projection(BackgroundKnowledge::Known, Some(1_234)));
        assert_eq!(observer.last_confirmed_at_ms, Some(1_234));

        observer.record(&projection(BackgroundKnowledge::Unknown, Some(9_999)));
        assert_eq!(observer.last_confirmed_at_ms, Some(1_234));

        observer.record(&projection(BackgroundKnowledge::Known, Some(2_345)));
        assert_eq!(observer.last_confirmed_at_ms, Some(2_345));
    }
}
