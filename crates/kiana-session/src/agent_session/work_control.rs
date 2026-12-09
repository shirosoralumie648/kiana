use super::*;

impl AgentSession {
    pub(crate) fn invalidate_work_control_scope(&self) {
        self.core.invalidate_work_scope();
    }

    /// 本会话创建/拥有的 Work header 列表。
    pub async fn work_headers(
        &self,
    ) -> Result<Vec<crate::subagent::work_store::WorkHeader>, String> {
        let Some(store) = self.durable_work_store() else {
            return Err("Work ledger is not enabled for this session.".to_string());
        };
        store
            .list_work_headers(&self.session_id())
            .await
            .map_err(|error| error.to_string())
    }
}

impl WorkScopeSnapshot {
    pub(super) fn add_records(&mut self, records: Vec<crate::work_engine::WorkEngineRecord>) {
        for record in records {
            if let Some(header) = record.legacy {
                if let Some(run) = header.tip_run() {
                    self.checkpoint_runs
                        .insert(record.uid.0.clone(), run.run_id.0.clone());
                }
                let current = record.current.as_ref();
                self.headers.push(crate::work_context::WorkScopeHeader {
                    work_id: header.work_id,
                    work_uid: record.uid.0.clone(),
                    owner_conversation_id: current
                        .map_or(header.owner_conversation_id, |work| work.owner.0.clone()),
                    detached: current.map_or(header.detached, |work| work.detached),
                    created_by: header.created_by,
                });
            } else if let Some(current) = record.current.as_ref() {
                self.current_works.push(current.clone());
            }
            if let Some(current) = record.current {
                self.checkpoint_runs.remove(record.uid.as_str());
                if let Some(run) = current
                    .active_run
                    .or_else(|| current.run_terminal.map(|terminal| terminal.run_id))
                {
                    self.checkpoint_runs.insert(record.uid.0, run.0);
                }
            }
        }
    }
}

// Register before writing Running so recovery never mistakes a new live Run for an orphan.
pub(super) fn register_live_run(
    options: &crate::subagent::WorkOptions,
    session_id: &str,
    request: &crate::subagent::WorkRequest,
    cancel: tokio_util::sync::CancellationToken,
) -> (
    Option<crate::subagent::work_store::WorkLiveGuard>,
    Option<crate::work_engine::WorkRuntime>,
) {
    use crate::subagent::work_store::WorkLiveGuard;
    use crate::work_engine::WorkRuntime;
    if options.store.is_none() {
        return (None, None);
    }
    (
        Some(WorkLiveGuard::register(
            session_id,
            request.work_id,
            &request.run_id,
        )),
        WorkRuntime::register(session_id, request.work_id, &request.run_id, cancel),
    )
}

pub(super) fn attach_worker(
    runtime: &crate::subagent::SubagentRuntime,
    session_id: &str,
    request: &crate::subagent::WorkRequest,
    sink: Option<Arc<dyn crate::subagent::WorkEventSink>>,
) {
    let control = crate::work_engine::control::RuntimeControl::find(
        session_id,
        request.work_id,
        &request.run_id,
    );
    if control.is_some() || sink.is_some() {
        runtime.set_on_agent_ready(Arc::new(move |agent| {
            if let Some(control) = &control {
                control.attach_worker(agent.clone());
            }
            if let Some(sink) = &sink {
                sink.attach_worker_agent(agent);
            }
        }));
    }
}
