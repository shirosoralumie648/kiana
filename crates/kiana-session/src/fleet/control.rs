//! Messaging, configuration changes, and lifecycle controls for Fleet agents.

use super::authority::{PreparedRole, prepare_role, widens};
use super::registry::RoleDefinition;
use super::scope::validate_scope;
use super::workspace::handoff_snapshot;
use super::*;

const MAX_MAILBOX: usize = 32;
const MAX_MESSAGE_BYTES: usize = 16 * 1024;
const MAX_ANCHORS: usize = 32;
const MAX_HOPS: u8 = 8;

pub(super) struct PendingPatch {
    id: uuid::Uuid,
    patch: AgentPatch,
    config: AgentConfiguration,
}

impl Fleet {
    /// Queues a message for an agent and records it in the Fleet audit trail.
    pub fn send(
        &self,
        from: Option<AgentId>,
        to: AgentId,
        text: impl Into<String>,
        anchors: Vec<MessageAnchor>,
    ) -> Result<uuid::Uuid, FleetError> {
        self.enqueue(from, to, MessageKind::Send, text.into(), anchors)
    }

    /// Queues a steering message for an agent and records it in the Fleet audit trail.
    pub fn steer(
        &self,
        from: Option<AgentId>,
        to: AgentId,
        text: impl Into<String>,
        anchors: Vec<MessageAnchor>,
    ) -> Result<uuid::Uuid, FleetError> {
        self.enqueue(from, to, MessageKind::Steer, text.into(), anchors)
    }

    fn enqueue(
        &self,
        from: Option<AgentId>,
        to: AgentId,
        kind: MessageKind,
        text: String,
        anchors: Vec<MessageAnchor>,
    ) -> Result<uuid::Uuid, FleetError> {
        let payload_size = anchors.iter().fold(text.len(), |size, anchor| {
            size.saturating_add(anchor.path.len())
                .saturating_add(size_of::<u32>())
        });
        if text.trim().is_empty() || payload_size > MAX_MESSAGE_BYTES || anchors.len() > MAX_ANCHORS
        {
            return Err(FleetError::Invalid("invalid fleet message size".into()));
        }
        for anchor in &anchors {
            validate_scope(std::slice::from_ref(&anchor.path))?;
            if anchor.line == 0 || anchor.path.contains('*') {
                return Err(FleetError::Invalid(
                    "message anchors require a file and positive line".into(),
                ));
            }
        }
        let hop = if let Some(from) = from {
            let sender = self.entry(from)?;
            let state = sender.state.borrow();
            if state.status != AgentStatus::Running || from == to {
                return Err(FleetError::Invalid("sender must be a running peer".into()));
            }
            state.message_hop.saturating_add(1)
        } else {
            0
        };
        if hop > MAX_HOPS {
            return Err(FleetError::HopLimit);
        }
        let entry = self.entry(to)?;
        let message = FleetMessage {
            id: uuid::Uuid::new_v4(),
            from,
            to,
            kind,
            text,
            anchors,
            hop,
        };
        {
            let mut state = entry.state.borrow_mut();
            if !matches!(state.status, AgentStatus::Running | AgentStatus::Paused) {
                return Err(bad_status("receive a message", state.status));
            }
            if state.mailbox.len() >= MAX_MAILBOX {
                return Err(FleetError::MailboxFull);
            }
            state.mailbox.push_back(message.clone());
        }
        let id = message.id;
        let event = match kind {
            MessageKind::Send => AuditKind::Send,
            MessageKind::Steer => AuditKind::Steer,
        };
        let audit_length = self.0.audit.borrow().len();
        self.record(&entry, event, Some(message));
        if let Err(error) = self.flush_checkpoint() {
            entry.state.borrow_mut().mailbox.pop_back();
            self.0.audit.borrow_mut().truncate(audit_length);
            return Err(error);
        }
        entry.changed.notify_waiters();
        self.emit(FleetEvent::MessageQueued {
            agent_id: to,
            message_id: id,
            message_kind: kind,
        });
        Ok(id)
    }

