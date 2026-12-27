//! Unified live orchestration event bus and in-process Fleet / Workflow live operations.

use std::rc::Rc;

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::fleet::{
    AgentId, AgentPatch, AgentSnapshot, CancelPolicy, Fleet, FleetEvent, FleetTask, MessageAnchor,
    MessageDeliveryStatus, MessageKind, MessageWaitSummary, PatchOutcome, SpawnRequest, TaskSpec,
};
use crate::workflow::{GraphEdit, WorkflowEvent, WorkflowRun};

use super::{WorkEngine, WorkEngineError};

/// Unified live orchestration event pushed immediately on Fleet and Workflow state transitions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "domain", content = "event", rename_all = "snake_case")]
pub enum OrchestrationEvent {
    Fleet(FleetEvent),
    Workflow(WorkflowEvent),
}

/// Shared task-board mutation request usable in-process by TUI and over HTTP by `kiana-server`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum FleetTaskMutation {
    Create {
        spec: TaskSpec,
    },
    Update {
        spec: TaskSpec,
    },
    Claim {
        id: String,
        agent_id: AgentId,
    },
    Complete {
        id: String,
        agent_id: AgentId,
        note: String,
    },
    Note {
        id: String,
        agent_id: AgentId,
        note: String,
    },
}

impl WorkEngine {
    /// Subscribes to the unified session-scoped live [`OrchestrationEvent`] stream
    /// covering both Fleet agents and Workflow runs.
    pub fn subscribe_orchestration_events(&self) -> broadcast::Receiver<OrchestrationEvent> {
        self.orchestration_sender().subscribe()
    }

    pub(super) fn orchestration_sender(&self) -> broadcast::Sender<OrchestrationEvent> {
        self.session.live_orchestration()
    }

    pub(super) fn attach_fleet_events(&self, fleet: &Fleet) {
        let sender = self.orchestration_sender();
        fleet.on_event(Rc::new(move |event: &FleetEvent| {
            let _ = sender.send(OrchestrationEvent::Fleet(event.clone()));
        }));
    }

    pub(super) fn attach_workflow_events(&self, run: &WorkflowRun) {
        let sender = self.orchestration_sender();
        run.on_event(Rc::new(move |event: &WorkflowEvent| {
            let _ = sender.send(OrchestrationEvent::Workflow(event.clone()));
        }));
    }

    /// Spawns a single Fleet agent through the session authority and charter checks.
    ///
    /// Callers must retain the session's [`Fleet`] lease handle from [`WorkEngine::fleet`]
    /// for the lifetime of the host/UI so spawned agents remain active across calls.
    pub async fn fleet_spawn(&self, request: SpawnRequest) -> Result<AgentId, WorkEngineError> {
        let fleet = self.fleet()?;
        self.dispatch(&fleet, request).await
    }

    /// Spawns a batch of Fleet agents atomically after preparing charters for each request.
    pub async fn fleet_spawn_many(
        &self,
        mut requests: Vec<SpawnRequest>,
    ) -> Result<Vec<AgentId>, WorkEngineError> {
        self.ensure_execution()?;
        for request in &mut requests {
            self.prepare_dispatch(request)?;
        }
        let fleet = self.fleet()?;
        Ok(fleet.spawn_many(requests).await?)
    }

    /// Queues a `Send` or `Steer` message for a live Fleet agent.
    pub fn fleet_send(
        &self,
        from: Option<AgentId>,
        to: AgentId,
        kind: MessageKind,
        text: impl Into<String>,
        anchors: Vec<MessageAnchor>,
    ) -> Result<uuid::Uuid, WorkEngineError> {
        self.ensure_execution()?;
        let fleet = self.fleet()?;
        self.check_fleet_target(&fleet, to)?;
        if let Some(sender) = from {
            self.check_fleet_target(&fleet, sender)?;
        }
        let id = match kind {
            MessageKind::Send => fleet.send(from, to, text, anchors)?,
            MessageKind::Steer => fleet.steer(from, to, text, anchors)?,
        };
        Ok(id)
    }

    /// Queues a `Send` or `Steer` message and returns its delivery status,
    /// including when the recipient mailbox is full.
    pub fn fleet_send_tracked(
        &self,
        from: Option<AgentId>,
        to: AgentId,
        kind: MessageKind,
        text: impl Into<String>,
        anchors: Vec<MessageAnchor>,
    ) -> Result<MessageDeliveryStatus, WorkEngineError> {
        self.ensure_execution()?;
        let fleet = self.fleet()?;
        self.check_fleet_target(&fleet, to)?;
        if let Some(sender) = from {
            self.check_fleet_target(&fleet, sender)?;
        }
        let status = match kind {
            MessageKind::Send => fleet.send_tracked(from, to, text, anchors)?,
            MessageKind::Steer => fleet.steer_tracked(from, to, text, anchors)?,
        };
        Ok(status)
    }

    /// Returns delivery progress for a Fleet message by its original message ID.
    pub fn fleet_message_status(
        &self,
        message_id: uuid::Uuid,
    ) -> Result<MessageDeliveryStatus, WorkEngineError> {
        Ok(self.fleet()?.message_delivery(message_id)?)
    }

