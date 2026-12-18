//! Build and inspect individual fleet agents.

use super::*;

impl Fleet {
    /// Run once even when the task waiting for the worker was dropped.
    /// The observer must not keep the Fleet itself alive.
    pub(crate) fn on_terminal(
        &self,
        id: AgentId,
        callback: impl FnOnce() + 'static,
    ) -> Result<(), FleetError> {
        let entry = self.entry(id)?;
        let mut state = entry.state.borrow_mut();
        if state.status.is_terminal() {
            drop(state);
            callback();
        } else {
            state.on_terminal = Some(Box::new(callback));
        }
        Ok(())
    }

    pub(super) fn notify_terminal(&self, event: &FleetEvent) {
        let id = match event {
            FleetEvent::Completed { agent_id, .. } => *agent_id,
            FleetEvent::StatusChanged {
                agent_id, status, ..
            } if status.is_terminal() => *agent_id,
            FleetEvent::HandedOff { from_agent_id, .. } => *from_agent_id,
            _ => return,
        };
        let callback = self
            .entry(id)
            .ok()
            .and_then(|entry| entry.state.borrow_mut().on_terminal.take());
        if let Some(callback) = callback {
            callback();
        }
    }
}

impl AgentEntry {
    pub(super) fn new(
        id: AgentId,
        request: SpawnRequest,
        role: RoleDefinition,
        prepared: PreparedRole,
        workspace: Option<IsolatedWorkspace>,
        default_cwd: &std::path::Path,
    ) -> Self {
        let cwd = workspace
            .as_ref()
            .map_or(default_cwd, IsolatedWorkspace::root)
            .to_owned();
        let effective_thinking = prepared.config.thinking.clone();
        Self {
            state: Rc::new(RefCell::new(AgentState {
                id,
                request,
                role,
                prepared,
                workspace,
                cwd,
                effective_thinking,
                status: AgentStatus::Queued,
                started: None,
                elapsed: Duration::ZERO,
                cancel: CancellationToken::new(),
                stop: None,
                revision: 1,
                generation: 0,
                restored: false,
                binding: super::activity::Binding::current(),
                on_terminal: None,
                mailbox: VecDeque::new(),
                message_hop: 0,
                pending_patch: None,
                needs_approval: false,
                current_tool: None,
                cost: 0.0,
                tokens: 0,
                read: FleetRead::default(),
                handoff: None,
                cleanup_error: None,
            })),
            changed: Rc::new(Notify::new()),
        }
    }

    pub(super) fn snapshot(&self) -> AgentSnapshot {
        let state = self.state.borrow();
        let elapsed = state.elapsed
            + state
                .started
                .map_or(Duration::ZERO, |started| started.elapsed());
        AgentSnapshot {
            agent_id: state.id,
            work_uid: state.request.work_uid.clone(),
            parent_id: state.request.parent_id,
            role: state.prepared.config.role.clone(),
            model: state.prepared.config.model.clone(),
            effective_thinking: state.effective_thinking.clone(),
            worktree: state
                .workspace
                .as_ref()
                .map(|worktree| worktree.root().to_owned()),
            status: state.status,
            current_tool: state.current_tool.clone(),
            elapsed_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            tokens: state.tokens,
            cost_usd: state.cost,
            needs_approval: state.needs_approval || state.pending_patch.is_some(),
            agent_revision: state.revision,
        }
    }

    pub(super) async fn wait_idle(&self) -> AgentSnapshot {
        loop {
            let changed = self.changed.notified();
            let snapshot = self.snapshot();
            if snapshot.status.is_terminal() || snapshot.status == AgentStatus::Paused {
                return snapshot;
            }
            changed.await;
        }
    }
}