    /// Stage any permission widening for the trusted host's human approval.
    pub fn patch(&self, agent: AgentId, patch: AgentPatch) -> Result<PatchOutcome, FleetError> {
        let entry = self.entry(agent)?;
        let (request, role, prepared) = self.prepare_patch(&entry, patch.clone())?;
        if widens(&prepared.config, &entry.state.borrow().prepared.config) {
            let id = uuid::Uuid::new_v4();
            let previous = entry
                .state
                .borrow_mut()
                .pending_patch
                .replace(PendingPatch {
                    id,
                    patch,
                    config: prepared.config,
                });
            let audit_length = self.0.audit.borrow().len();
            self.record(&entry, AuditKind::PatchRequested, None);
            if let Err(error) = self.flush_checkpoint() {
                entry.state.borrow_mut().pending_patch = previous;
                self.0.audit.borrow_mut().truncate(audit_length);
                return Err(error);
            }
            self.emit(FleetEvent::PatchRequested {
                agent_id: agent,
                approval_id: id,
            });
            return Ok(PatchOutcome::NeedsApproval(id));
        }
        self.apply_patch(&entry, request, role, prepared)
            .map(PatchOutcome::Applied)
    }

    /// The host calls this only after obtaining a human decision. The approval
    /// is bound to the precise candidate and becomes stale if its authority changes.
    pub fn resolve_patch(
        &self,
        agent: AgentId,
        approval: uuid::Uuid,
        approved: bool,
    ) -> Result<Option<u64>, FleetError> {
        let entry = self.entry(agent)?;
        let (patch, config) = {
            let state = entry.state.borrow();
            let patch = state
                .pending_patch
                .as_ref()
                .filter(|patch| patch.id == approval)
                .ok_or_else(|| FleetError::Invalid("unknown or stale patch approval".into()))?;
            (patch.patch.clone(), patch.config.clone())
        };
        if !approved {
            let revision = {
                let mut state = entry.state.borrow_mut();
                state.pending_patch = None;
                state.revision
            };
            self.record(&entry, AuditKind::PatchDenied, None);
            self.flush_checkpoint()?;
            self.emit(FleetEvent::PatchResolved {
                agent_id: agent,
                approved: false,
                agent_revision: revision,
            });
            return Ok(None);
        }
        let (request, role, prepared) = self.prepare_patch(&entry, patch)?;
        if prepared.config != config {
            return Err(FleetError::Invalid(
                "approved agent patch changed before dispatch".into(),
            ));
        }
        self.apply_patch(&entry, request, role, prepared).map(Some)
    }

    fn prepare_patch(
        &self,
        entry: &AgentEntry,
        patch: AgentPatch,
    ) -> Result<(SpawnRequest, RoleDefinition, PreparedRole), FleetError> {
        let (request, mut role, status) = {
            let state = entry.state.borrow();
            if !matches!(state.status, AgentStatus::Running | AgentStatus::Paused) {
                return Err(bad_status("patch", state.status));
            }
            let mut request = state.request.clone();
            merge_patch(&mut request.overrides, patch);
            (request, state.role.clone(), state.status)
        };
        if status == AgentStatus::Paused {
            role = self
                .0
                .registry
                .borrow_mut()
                .get(&request.role)
                .ok_or_else(|| FleetError::UnknownRole(request.role.clone()))?;
        }
        let parent = self.parent_authority(request.parent_id, false)?;
        let prepared = prepare_role(&role, &parent, &request)?;
        let will_isolate =
            status == AgentStatus::Paused && role.isolation == IsolationMode::Worktree;
        self.validate_candidate(entry, &prepared.config, will_isolate)?;
        Ok((request, role, prepared))
    }

