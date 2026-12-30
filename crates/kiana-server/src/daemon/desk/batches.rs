//! Optional, local and user-confirmed. A single-use confirmation is bound
//! to one reviewed batch or to the unanswered question the user opened.
//! Neither the browser nor the model selects a path, tool, session or policy.

use super::*;
use kiana_session::personal_home::portfolio::{BatchStep, ProjectQuestion, ProjectReply};
use serde::Deserialize;
use std::time::Instant;

/// Installed only by an application launched with explicit project directories.
/// The host owns the directory handles and runs normal receiving sessions.
#[allow(
    clippy::double_must_use,
    reason = "async_trait annotates the generated futures"
)]
#[async_trait::async_trait(?Send)]
pub trait DeskExecutor {
    fn projects(&self) -> Vec<String>;
    /// Resolve a local terminal comparison through the same project bindings.
    /// Never serialize host paths or treat a client label as a directory.
    fn comparison_project(&self, _alias: &str) -> Option<std::path::PathBuf> {
        None
    }
    /// Hosts without a card execution grant may still offer queue-only review.
    fn dispatch_policy(&self, _alias: &str, _sources: &[String]) -> Option<DispatchPolicy> {
        None
    }
    fn launch_dispatch(&self, _id: &str, _key: &str, _policy: &DispatchPolicy) -> bool {
        false
    }
    /// Hosts explicitly advertise whether they can bind a selected model.
    fn supports_model_dispatch(&self) -> bool {
        false
    }
    /// Hosts must opt in to launching a model-bound reviewed card.
    fn launch_dispatch_with_model(
        &self,
        _id: &str,
        _key: &str,
        _policy: &DispatchPolicy,
        _model: &DispatchModel,
    ) -> bool {
        false
    }
    async fn report_site(&self, alias: &str) -> bool;
    async fn project_reply(&self, _id: &str, _alias: &str) -> Option<ProjectReply> {
        None
    }
    fn review(&self, ids: &[String]) -> Option<Vec<BatchStep>>;
    async fn execute(&self, ids: &[String], plan: &[BatchStep]) -> bool;
    async fn question(&self, id: &str, alias: &str) -> Option<ProjectQuestion>;
    async fn answer(&self, id: &str, alias: &str, key: &str, answer: &str) -> bool;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    revision: u64,
    ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    token: String,
    answer: Option<String>,
}

enum Action {
    Batch(Vec<BatchStep>),
    Decision { project: String, key: String },
}

struct Reviewed {
    preview: Preview,
    token: String,
    action: Action,
    at: Instant,
}

#[derive(Default)]
pub(super) struct Batch {
    reviewed: Option<Reviewed>,
    running: Vec<String>,
    completed: Option<bool>,
    pub(super) task: Option<JoinHandle<()>>,
}

impl Desk {
    pub(super) fn batch_status(&self) -> Value {
        let Some(exec) = &self.executor else {
            return Value::Null;
        };
        let batch = self.batch.borrow();
        json!({"projects":exec.projects(),"running":batch.running,"completed":batch.completed})
    }

    fn available(&self, revision: u64) -> bool {
        !self.shutdown.is_cancelled()
            && self.session.on_pm_home()
            && self.conversation.borrow().idle_at(revision)
            && self.batch.borrow().running.is_empty()
    }

