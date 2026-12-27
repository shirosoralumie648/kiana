//! In-process projection builders on [`WorkEngine`] and reusable pure builders for
//! TUI and `kiana-server`.

use std::path::Path;

use kiana_ai::types::{AssistantContentBlock, Message, UserContent, UserContentBlock};
use kiana_resources::system_prompt::PromptMode;
use kiana_session_core::session_manager::SessionEntry;

use crate::approval_broker::{ApprovalStatus, fold_approvals, now_ms};
use crate::cockpit_projection::{ContextControlSelection, ContextXRay};
use crate::fleet::{AgentStatus, AgentTree, FleetTask};
use crate::receipt::workspace_fingerprint;
use crate::subagent::verify::EvidenceVerdict;
use crate::subagent::work::WorkTerminal;
use crate::subagent::work_store::WorkLifecycle;
use crate::work_d0::WorkUid;
use crate::work_d0::ledger::{RunTerminalOutcome, WorkLifecycleV3};
use crate::work_engine::{WorkEngine, WorkEngineError, WorkEngineRecord};
use crate::work_ops::CheckWorkReport;
use crate::workflow::WorkflowStatus;

use super::identity::{ClientOperatingMode, ExecutionIdentity, RelationSource};
use super::types::{
    AcceptanceEvidenceRow, AcceptanceProjection, AcceptanceReceiptLayer, AcceptanceRunLayer,
    AcceptanceSettlementLayer, AcceptanceVerificationLayer, ActivityProjection, CacheLedgerView,
    ContextBucketView, ContextItemView, ContextProjection, FleetAgentView, FleetProjection,
    FleetTaskView, GoalMustNotClause, PulseStatus, SystemPromptLayerView, TimelineEntryKind,
    TimelineEntryView, TimelineProjection, WorkerPill, WorkflowRunSummary,
};

mod acceptance;
mod background;
mod timeline;
pub use background::{BackgroundObservation, build_background_projection};
use timeline::timeline_entry_from_session;

impl WorkEngine {
    /// Builds a host-issued [`ExecutionIdentity`] for the current session without
    /// forging absent Work, Run, Agent, or Task identifiers.
    pub fn execution_identity(&self, space_id: Option<&str>) -> ExecutionIdentity {
        let session = self.session();
        let manager = session.session_manager();
        let mut identity = ExecutionIdentity::for_session(session.session_id());
        if let Some(space) = space_id {
            identity = identity.with_space_id(space);
        }
        if let Some(leaf) = manager.get_leaf_id() {
            identity = identity.with_branch_id(leaf);
        }
        let branch = manager.get_branch(None);
        if let Some(uid) = crate::work_context::active_work_uid_from_entries(&branch) {
            identity = identity.with_work_uid(uid);
        }
        identity
    }

    /// Produces a live [`FleetProjection`] directly in-process from the session's Fleet,
    /// shared task board, and live workflow runs.
    pub fn fleet_projection(
        &self,
        space_id: Option<&str>,
    ) -> Result<FleetProjection, WorkEngineError> {
        let identity = self.execution_identity(space_id);
        let fleet = self.fleet()?;
        let tree: Vec<_> = fleet
            .list()
            .into_iter()
            .filter(|branch| self.visible_in_conversation(branch.agent.work_uid.as_ref()))
            .collect();
        let tasks = self.fleet_list_tasks()?;
        let live_workflows = self.live_workflow_summaries();
        let workflow_runs = live_workflows
            .into_iter()
            .filter_map(|(run_id, status, graph_revision)| {
                let work = self.workflow_work_uid(&run_id).ok()?;
                self.visible_in_conversation(work.as_ref()).then(|| {
                    workflow_summary(run_id, work.map(|uid| uid.0), status, graph_revision)
                })
            })
            .collect();
        let mut projection = build_fleet_projection(identity, &tree, &tasks, workflow_runs);
        projection.sub_pm_supported = self.prompt_mode() == PromptMode::WorkMasterPm
            && self.session().durable_work_store().is_some();
        if projection.sub_pm_supported
            && let Some(uid) = &projection.identity.work_uid
        {
            let entries = self.session().session_manager().get_branch(None);
            for entry in entries.iter().rev() {
                let SessionEntry::Custom(custom) = entry else {
                    continue;
                };
                if custom.custom_type != crate::subagent::task_tool::SUB_PM_ENTRY
                    && custom.custom_type != crate::subagent::task_tool::PROJECT_ENTRY
                {
                    continue;
                }
                let Some(data) = &custom.data else { continue };
                if data["workUid"].as_str() == Some(uid.as_str())
                    && let Some(id) = data["leadSessionId"].as_str()
                    && !projection.sub_pm_children.iter().any(|old| old == id)
                {
                    projection.sub_pm_children.push(id.into());
                    if projection.sub_pm_children.len() == 24 {
                        break;
                    }
                }
            }
        }
        Ok(projection)
    }