    /// Returns the number of waiting messages and the oldest wait for a Fleet agent.
    pub fn fleet_message_waiting(
        &self,
        agent: AgentId,
    ) -> Result<MessageWaitSummary, WorkEngineError> {
        let fleet = self.fleet()?;
        self.check_fleet_target(&fleet, agent)?;
        Ok(fleet.message_waiting(agent)?)
    }

    /// Applies or stages a configuration patch on a live Fleet agent.
    pub fn fleet_patch(
        &self,
        agent: AgentId,
        patch: AgentPatch,
    ) -> Result<PatchOutcome, WorkEngineError> {
        let fleet = self.fleet()?;
        self.check_fleet_target(&fleet, agent)?;
        Ok(fleet.patch(agent, patch)?)
    }

    /// Resolves a pending widening patch approval on a Fleet agent.
    pub fn fleet_resolve_patch(
        &self,
        agent: AgentId,
        approval: uuid::Uuid,
        approved: bool,
    ) -> Result<Option<u64>, WorkEngineError> {
        let fleet = self.fleet()?;
        self.check_fleet_target(&fleet, agent)?;
        Ok(fleet.resolve_patch(agent, approval, approved)?)
    }

    /// Hands off a Fleet agent's task and worktree state to a successor role.
    pub async fn fleet_handoff(
        &self,
        agent: AgentId,
        request: SpawnRequest,
    ) -> Result<AgentId, WorkEngineError> {
        self.ensure_execution()?;
        let fleet = self.fleet()?;
        self.check_fleet_target(&fleet, agent)?;
        Ok(fleet.handoff(agent, request).await?)
    }

    /// Pauses a running Fleet agent and returns its updated snapshot.
    pub async fn fleet_pause(&self, agent: AgentId) -> Result<AgentSnapshot, WorkEngineError> {
        let fleet = self.fleet()?;
        self.check_fleet_target(&fleet, agent)?;
        fleet.pause(agent).await?;
        Ok(fleet.inspect(agent)?)
    }

    /// Resumes a paused Fleet agent and returns its updated snapshot.
    pub fn fleet_resume(&self, agent: AgentId) -> Result<AgentSnapshot, WorkEngineError> {
        self.ensure_execution()?;
        let fleet = self.fleet()?;
        self.check_fleet_target(&fleet, agent)?;
        fleet.resume(agent)?;
        Ok(fleet.inspect(agent)?)
    }

    /// Cancels a Fleet agent with the requested worktree policy and returns its snapshot.
    pub async fn fleet_cancel(
        &self,
        agent: AgentId,
        policy: CancelPolicy,
    ) -> Result<AgentSnapshot, WorkEngineError> {
        let fleet = self.fleet()?;
        self.check_fleet_target(&fleet, agent)?;
        fleet.cancel(agent, policy).await?;
        Ok(fleet.inspect(agent)?)
    }

    /// The direct Fleet board has no Work owner. Work plans are projected
    /// from their own ledger and workflow graph.
    pub fn fleet_list_tasks(&self) -> Result<Vec<FleetTask>, WorkEngineError> {
        if !self.visible_in_conversation(None) {
            return Ok(Vec::new());
        }
        let fleet = self.fleet()?;
        Ok(fleet.tasks().list())
    }

    /// Applies a task-board mutation on the session Fleet and returns the updated task list.
    pub fn fleet_mutate_task(
        &self,
        mutation: FleetTaskMutation,
    ) -> Result<Vec<FleetTask>, WorkEngineError> {
        self.ensure_execution()?;
        if !self.visible_in_conversation(None) {
            return Err(WorkEngineError::Refused(
                "Use the selected Work's plan.".into(),
            ));
        }
        let fleet = self.fleet()?;
        match &mutation {
            FleetTaskMutation::Claim { agent_id, .. }
            | FleetTaskMutation::Complete { agent_id, .. }
            | FleetTaskMutation::Note { agent_id, .. } => {
                self.check_fleet_target(&fleet, *agent_id)?
            }
            _ => {}
        }
        let board = fleet.tasks();
        match mutation {
            FleetTaskMutation::Create { spec } => board.create(spec)?,
            FleetTaskMutation::Update { spec } => board.update(spec)?,
            FleetTaskMutation::Claim { id, agent_id } => board.claim(&id, agent_id)?,
            FleetTaskMutation::Complete { id, agent_id, note } => {
                board.complete(&id, agent_id, note)?;
            }
            FleetTaskMutation::Note { id, agent_id, note } => {
                board.update_note(&id, agent_id, note)?;
            }
        }
        Ok(board.list())
    }

    /// Applies live graph edits to an active [`WorkflowRun`] identified by run ID or workflow ID.
    pub async fn workflow_patch_live(
        &self,
        id: &str,
        edits: &[GraphEdit],
    ) -> Result<u64, WorkEngineError> {
        self.ensure_execution()?;
        let (run_id, _) = self.find_run(id)?;
        let Some((owner, run)) = self.live_run(&run_id)? else {
            return Err(WorkEngineError::NotFound(format!(
                "No live workflow run matches {id:?}."
            )));
        };
        self.require_run_owner(&run_id, &owner)?;
        Ok(run.patch_live_async(edits).await?)
    }
}