    // Explicit local action, separate from polling and model tools. The
    // executor pins directory identity and rechecks the ledger after Git.
    pub(super) async fn report_site(&self, bytes: &[u8]) -> Response<ServerBody> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Request {
            revision: u64,
            project: String,
        }
        let Some(exec) = &self.executor else {
            return disabled();
        };
        let Ok(request) = serde_json::from_slice::<Request>(bytes) else {
            return invalid();
        };
        if !exec.projects().contains(&request.project) {
            return text_response(StatusCode::FORBIDDEN, "project unavailable");
        }
        let Ok(_permit) = self.question_read.try_acquire() else {
            return stale();
        };
        if !self.available(request.revision) {
            return stale();
        }
        let query =
            tokio::time::timeout(Duration::from_secs(30), exec.report_site(&request.project));
        if !matches!(query.await, Ok(true)) {
            return stale();
        }
        self.conversation.borrow_mut().client_changed();
        json_status(StatusCode::OK, &json!({"ok":true}))
    }

    /// Read an accepted worker's reply only on explicit local request. No
    /// project text is appended to polling responses or future model turns.
    pub(super) async fn project_result(&self, bytes: &[u8]) -> Response<ServerBody> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields, rename_all = "camelCase")]
        struct Request {
            revision: u64,
            id: String,
            run_id: String,
        }
        let Some(exec) = &self.executor else {
            return disabled();
        };
        let Ok(request) = serde_json::from_slice::<Request>(bytes) else {
            return invalid();
        };
        if Uuid::parse_str(&request.id).is_err()
            || request.run_id.is_empty()
            || request.run_id.len() > 128
        {
            return invalid();
        }
        let Ok(_permit) = self.question_read.try_acquire() else {
            return stale();
        };
        let current = || {
            if !self.available(request.revision) {
                return None;
            }
            let view = self.session.desk_overview().ok()?;
            view["tickets"]
                .as_array()?
                .iter()
                .find(|row| {
                    row["id"] == request.id
                        && row["state"] == "accepted"
                        && row["outdated"] == false
                        && row["receipt"]["runId"] == request.run_id
                })
                .cloned()
        };
        let Some(row) = current() else { return stale() };
        let Some(project) = row["project"].as_str() else {
            return stale();
        };
        if !exec.projects().iter().any(|p| p == project) {
            return stale();
        }
        let query = tokio::time::timeout(
            Duration::from_secs(30),
            exec.project_reply(&request.id, project),
        );
        let Ok(Some(reply)) = query.await else {
            return stale();
        };
        let prior = &row["receipt"];
        if reply.id != request.id
            || reply.project != project
            || reply.run_id != request.run_id
            || prior["workId"] != reply.work_id
            || prior["workUid"] != reply.work_uid
            || prior["progress"]["revision"] != reply.revision
            || current().as_ref() != Some(&row)
        {
            return stale();
        }
        json_status(StatusCode::OK, &json!(reply))
    }

    pub(super) fn review_batch(&self, bytes: &[u8]) -> Response<ServerBody> {
        let Some(exec) = &self.executor else {
            return disabled();
        };
        let Ok(preview) = serde_json::from_slice::<Preview>(bytes) else {
            return invalid();
        };
        if !(1..=4).contains(&preview.ids.len())
            || preview.ids.iter().any(|id| Uuid::parse_str(id).is_err())
        {
            return invalid();
        }
        if !self.available(preview.revision) {
            return stale();
        }
        let Some(plan) = exec.review(&preview.ids) else {
            return stale();
        };
        let Ok(view) = self.session.desk_overview() else {
            return stale();
        };
        let Some(rows) = view["tickets"].as_array() else {
            return stale();
        };
        let mut jobs = Vec::new();
        for (id, step) in preview.ids.iter().zip(&plan) {
            let Some(row) = rows
                .iter()
                .find(|t| t["id"] == *id && t["project"] == step.project)
            else {
                return stale();
            };
            jobs.push(json!({
                "id":id, "wave":step.wave, "project":step.project, "objective":row["objective"],
                "checks":row["checks"], "charter":view["charters"].get(&step.project),
                "sourceProjects":step.source_projects,
            }));
        }
        // The visible goals and checks must come from the same review.
        if jobs.len() != preview.ids.len() || exec.review(&preview.ids).as_ref() != Some(&plan) {
            return stale();
        }
        let token = Uuid::new_v4().to_string();
        let reply = json_status(StatusCode::OK, &json!({"token":token,"jobs":jobs}));
        self.batch.borrow_mut().reviewed = Some(Reviewed {
            preview,
            token,
            action: Action::Batch(plan),
            at: Instant::now(),
        });
        reply
    }

    /// Open only on explicit request. Never persist the question in the
    /// personal conversation, its polling response or the approval record.
    pub(super) async fn review_question(&self, bytes: &[u8]) -> Response<ServerBody> {
        let Some(exec) = &self.executor else {
            return disabled();
        };
        let Ok(preview) = serde_json::from_slice::<Preview>(bytes) else {
            return invalid();
        };
        let [id] = preview.ids.as_slice() else {
            return invalid();
        };
        if Uuid::parse_str(id).is_err() {
            return invalid();
        }
        let Ok(_permit) = self.question_read.try_acquire() else {
            return stale();
        };
        if !self.available(preview.revision) {
            return stale();
        }
        let Some((project, job)) = self.decision_job(id) else {
            return stale();
        };
        if !exec.projects().contains(&project) {
            return stale();
        }
        self.batch.borrow_mut().reviewed = None;
        let query = tokio::time::timeout(Duration::from_secs(30), exec.question(id, &project));
        let Ok(Some(question)) = query.await else {
            return stale();
        };
        if question.id != *id
            || question.project != project
            || !self.available(preview.revision)
            || self.batch.borrow().reviewed.is_some()
            || self.decision_job(id).as_ref().map(|(_, current)| current) != Some(&job)
        {
            return stale();
        }
        let token = Uuid::new_v4().to_string();
        let reply = json_status(
            StatusCode::OK,
            &json!({
                "token":token, "jobs":[job], "question":question.question
            }),
        );
        self.batch.borrow_mut().reviewed = Some(Reviewed {
            preview,
            token,
            action: Action::Decision {
                project,
                key: question.key,
            },
            at: Instant::now(),
        });
        reply
    }

    fn decision_job(&self, id: &str) -> Option<(String, Value)> {
        let view = self.session.desk_overview().ok()?;
        let row = view["tickets"].as_array()?.iter().find(|row| {
            row["id"] == id
                && row["state"] == "needs_review"
                && row["outdated"] == false
                && row["receipt"]["progress"]["escalated"] == true
                && row["receipt"]["runId"].is_null()
                && row["waitingFor"].as_array().is_some_and(Vec::is_empty)
        })?;
        let project = row["project"].as_str()?;
        let job = json!({
            "id":id, "project":project, "objective":row["objective"], "checks":row["checks"],
            "charter":view["charters"].get(project), "updatedAtMs":row["updatedAtMs"],
            "sourceProjects":row["sourceProjects"]
        });
        Some((project.to_owned(), job))
    }

    pub(super) fn confirm_batch(
        self: &Rc<Self>,
        bytes: &[u8],
        decision: bool,
    ) -> Response<ServerBody> {
        let Some(exec) = self.executor.clone() else {
            return disabled();
        };
        let Ok(confirm) = serde_json::from_slice::<Confirm>(bytes) else {
            return invalid();
        };
        if decision != confirm.answer.is_some()
            || confirm.answer.as_ref().is_some_and(|s| {
                s.trim().is_empty() || s.len() > 768 || s.chars().any(char::is_control)
            })
        {
            return invalid();
        }
        let review = {
            let mut batch = self.batch.borrow_mut();
            if !batch.reviewed.as_ref().is_some_and(|r| {
                constant_time_eq(&r.token, &confirm.token)
                    && decision == matches!(r.action, Action::Decision { .. })
            }) {
                return stale();
            }
            batch.reviewed.take().expect("matched preview")
        };
        let ids = review.preview.ids;
        if !self.available(review.preview.revision)
            || review.at.elapsed() > Duration::from_secs(120)
            || match &review.action {
                Action::Batch(plan) => exec.review(&ids).as_ref() != Some(plan),
                Action::Decision { project, .. } => self
                    .decision_job(&ids[0])
                    .is_none_or(|(current, _)| &current != project),
            }
        {
            return stale();
        }
        let desk = self.clone();
        let mut batch = self.batch.borrow_mut();
        batch.completed = None;
        batch.running = ids.clone();
        batch.task = Some(tokio::task::spawn_local(async move {
            let result = tokio::select! {
                biased;
                () = desk.shutdown.cancelled() => false,
                verified = async {
                    match (review.action, confirm.answer) {
                        (Action::Batch(plan), None) => exec.execute(&ids, &plan).await,
                        (Action::Decision { project, key }, Some(answer)) =>
                            exec.answer(&ids[0], &project, &key, &answer).await,
                        _ => false,
                    }
                } => verified,
            };
            let mut batch = desk.batch.borrow_mut();
            batch.running.clear();
            batch.completed = Some(result);
        }));
        json_status(StatusCode::ACCEPTED, &json!({"started":true}))
    }
}

fn invalid() -> Response<ServerBody> {
    text_response(StatusCode::BAD_REQUEST, "invalid handoff selection")
}
fn stale() -> Response<ServerBody> {
    text_response(
        StatusCode::CONFLICT,
        "review current handoffs and dependencies",
    )
}
fn disabled() -> Response<ServerBody> {
    text_response(StatusCode::NOT_FOUND, "unknown route")
}