    /// Produces a live [`ActivityProjection`] directly in-process from session state,
    /// Work focus, pending approvals, and active Fleet workers.
    pub async fn activity_projection(
        &self,
        space_id: Option<&str>,
    ) -> Result<ActivityProjection, WorkEngineError> {
        let session = self.session();
        let mut identity = self.execution_identity(space_id);
        let prompt_mode = session.prompt_mode();
        let mode = match prompt_mode {
            PromptMode::WorkMasterPm | PromptMode::WorkSubPm | PromptMode::IndependentVerifier => {
                ClientOperatingMode::Work
            }
            PromptMode::AgentPrecision => ClientOperatingMode::Agents,
        };
        let entries = session.session_manager().get_branch(None);
        let pending_approvals = fold_approvals(&entries, now_ms())
            .into_iter()
            .filter(|view| view.status == ApprovalStatus::Pending)
            .count() as u32;

        let active_uid = self.active_work_uid().await.ok().flatten();
        let mut active_goal = None;
        let mut active_phase = None;
        if let Some(uid) = &active_uid {
            identity = identity.with_work_uid(uid.as_str());
            if let Ok(record) = self.status_uid(uid).await {
                active_goal = record_objective(&record);
                active_phase = Some(record_lifecycle(&record).to_owned());
            }
        }

        let (active_workers, tokens_used, cost_usd, elapsed_ms) = match self.fleet() {
            Ok(fleet) => {
                let tree = fleet.list();
                let mut workers = Vec::new();
                let mut tokens = 0u64;
                let mut cost = 0.0f64;
                let mut max_elapsed = 0u64;
                collect_workers(
                    &tree,
                    &mut workers,
                    &mut tokens,
                    &mut cost,
                    &mut max_elapsed,
                );
                (workers, tokens, cost, max_elapsed)
            }
            Err(_) => (Vec::new(), 0, 0.0, 0),
        };

        let pulse = if pending_approvals > 0 {
            PulseStatus::WaitingApproval
        } else if session.is_streaming()
            || active_workers
                .iter()
                .any(|worker| worker.status == AgentStatus::Running)
        {
            PulseStatus::Executing
        } else if active_workers
            .iter()
            .any(|worker| matches!(worker.status, AgentStatus::Paused | AgentStatus::Pausing))
        {
            PulseStatus::Paused
        } else {
            PulseStatus::Idle
        };

        Ok(ActivityProjection {
            identity,
            mode,
            prompt_mode: format!("{prompt_mode:?}"),
            pulse,
            active_work_uid: active_uid.map(|uid| uid.0),
            active_goal,
            active_phase,
            exec_cells: Vec::new(),
            pending_approvals,
            active_workers,
            tokens_used,
            cache_hit_ratio: 0.0,
            cost_usd,
            elapsed_ms,
            workspace_revision: 0,
            incomplete: false,
        })
    }

    /// Produces an ordered [`TimelineProjection`] directly in-process from the current
    /// session branch.
    pub fn timeline_projection(
        &self,
        space_id: Option<&str>,
        limit: usize,
    ) -> Result<TimelineProjection, WorkEngineError> {
        let session = self.session();
        let base_identity = self.execution_identity(space_id);
        let manager = session.session_manager();
        let branch = manager.get_branch(None);
        let cursor = manager.get_leaf_id().map(str::to_owned);
        let mut entries = Vec::new();
        // A marker outside the returned window still owns later messages.
        // Never stamp older entries with the focus at the current branch tip.
        let start = if limit == 0 {
            0
        } else {
            branch.len().saturating_sub(limit)
        };
        let mut historical = base_identity.clone();
        historical.work_uid = None;
        let mappings: std::collections::BTreeSet<_> = session
            .branch_checkpoint_mappings()
            .into_iter()
            .map(|mapping| mapping.turn_entry_id)
            .collect();
        for (index, entry) in branch.iter().enumerate() {
            if crate::work_context::focus_work_id(entry).is_some() {
                historical.work_uid = crate::work_context::focus_work_uid(entry).map(str::to_owned);
            }
            if index >= start
                && let Some(mut view) = timeline_entry_from_session(entry, &historical)
            {
                if view.kind == TimelineEntryKind::UserTurn && mappings.contains(&view.id) {
                    view.identity.checkpoint_id = Some(view.id.clone());
                }
                entries.push(view);
            }
        }
        Ok(TimelineProjection {
            identity: base_identity,
            workspace_revision: 0,
            entries,
            cursor,
            incomplete: start != 0,
        })
    }
}