    fn validate_candidate(
        &self,
        entry: &AgentEntry,
        candidate: &AgentConfiguration,
        will_isolate: bool,
    ) -> Result<(), FleetError> {
        let (id, shared) = {
            let state = entry.state.borrow();
            (state.id, state.workspace.is_none())
        };
        if shared && !will_isolate && self.has_shared_conflict(Some(id), &candidate.write_scope) {
            return Err(FleetError::Permission(
                "agent patch conflicts with a shared writer".into(),
            ));
        }
        if self
            .0
            .entries
            .borrow()
            .values()
            .filter(|other| !Rc::ptr_eq(&entry.state, &other.state))
            .any(|other| {
                let other = other.state.borrow();
                other.request.parent_id == Some(id)
                    && !other.status.is_terminal()
                    && widens(&other.prepared.config, candidate)
            })
        {
            return Err(FleetError::Permission(
                "agent patch would leave an active child outside its authority".into(),
            ));
        }
        Ok(())
    }

    fn apply_patch(
        &self,
        entry: &AgentEntry,
        request: SpawnRequest,
        role: RoleDefinition,
        prepared: PreparedRole,
    ) -> Result<u64, FleetError> {
        let mut state = entry.state.borrow_mut();
        let revision = state
            .revision
            .checked_add(1)
            .ok_or_else(|| FleetError::Invalid("agent revision overflow".into()))?;
        let previous = (
            std::mem::replace(&mut state.revision, revision),
            std::mem::replace(&mut state.request, request),
            std::mem::replace(&mut state.role, role),
            std::mem::replace(
                &mut state.effective_thinking,
                prepared.config.thinking.clone(),
            ),
            std::mem::replace(&mut state.prepared, prepared),
            state.pending_patch.take(),
            state.stop,
        );
        let tasks = self.0.tasks.list();
        self.0
            .tasks
            .transfer(state.id, Some(state.id), &state.prepared.config.write_scope);
        let budget_exceeded = state.status == AgentStatus::Running
            && state
                .prepared
                .config
                .max_budget_usd
                .is_some_and(|limit| state.cost > limit);
        if budget_exceeded {
            state.stop = Some(StopRequest::Budget);
        }
        drop(state);
        let audit_length = self.0.audit.borrow().len();
        self.record(entry, AuditKind::PatchApplied, None);
        if let Err(error) = self.flush_checkpoint() {
            let mut state = entry.state.borrow_mut();
            (
                state.revision,
                state.request,
                state.role,
                state.effective_thinking,
                state.prepared,
                state.pending_patch,
                state.stop,
            ) = previous;
            self.0.tasks.replace(tasks);
            self.0.audit.borrow_mut().truncate(audit_length);
            return Err(error);
        }
        // A running executor may reuse its admission ledger across generation
        // changes. Apply a tighter ceiling before waking it, only after commit.
        let state = entry.state.borrow();
        let agent_id = state.id;
        if let Some(limit) = state.prepared.config.max_budget_usd {
            self.0.executor.tighten_request_budget(agent_id, limit);
        }
        if budget_exceeded {
            state.cancel.cancel();
        }
        drop(state);
        entry.changed.notify_waiters();
        self.emit(FleetEvent::PatchResolved {
            agent_id,
            approved: true,
            agent_revision: revision,
        });
        Ok(revision)
    }

    /// Requests a pause and waits for the current execution to become idle.
    pub async fn pause(&self, agent: AgentId) -> Result<(), FleetError> {
        let entry = self.entry(agent)?;
        {
            let mut state = entry.state.borrow_mut();
            match state.status {
                AgentStatus::Paused => return Ok(()),
                AgentStatus::Pausing => {}
                AgentStatus::Running => {
                    state.status = AgentStatus::Pausing;
                    state.stop = Some(StopRequest::Pause);
                    state.cancel.cancel();
                }
                status => return Err(bad_status("pause", status)),
            }
        }
        self.record(&entry, AuditKind::Pause, None);
        self.flush_checkpoint()?;
        let (status, agent_revision) = {
            let state = entry.state.borrow();
            (state.status, state.revision)
        };
        self.emit(FleetEvent::StatusChanged {
            agent_id: agent,
            status,
            agent_revision,
        });
        let stopped = entry.wait_idle().await;
        if stopped.status != AgentStatus::Paused {
            return Err(bad_status("pause", stopped.status));
        }
        Ok(())
    }

