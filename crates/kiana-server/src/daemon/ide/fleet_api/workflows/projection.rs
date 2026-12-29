//! Read-only views shared by live execution, restored checkpoints and progress events.

use super::*;

impl Workflows {
    pub(super) async fn selected_id(
        &self,
        state: &State,
        id: &str,
    ) -> Result<Option<String>, IdeError> {
        if state.engine.on_pm_home() {
            return Ok(None);
        }
        let work = state.engine.active_work_uid().await.map_err(engine_error)?;
        // The original, explicit WorkStart API can start a Work without
        // changing the foreground. Preserve that caller's handle only.
        if work.is_none()
            && let Some(run_id) = self.explicit_projects.borrow().get(id)
        {
            return Ok(Some(run_id.clone()));
        }
        state
            .engine
            .latest_workflow_run(id, work.as_ref())
            .map_err(engine_error)
    }

    pub(super) async fn document_run(
        &self,
        state: &State,
        id: &str,
    ) -> Result<(Value, Value), IdeError> {
        let Some(run_id) = self.selected_id(state, id).await? else {
            return Ok((Value::Null, Value::Null));
        };
        if let Some(run) = self.runs.borrow().get(&run_id) {
            // Attach diagnostic detail only on the owning conversation's
            // authorized read. The Space-wide progress feed omits it.
            let mut view = run.view()?;
            view["activity"] = json!(
                state
                    .fleet
                    .workflow_activity(&run_id, run.work_uid.as_ref())
            );
            return Ok((view, run.engine.definition().as_value().clone()));
        }
        let inspection = state
            .engine
            .inspect_workflow(&run_id)
            .map_err(engine_error)?;
        let graph = inspection.snapshot.definition.as_value().clone();
        let activity = json!(inspection.activity);
        let mut view = RunView::recorded(inspection).render(&self.store);
        view["activity"] = activity;
        Ok((view, graph))
    }
}

impl Run {
    pub(super) fn new(
        id: String,
        engine: WorkflowRun,
        work_uid: Option<WorkUid>,
        project: Option<WorkProject>,
        checkpoints: WorkflowCheckpointStore,
    ) -> Self {
        Self {
            id,
            work_uid,
            project,
            engine,
            checkpoints,
            driving: Cell::new(false),
            failure: RefCell::default(),
            published: RefCell::default(),
        }
    }

    pub(super) fn view(&self) -> Result<Value, IdeError> {
        let (engine_status, pause_id) = self.engine.status_and_pause().map_err(workflow_error)?;
        let status = if self.engine.cancellation_token().is_cancelled() {
            WorkflowStatus::Failed {
                node_id: self.id.clone(),
                message: "workflow run cancelled".into(),
            }
        } else if let Some(error) = self.failure.borrow().as_ref() {
            WorkflowStatus::Failed {
                node_id: self.id.clone(),
                message: error.clone(),
            }
        } else if self.driving.get() && self.work_uid.is_some() && terminal(&engine_status) {
            // A finished graph can still be writing its signed terminal to
            // the Work ledger. Do not race clients into reading the old tip.
            WorkflowStatus::Running {
                node_id: self.id.clone(),
            }
        } else {
            engine_status
        };
        Ok(RunView {
            id: self.id.clone(),
            work_uid: self.work_uid.clone(),
            status,
            definition: self.engine.definition().clone(),
            graph_revision: self.engine.graph_revision(),
            pause_requested: pause_id.is_some(),
            pause_id,
            strategy: self.project.as_ref().map(WorkProject::strategy),
            reviews: self.engine.reviews(),
            budget: self
                .project
                .as_ref()
                .and_then(|project| project.budget().ok()),
        }
        .render(&self.checkpoints))
    }