/// Pure builder for [`FleetProjection`] reusable by both `WorkEngine` and `kiana-server`.
pub fn build_fleet_projection(
    identity: ExecutionIdentity,
    tree: &[AgentTree],
    tasks: &[FleetTask],
    workflow_runs: Vec<WorkflowRunSummary>,
) -> FleetProjection {
    let mut total_tokens = 0u64;
    let mut total_cost_usd = 0.0f64;
    let mut active_count = 0usize;
    let agents = tree
        .iter()
        .map(|branch| {
            convert_agent_tree(
                branch,
                &mut total_tokens,
                &mut total_cost_usd,
                &mut active_count,
            )
        })
        .collect();
    let tasks = tasks
        .iter()
        .map(|task| FleetTaskView {
            id: task.spec.id.clone(),
            description: task.spec.description.clone(),
            owner: task.owner.map(|id| id.to_string()),
            completed: task.completed,
            note: task.note.clone(),
            depends_on: task.spec.depends_on.clone(),
            write_scope: task.spec.write_scope.clone(),
        })
        .collect();
    FleetProjection {
        identity,
        agents,
        tasks,
        workflow_runs,
        total_tokens,
        total_cost_usd,
        active_count,
        sub_pm_supported: false,
        sub_pm_children: Vec::new(),
    }
}

/// Pure builder for [`ContextProjection`] from an optional [`ContextXRay`], raw prompt layers,
/// and current [`ContextControlSelection`].
pub fn build_context_projection(
    identity: ExecutionIdentity,
    xray: Option<&ContextXRay>,
    raw_prompts: Option<&[String; 7]>,
    controls: &ContextControlSelection,
) -> ContextProjection {
    let pinned_files: Vec<String> = controls.pins.iter().cloned().collect();
    let excluded_memory: Vec<String> = controls.excluded_memory.iter().cloned().collect();
    let Some(xray) = xray else {
        return ContextProjection {
            identity,
            context_revision: 0,
            available: false,
            window_limit: 0,
            total_tokens: 0,
            cache_hit_ratio: 0.0,
            buckets: ["rules", "plan", "memory", "files", "history"]
                .into_iter()
                .map(|kind| ContextBucketView {
                    kind: kind.to_owned(),
                    tokens: 0,
                    items: Vec::new(),
                })
                .collect(),
            system_prompt_layers: (0..7)
                .map(|index| SystemPromptLayerView {
                    layer: index + 1,
                    cache: if index < 3 {
                        "CACHED_PREFIX".to_owned()
                    } else {
                        "DYNAMIC_SUFFIX".to_owned()
                    },
                    tokens: 0,
                    sections: Vec::new(),
                    raw_prompt: None,
                })
                .collect(),
            cache_ledger: None,
            pinned_files,
            excluded_memory,
        };
    };
    let buckets = xray
        .buckets
        .iter()
        .map(|bucket| ContextBucketView {
            kind: bucket.kind.to_owned(),
            tokens: bucket.tokens,
            items: bucket
                .items
                .iter()
                .map(|item| ContextItemView {
                    id: item.id.clone(),
                    path: item.path.clone(),
                    tokens: item.tokens,
                    scope: item.scope.map(str::to_owned),
                    stale: item.stale,
                    pinned: item.pinned,
                    excludable: item.excludable,
                })
                .collect(),
        })
        .collect();
    let system_prompt_layers = xray
        .system_prompt_layers
        .iter()
        .enumerate()
        .map(|(index, layer)| SystemPromptLayerView {
            layer: layer.layer,
            cache: layer.cache.to_owned(),
            tokens: layer.tokens,
            sections: layer.sections.clone(),
            raw_prompt: raw_prompts.and_then(|prompts| {
                let text = prompts[index].as_str();
                (!text.is_empty()).then(|| text.to_owned())
            }),
        })
        .collect();
    ContextProjection {
        identity,
        context_revision: xray.context_revision,
        available: true,
        window_limit: xray.window_limit,
        total_tokens: xray.total_tokens,
        cache_hit_ratio: xray.cache_hit_ratio,
        buckets,
        system_prompt_layers,
        cache_ledger: xray.cache_ledger.map(CacheLedgerView::from),
        pinned_files,
        excluded_memory,
    }
}