    /// Starts another execution generation for a paused agent.
    pub fn resume(&self, agent: AgentId) -> Result<(), FleetError> {
        let entry = self.entry(agent)?;
        let state = entry.state.borrow();
        if state.status != AgentStatus::Paused {
            return Err(bad_status("resume", state.status));
        }
        // An interrupted process may have issued requests since its last
        // checkpoint. A new in-memory ledger cannot safely reuse this share.
        if state.restored
            && state.request.work_uid.is_some()
            && state.prepared.config.max_budget_usd.is_some()
        {
            return Err(FleetError::Permission(
                "Interrupted Work worker retains its budget allocation. Dispatch a new worker through Work.".into(),
            ));
        }
        self.parent_authority(state.request.parent_id, true)?;
        drop(state);
        let (request, role, prepared) = self.prepare_patch(&entry, AgentPatch::default())?;
        let state = entry.state.borrow();
        if widens(&prepared.config, &state.prepared.config) {
            return Err(FleetError::Permission(
                "reloaded role widens authority and requires patch approval".into(),
            ));
        }
        let changed = prepared.config != state.prepared.config || role != state.role;
        let requires_worktree =
            role.isolation == IsolationMode::Worktree && state.workspace.is_none();
        drop(state);
        if requires_worktree {
            let workspace = self.create_isolation(agent, IsolationMode::Worktree)?;
            let mut state = entry.state.borrow_mut();
            state.cwd = workspace.root().to_owned();
            state.workspace = Some(workspace);
        }
        if changed {
            self.apply_patch(&entry, request, role, prepared)?;
        }
        self.record(&entry, AuditKind::Resume, None);
        self.flush_checkpoint()?;
        let agent_revision = entry.state.borrow().revision;
        self.launch(entry);
        self.emit(FleetEvent::StatusChanged {
            agent_id: agent,
            status: AgentStatus::Running,
            agent_revision,
        });
        Ok(())
    }

    /// Stops the agent and applies the requested workspace retention policy.
    pub async fn cancel(&self, agent: AgentId, policy: CancelPolicy) -> Result<(), FleetError> {
        self.request_cancel(agent, policy)?;
        let entry = self.entry(agent)?;
        entry.wait_idle().await;
        if let Some(error) = entry.state.borrow().cleanup_error.clone() {
            return Err(FleetError::Invalid(format!(
                "worktree cleanup failed: {error}"
            )));
        }
        Ok(())
    }

    pub(crate) fn request_cancel(
        &self,
        agent: AgentId,
        policy: CancelPolicy,
    ) -> Result<(), FleetError> {
        let entry = self.entry(agent)?;
        {
            let mut state = entry.state.borrow_mut();
            match state.status {
                AgentStatus::Running | AgentStatus::Pausing => {
                    state.status = AgentStatus::Cancelling;
                    state.stop = Some(StopRequest::Cancel(policy));
                    state.cancel.cancel();
                }
                AgentStatus::Paused | AgentStatus::Cancelled => {
                    cleanup(&mut state, policy);
                    state.status = AgentStatus::Cancelled;
                    state.pending_patch = None;
                    self.0.tasks.release(agent);
                }
                AgentStatus::Completed | AgentStatus::Failed => cleanup(&mut state, policy),
                AgentStatus::Cancelling => {}
                status => return Err(bad_status("cancel", status)),
            }
            entry.changed.notify_waiters();
        }
        self.record(&entry, AuditKind::Cancel, None);
        self.flush_checkpoint()?;
        let (status, agent_revision) = {
            let state = entry.state.borrow();
            (state.status, state.revision)
        };
        self.emit(FleetEvent::StatusChanged {
            agent_id: agent,
            status,
            agent_revision,
        });
        Ok(())
    }