    pub(super) fn project(&self, workflow: &str, feed: &SpaceFeed) -> Result<Value, IdeError> {
        let view = self.view()?;
        let mut published = self.published.borrow_mut();
        if published.as_ref() != Some(&view) {
            // The feed is Space-wide. An authenticated read of the owning
            // conversation is required for reviewer text, gate prompts and errors.
            let mut progress = view.clone();
            if let Some(fields) = progress.as_object_mut() {
                fields.remove("reviews");
                fields.insert("message".into(), Value::Null);
            }
            feed.publish(
                EventChannel::Durable,
                "workflow.node_updated",
                json!({
                    "workflow_id": workflow, "node_id": view["node_id"], "run": progress,
                }),
            );
            *published = Some(view.clone());
        }
        Ok(view)
    }
}

pub(super) fn terminal(status: &WorkflowStatus) -> bool {
    matches!(
        status,
        WorkflowStatus::Finished { .. } | WorkflowStatus::Failed { .. }
    )
}

struct RunView {
    id: String,
    work_uid: Option<WorkUid>,
    status: WorkflowStatus,
    definition: WorkflowDefinition,
    graph_revision: u64,
    pause_requested: bool,
    pause_id: Option<String>,
    budget: Option<WorkBudgetStatus>,
    strategy: Option<WorkStrategy>,
    reviews: Vec<FleetReview>,
}

impl RunView {
    fn recorded(saved: WorkflowInspection) -> Self {
        let status = match saved.snapshot.status {
            // Inspecting old checkpoints does not dispatch work. The user
            // explicitly resumes if more execution is needed.
            WorkflowStatus::Running { .. } | WorkflowStatus::Ready => WorkflowStatus::Paused,
            status => status,
        };
        Self {
            id: saved.run_id,
            work_uid: saved.work_uid,
            pause_requested: saved.snapshot.pause_id.is_some(),
            pause_id: saved.snapshot.pause_id,
            status,
            definition: saved.snapshot.definition,
            graph_revision: saved.snapshot.graph_revision,
            budget: saved.budget,
            strategy: saved.strategy,
            reviews: saved.snapshot.reviews,
        }
    }
    fn render(self, store: &WorkflowCheckpointStore) -> Value {
        let (status, node_id, message, outcome) = status_fields(self.status);
        let definition = self.definition;
        let checkpoints = store.load_run(&self.id).unwrap_or_default();
        let failed_checkpoint = if outcome == Some(Outcome::Failed) {
            // A terminal failure still saves its checkpoint so the node can
            // be replayed. The previous links distinguish it from upstream nodes.
            let predecessors: BTreeSet<_> = checkpoints
                .values()
                .filter_map(|checkpoint| checkpoint.artifact["previous"].as_str())
                .collect();
            let mut leaves = checkpoints
                .keys()
                .map(String::as_str)
                .filter(|id| !predecessors.contains(id));
            leaves.next().filter(|_| leaves.next().is_none())
        } else {
            None
        };
        let nodes = definition.as_value()["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|node| node["id"].as_str())
            .map(|id| {
                let state = if node_id.as_deref() == Some(id) {
                    status
                } else if failed_checkpoint == Some(id) {
                    "failed"
                } else if checkpoints.contains_key(id) {
                    "passed"
                } else {
                    "pending"
                };
                json!({"id": id, "status": state})
            })
            .collect::<Vec<_>>();
        let budget = self.budget.map(|budget| {
            json!({
                "limit_usd": budget.limit_usd, "spent_usd": budget.spent_usd,
                "reserved_usd": budget.reserved_usd, "warning": budget.warning,
            })
        });
        json!({
            "run_id": self.id, "work_uid": self.work_uid,
            "graph_revision": self.graph_revision, "status": status,
            "node_id": node_id, "message": message, "outcome": outcome, "nodes": nodes,
            "pause_requested": self.pause_requested, "pause_id": self.pause_id, "budget": budget, "strategy":self.strategy,
            "reviews": self.reviews, "review_count": self.reviews.len(),
        })
    }
}

pub(super) fn status_fields(
    status: WorkflowStatus,
) -> (
    &'static str,
    Option<String>,
    Option<String>,
    Option<Outcome>,
) {
    match status {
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
        WorkflowStatus::Finished { outcome, .. } => ("finished", None, None, Some(outcome)),
    }
}