fn convert_agent_tree(
    branch: &AgentTree,
    total_tokens: &mut u64,
    total_cost_usd: &mut f64,
    active_count: &mut usize,
) -> FleetAgentView {
    let agent = &branch.agent;
    *total_tokens = total_tokens.saturating_add(agent.tokens);
    *total_cost_usd += agent.cost_usd;
    if !agent.status.is_terminal() {
        *active_count += 1;
    }
    let children = branch
        .children
        .iter()
        .map(|child| convert_agent_tree(child, total_tokens, total_cost_usd, active_count))
        .collect();
    FleetAgentView {
        agent_id: agent.agent_id.to_string(),
        parent_id: agent.parent_id.map(|id| id.to_string()),
        role: agent.role.clone(),
        model: agent.model.clone(),
        effective_thinking: agent.effective_thinking.clone(),
        worktree: agent.worktree.clone(),
        status: agent.status,
        current_tool: agent.current_tool.clone(),
        elapsed_ms: agent.elapsed_ms,
        tokens: agent.tokens,
        cost_usd: agent.cost_usd,
        needs_approval: agent.needs_approval,
        agent_revision: agent.agent_revision,
        children,
    }
}

fn collect_workers(
    tree: &[AgentTree],
    workers: &mut Vec<WorkerPill>,
    tokens: &mut u64,
    cost: &mut f64,
    max_elapsed: &mut u64,
) {
    for branch in tree {
        let agent = &branch.agent;
        *tokens = tokens.saturating_add(agent.tokens);
        *cost += agent.cost_usd;
        *max_elapsed = (*max_elapsed).max(agent.elapsed_ms);
        if !agent.status.is_terminal() {
            workers.push(WorkerPill {
                agent_id: agent.agent_id.to_string(),
                role: agent.role.clone(),
                status: agent.status,
                current_tool: agent.current_tool.clone(),
                elapsed_ms: agent.elapsed_ms,
            });
        }
        collect_workers(&branch.children, workers, tokens, cost, max_elapsed);
    }
}

fn workflow_summary(
    run_id: String,
    work_uid: Option<String>,
    status: WorkflowStatus,
    graph_revision: u64,
) -> WorkflowRunSummary {
    let (status_str, node_id, message, outcome) = match status {
        WorkflowStatus::Ready => ("ready", None, None, None),
        WorkflowStatus::Running { node_id } => ("running", Some(node_id), None, None),
        WorkflowStatus::Paused => ("paused", None, None, None),
        WorkflowStatus::AwaitingHuman(gate) => (
            "awaiting_human",
            Some(gate.node_id),
            Some(gate.prompt),
            None,
        ),
        WorkflowStatus::Failed { node_id, message } => {
            ("failed", Some(node_id), Some(message), None)
        }
        WorkflowStatus::Finished { outcome, .. } => (
            "finished",
            None,
            None,
            Some(match outcome {
                crate::workflow::Outcome::Passed => "passed".to_owned(),
                crate::workflow::Outcome::Failed => "failed".to_owned(),
            }),
        ),
    };
    WorkflowRunSummary {
        run_id,
        work_uid,
        status: status_str.to_owned(),
        node_id,
        message,
        outcome,
        graph_revision,
    }
}

fn record_lifecycle(record: &WorkEngineRecord) -> &'static str {
    if let Some(current) = &record.current {
        current.lifecycle.as_str()
    } else if let Some(legacy) = &record.legacy {
        legacy.state.as_str()
    } else {
        "open"
    }
}

fn record_objective(record: &WorkEngineRecord) -> Option<String> {
    record
        .current
        .as_ref()
        .and_then(|w| w.control.objective.clone())
        .or_else(|| {
            record
                .legacy
                .as_ref()
                .and_then(|w| w.control.objective.clone())
        })
        .or_else(|| record.legacy.as_ref().map(|w| w.objective.clone()))
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}