    /// Transfers the task and captured state to another Fleet role.
    pub async fn handoff(
        &self,
        agent: AgentId,
        mut request: SpawnRequest,
    ) -> Result<AgentId, FleetError> {
        let source = self.entry(agent)?;
        if source.state.borrow().request.work_uid != request.work_uid {
            return Err(FleetError::Permission(
                "Handoff cannot change the worker's Work.".into(),
            ));
        }
        let (parent, status) = {
            let state = source.state.borrow();
            if state.workspace.is_none() {
                return Err(FleetError::Invalid(
                    "handoff requires an isolated worktree".into(),
                ));
            }
            (state.request.parent_id, state.status)
        };
        if request
            .parent_id
            .is_some_and(|parent_id| Some(parent_id) != parent)
        {
            return Err(FleetError::Permission(
                "handoff must preserve the authenticated parent".into(),
            ));
        }
        request.parent_id = parent;
        self.prepare(&request, true)?;
        if matches!(status, AgentStatus::Running | AgentStatus::Pausing) {
            self.pause(agent).await?;
        }
        let (role, prepared) = self.prepare(&request, true)?;
        let mut state = source.state.borrow_mut();
        if !matches!(
            state.status,
            AgentStatus::Paused | AgentStatus::Completed | AgentStatus::Failed
        ) {
            return Err(bad_status("hand off", state.status));
        }
        if self.active_children(agent) {
            return Err(FleetError::Invalid(
                "complete or cancel child agents before handing off their parent".into(),
            ));
        }
        let mut data = handoff_snapshot(&state)?;
        data.context.localization.refresh(
            &state.cwd,
            super::localization::permitted_scope(&prepared.config),
        );
        let id = AgentId::new_v4();
        let tasks = self.0.tasks.list();
        let previous_status = state.status;
        let pending_patch = state.pending_patch.take();
        self.0
            .tasks
            .transfer(agent, Some(id), &prepared.config.write_scope);
        let successor = AgentEntry::new(
            id,
            request,
            role,
            prepared,
            state.workspace.take(),
            &self.0.workspace,
        );
        successor.state.borrow_mut().handoff = Some(data);
        state.status = AgentStatus::HandedOff;
        drop(state);
        source.changed.notify_waiters();
        let audit_length = self.0.audit.borrow().len();
        self.record(&source, AuditKind::Handoff, None);
        self.insert(&successor, AuditKind::Spawn);
        if let Err(error) = self.flush_checkpoint() {
            self.0.entries.borrow_mut().remove(&id);
            self.0.audit.borrow_mut().truncate(audit_length);
            self.0.tasks.replace(tasks);
            let mut state = source.state.borrow_mut();
            state.status = previous_status;
            state.workspace = successor.state.borrow_mut().workspace.take();
            state.pending_patch = pending_patch;
            return Err(error);
        }
        let role_name = successor.state.borrow().prepared.config.role.clone();
        self.launch(successor);
        self.emit(FleetEvent::HandedOff {
            from_agent_id: agent,
            to_agent_id: id,
            role: role_name,
        });
        Ok(id)
    }

    fn active_children(&self, agent: AgentId) -> bool {
        self.0.entries.borrow().iter().any(|(id, entry)| {
            if *id == agent {
                return false;
            }
            let state = entry.state.borrow();
            state.request.parent_id == Some(agent) && !state.status.is_terminal()
        })
    }
}

fn merge_patch(current: &mut AgentPatch, patch: AgentPatch) {
    if patch.model.is_some() {
        current.model = patch.model;
    }
    if patch.thinking.is_some() {
        current.thinking = patch.thinking;
    }
    if patch.max_budget_usd.is_some() {
        current.max_budget_usd = patch.max_budget_usd;
    }
    if patch.write_scope.is_some() {
        current.write_scope = patch.write_scope;
    }
    current
        .additional_constraints
        .extend(patch.additional_constraints);
}
