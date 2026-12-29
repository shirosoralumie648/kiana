//! Owner-scoped workflow diagnostics. This is an observation of dispatch,
//! never a source of authority, a claim of success or a verification receipt.

use super::{AgentId, AgentSnapshot, AgentStatus, Fleet, FleetContext};
use crate::subagent::SubagentStopReason;
use crate::work_d0::WorkUid;
use serde::{Deserialize, Serialize};

const MAX_WORKERS: usize = 32;

tokio::task_local! {
    static NODE: Dispatch;
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Dispatch {
    run_id: String,
    node_id: String,
    revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operation_id: Option<String>,
}

/// Scope the future, not the thread. Interleaved runs on the same LocalSet
/// must never inherit one another's identity. A nested node overrides its parent.
pub(crate) async fn within_node<T>(
    run_id: &str,
    node_id: &str,
    revision: u64,
    step: impl Future<Output = T>,
) -> T {
    NODE.scope(
        Dispatch {
            run_id: run_id.into(),
            node_id: node_id.into(),
            revision,
            operation_id: crate::workflow::current_workflow_operation_id(),
        },
        step,
    )
    .await
}

/// A bounded history of local allocation decisions. Amounts are USD estimates.
#[derive(Debug, Default, Clone, PartialEq, Deserialize, Serialize)]
pub struct ProviderActivity {
    pub admitted: u64,
    pub declined: u64,
    pub settled: u64,
    pub committed_usd: f64,
    pub recent: Vec<RequestActivity>,
}

/// One request authorization. A reservation does not imply a successful send.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct RequestActivity {
    pub sequence: u64,
    pub at_ms: u64,
    pub estimate_usd: f64,
    pub available_usd: f64,
    pub state: RequestState,
    pub settled_usd: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestState {
    Reserved,
    Declined,
    Settled,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Binding {
    origin: Dispatch,
    dispatched_at_ms: u64,
    #[serde(default)]
    resolved_model: Option<String>,
    pub(super) stop_reason: Option<SubagentStopReason>,
    pub(super) requests: Option<ProviderActivity>,
}

impl Binding {
    pub(super) fn current() -> Option<Self> {
        NODE.try_with(|origin| Self {
            origin: origin.clone(),
            dispatched_at_ms: crate::approval_broker::now_ms(),
            resolved_model: None,
            stop_reason: None,
            requests: None,
        })
        .ok()
    }
}

impl FleetContext {
    /// The configured model may be an expression containing private input.
    /// Display only the catalog identity that the native executor resolved.
    pub(super) fn note_model(&self, model: &kiana_ai::types::Model) {
        let mut state = self.entry.state.borrow_mut();
        if state.generation == self.generation
            && let Some(binding) = &mut state.binding
        {
            binding.resolved_model = catalog_label(&model.provider, &model.id);
        }
    }

    pub(super) fn note_stop(&self, reason: Option<SubagentStopReason>) {
        let mut state = self.entry.state.borrow_mut();
        let current = state.generation == self.generation;
        if current && let Some(binding) = &mut state.binding {
            binding.stop_reason = reason;
        }
        #[cfg(feature = "eval-review")]
        let id = current.then_some(state.id);
        #[cfg(feature = "eval-review")]
        drop(state);
        #[cfg(feature = "eval-review")]
        if let Some(id) = id
            && let Some(fleet) = self.fleet.upgrade()
        {
            fleet.executor.review_trial_note_stop(id, reason);
        }
    }
}

/// A workflow worker without prompts, results, tool arguments, or local paths.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorkerActivity {
    pub node_id: String,
    pub graph_revision: u64,
    pub agent_id: String,
    pub role: String,
    pub model: String,
    pub status: AgentStatus,
    pub dispatched_at_ms: u64,
    pub elapsed_ms: u64,
    pub tokens: u64,
    pub cost_usd: f64,
    pub limit_usd: Option<f64>,
    pub needs_approval: bool,
    pub stop_reason: Option<&'static str>,
    pub requests: Option<ProviderActivity>,
}

/// Worker history for a single authorized run. Older attempts remain
/// distinguishable after replay by their own agent IDs and timestamps.
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct WorkflowActivity {
    pub total: usize,
    pub workers: Vec<WorkerActivity>,
}

impl Fleet {
    pub(super) fn requests(&self, agent: AgentId) -> Option<ProviderActivity> {
        self.0.executor.provider_activity(agent)
    }

    /// An exact, unique match against the admission binding and owning Work.
    pub(crate) fn completed_workflow_agent(
        &self,
        run: &str,
        node: &str,
        operation: &str,
        work: Option<&WorkUid>,
    ) -> Option<AgentId> {
        let entries = self.0.entries.borrow();
        let mut attempts = entries.values().filter_map(|entry| {
            let state = entry.state.borrow();
            let binding = state.binding.as_ref()?;
            (binding.matches(run, work, state.request.work_uid.as_ref())
                && binding.origin.node_id == node
                && binding.origin.operation_id.as_deref() == Some(operation))
            .then_some((state.id, state.status))
        });
        let (id, status) = attempts.next()?;
        (status == AgentStatus::Completed && attempts.next().is_none()).then_some(id)
    }

    /// Read the native dispatch bindings for a run the caller has authorized.
    /// No other runs are inferred from roles, timestamps or matching tasks.
    pub fn workflow_activity(&self, run: &str, work: Option<&WorkUid>) -> WorkflowActivity {
        let entries = self.0.entries.borrow();
        WorkflowActivity::recent(entries.values().filter_map(|entry| {
            let state = entry.state.borrow();
            let binding = state.binding.as_ref()?;
            if !binding.matches(run, work, state.request.work_uid.as_ref()) {
                return None;
            }
            let requests = self.requests(state.id).or_else(|| binding.requests.clone());
            Some(binding.project(
                entry.snapshot(),
                state.prepared.config.max_budget_usd,
                requests,
            ))
        }))
    }
}

impl WorkflowActivity {
    pub(super) fn recent(rows: impl Iterator<Item = WorkerActivity>) -> Self {
        let mut workers: Vec<_> = rows.collect();
        workers.sort_by(|a, b| {
            a.dispatched_at_ms
                .cmp(&b.dispatched_at_ms)
                .then_with(|| a.agent_id.cmp(&b.agent_id))
        });
        let total = workers.len();
        workers.drain(..total.saturating_sub(MAX_WORKERS));
        Self { total, workers }
    }
}

impl Binding {
    pub(super) fn matches(
        &self,
        run: &str,
        expected: Option<&WorkUid>,
        owner: Option<&WorkUid>,
    ) -> bool {
        self.origin.run_id == run && expected == owner
    }

    pub(super) fn project(
        &self,
        agent: AgentSnapshot,
        limit_usd: Option<f64>,
        requests: Option<ProviderActivity>,
    ) -> WorkerActivity {
        let reason = if agent.status == AgentStatus::Failed
            && requests.as_ref().is_some_and(|stats| {
                stats
                    .recent
                    .last()
                    .is_some_and(|r| r.state == RequestState::Declined)
            }) {
            Some("budget_declined")
        } else {
            self.stop_reason.map(|reason| reason.as_str())
        };
        WorkerActivity {
            node_id: self.origin.node_id.clone(),
            graph_revision: self.origin.revision,
            agent_id: agent.agent_id.to_string(),
            role: agent.role,
            model: self.resolved_model.clone().unwrap_or_else(|| "—".into()),
            status: agent.status,
            dispatched_at_ms: self.dispatched_at_ms,
            elapsed_ms: agent.elapsed_ms,
            tokens: agent.tokens,
            cost_usd: agent.cost_usd,
            limit_usd,
            needs_approval: agent.needs_approval,
            stop_reason: reason,
            requests,
        }
    }
}

fn catalog_label(provider: &str, id: &str) -> Option<String> {
    fn valid(segment: &str) -> bool {
        !matches!(segment, "" | "." | "..")
            && segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:+".contains(&b))
    }
    (provider.len() <= 64 && id.len() <= 192 && valid(provider) && id.split('/').all(valid))
        .then(|| format!("{provider}/{id}"))
}

#[cfg(test)]
mod tests {
    use super::catalog_label;

    #[test]
    fn labels_only_allow_bounded_catalog_identifiers() {
        assert_eq!(
            catalog_label("opencode-go", "glm-5.3").as_deref(),
            Some("opencode-go/glm-5.3")
        );
        assert!(catalog_label("proxy", "vendor/model:free").is_some());
        for raw in [
            "../file",
            "/tmp/private",
            "https://example.com/?key=value",
            "line\nnext",
            "",
        ] {
            assert!(catalog_label("proxy", raw).is_none());
            assert!(catalog_label(raw, "model").is_none());
        }
    }
}
