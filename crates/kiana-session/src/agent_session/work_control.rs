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

// Register before writing Running so recovery never mistakes a new live Run for an orphan.
pub(super) fn register_live_run(
    options: &crate::subagent::WorkOptions,
    session_id: &str,
    request: &crate::subagent::WorkRequest,
    cancel: tokio_util::sync::CancellationToken,
) -> (
    Option<crate::subagent::work_store::WorkLiveGuard>,
    Option<crate::work_engine::control::RuntimeControlGuard>,
) {
    use crate::subagent::work_store::WorkLiveGuard;
    use crate::work_engine::control::RuntimeControlGuard;
    if options.store.is_none() {
        return (None, None);
    }
    (
        Some(WorkLiveGuard::register(
            session_id,
            request.work_id,
            &request.run_id,
        )),
        RuntimeControlGuard::register(session_id, request.work_id, &request.run_id, cancel),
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
