//! Admit a set of workers atomically before starting any executor.

use super::*;

impl Fleet {
    fn workflow_read_only(&self, config: &AgentConfiguration, isolation: IsolationMode) -> bool {
        self.0
            .native_session
            .borrow()
            .as_ref()
            .is_some_and(|session| !session.workflow_has_hooks())
            && isolation == IsolationMode::Shared
            && session_executor::workflow_read_only(config)
    }

    pub(crate) fn preview_workflow_read_only(&self, request: SpawnRequest) -> Option<bool> {
        let admissions = self.plan_fan_out(vec![request]).ok()?;
        let (_, _, prepared, isolation) = admissions.first()?;
        Some(self.workflow_read_only(&prepared.config, *isolation))
    }

    pub(crate) fn workflow_agent_is_read_only(&self, id: AgentId) -> bool {
        self.entry(id)
            .is_ok_and(|entry| entry.state.borrow().request.workflow_output.is_some())
    }

    /// Admits one agent using the same scope and authority checks as batch dispatch.
    pub async fn spawn(&self, request: SpawnRequest) -> Result<AgentId, FleetError> {
        Ok(self.spawn_many(vec![request]).await?.remove(0))
    }

    /// Prepare the whole fan-out before dispatching any agent. A failed admission
    /// removes previously prepared worktrees and starts no agent from the batch.
    pub async fn spawn_many(
        &self,
        requests: Vec<SpawnRequest>,
    ) -> Result<Vec<AgentId>, FleetError> {
        if requests.is_empty() || requests.len() > MAX_FAN_OUT {
            return Err(FleetError::Invalid(format!(
                "fan-out must contain 1..={MAX_FAN_OUT} agents"
            )));
        }
        let admissions = self.plan_fan_out(requests)?;
        let mut entries = Vec::with_capacity(admissions.len());
        for (mut request, role, prepared, isolation) in admissions {
            if request.workflow_output.is_some()
                && !self.workflow_read_only(&prepared.config, isolation)
            {
                request.workflow_output = None;
            }
            match self.new_entry(request, role, prepared, isolation) {
                Ok(entry) => entries.push(entry),
                Err(error) => return Err(rollback(entries, error)),
            }
        }
        let audit_length = self.0.audit.borrow().len();
        let ids = entries
            .iter()
            .map(|entry| self.insert(entry, AuditKind::Spawn))
            .collect::<Vec<_>>();
        if let Err(error) = self.flush_checkpoint() {
            self.0
                .entries
                .borrow_mut()
                .retain(|id, _| !ids.contains(id));
            self.0.audit.borrow_mut().truncate(audit_length);
            return Err(rollback(entries, error));
        }
        for entry in entries {
            let (agent_id, role, parent_id) = {
                let state = entry.state.borrow();
                (
                    state.id,
                    state.prepared.config.role.clone(),
                    state.request.parent_id,
                )
            };
            self.launch(entry);
            self.emit(FleetEvent::Spawned {
                agent_id,
                role,
                parent_id,
            });
        }
        Ok(ids)
    }

    /// Retry only Fleet admission failures whose error paths start no executor.
    /// The entire initial fan-out is admitted atomically before any worker starts.
    pub(crate) async fn spawn_workflow(
        &self,
        requests: Vec<SpawnRequest>,
        retries: u32,
        cancel: &CancellationToken,
    ) -> Result<Vec<AgentId>, FleetError> {
        let mut remaining = retries;
        loop {
            if cancel.is_cancelled() {
                return Err(FleetError::Invalid("execution cancelled".into()));
            }
            match self.spawn_many(requests.clone()).await {
                Err(FleetError::Durability(_)) if remaining != 0 => {}
                Err(FleetError::Io(ref error))
                    if remaining != 0
                        && matches!(
                            error.kind(),
                            std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock
                        ) => {}
                result => return result,
            }
            remaining -= 1;
            tokio::select! {
                () = cancel.cancelled() => {
                    return Err(FleetError::Invalid("execution cancelled".into()));
                }
                () = tokio::time::sleep(Duration::from_millis(25)) => {}
            }
        }
    }

    fn plan_fan_out(&self, requests: Vec<SpawnRequest>) -> Result<Vec<Admission>, FleetError> {
        let mut admissions: Vec<Admission> = Vec::with_capacity(requests.len());
        for request in requests {
            let (role, prepared) = self.prepare(&request, true)?;
            let mut isolation = request.isolation.unwrap_or(role.isolation);
            if role.isolation == IsolationMode::Worktree {
                isolation = IsolationMode::Worktree;
            }
            if isolation == IsolationMode::Shared
                && self.has_shared_conflict(None, &prepared.config.write_scope)
            {
                isolation = IsolationMode::Worktree;
            }
            admissions.push((request, role, prepared, isolation));
        }
        let conflicting = admissions
            .iter()
            .enumerate()
            .map(|(index, (_, _, candidate, isolation))| {
                *isolation == IsolationMode::Shared
                    && admissions
                        .iter()
                        .enumerate()
                        .any(|(other_index, (_, _, other, mode))| {
                            index != other_index
                                && *mode == IsolationMode::Shared
                                && overlaps(
                                    &candidate.config.write_scope,
                                    &other.config.write_scope,
                                )
                        })
            })
            .collect::<Vec<_>>();
        for ((_, _, _, isolation), conflict) in admissions.iter_mut().zip(conflicting) {
            if conflict {
                *isolation = IsolationMode::Worktree;
            }
        }
        Ok(admissions)
    }
}

fn rollback(entries: Vec<AgentEntry>, error: FleetError) -> FleetError {
    let mut failures = Vec::new();
    for entry in entries {
        if let Some(workspace) = &entry.state.borrow().workspace
            && let Err(err) = workspace.cleanup()
        {
            failures.push(err.to_string());
        }
    }
    if failures.is_empty() {
        error
    } else {
        FleetError::Invalid(format!(
            "{error}; worktree rollback failed: {}",
            failures.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests;
