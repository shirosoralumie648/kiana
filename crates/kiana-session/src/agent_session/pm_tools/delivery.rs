//! Only the host decides acceptance. The project PM can request that check
//! on an exact existing submission without spawning a second worker.

use super::*;
use crate::subagent::{RunId, WorkVerdict};

/// An omitted flag on an implementation with deterministic checks should not
/// leave the user waiting for a second request. Explicit drafts, resumable
/// tasks, sub-PMs and investigative roles keep their existing semantics.
pub(super) fn set_delivery_default(args: &mut Value) {
    let implementation = args
        .get("subagent_type")
        .is_none_or(|name| name == "general-purpose");
    if !implementation
        || args.get("final_submission").is_some()
        || args["resumable"] == true
        || args.get("sub_pm").is_some()
    {
        return;
    }
    let delivery = args["acceptance_criteria"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|criterion| {
            ["tests_passed:", "file_written:"].iter().any(|prefix| {
                criterion
                    .trim()
                    .strip_prefix(prefix)
                    .is_some_and(|value| !value.trim().is_empty())
            })
        });
    if delivery {
        args["final_submission"] = Value::Bool(true);
    }
}

impl AgentSession {
    /// A failed handoff is a correction to an existing contract. Do not let
    /// Home silently replace it with an easier anonymous Work. A new user
    /// request resets this guard, while the original ledger stays intact.
    pub(crate) fn check_pm_assignment(&self, target: Option<WorkId>) -> Result<(), String> {
        let turn = lock(&self.core.pm_inspection);
        if let Some(id) = turn.budget_pause {
            return Err(format!(
                "Work {} {}",
                id.0,
                crate::work_d0::control::management::WAIT
            ));
        }
        if let Some(denied) = turn
            .denied
            .iter()
            .find(|id| target.is_none_or(|t| t == **id))
        {
            return Err(format!(
                "Work {} needs a permission decision. Report the blocker to the user. Do not retry or open a replacement Work.",
                denied.0
            ));
        }
        if target.is_none() && !turn.corrections.is_empty() {
            return Err("A submission needs correction. Use its exact work_id and the original criteria. Do not create a replacement Work.".into());
        }
        Ok(())
    }

    /// Only a new user turn can resume delegation after an exhausted budget.
    pub(crate) fn pause_pm_budget(&self, id: WorkId) -> String {
        lock(&self.core.pm_inspection).budget_pause = Some(id);
        format!(
            "Work {} {} /work set-budget {} <turns> <tokens>",
            id.0,
            crate::work_d0::control::management::WAIT,
            id.0
        )
    }

    pub(crate) fn note_pm_delivery(&self, work: WorkId, failed: bool, denied: bool) {
        let mut turn = lock(&self.core.pm_inspection);
        if denied {
            turn.denied.insert(work);
        }
        if failed {
            turn.corrections.insert(work);
        } else {
            turn.corrections.remove(&work);
        }
    }
}

impl Core {
    pub(super) async fn verify_submission(
        self: &Arc<Self>,
        scope: &Scope,
        args: Value,
    ) -> Result<String, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Check {
            work_id: i64,
            run_id: String,
        }

        let Check { work_id, run_id } = serde_json::from_value(args).map_err(|e| e.to_string())?;
        let id = WorkId(work_id);
        if work_id <= 0 || run_id.trim().is_empty() || !self.is_allowed_tool("task") {
            return Err("Expected a submitted Work and its exact Run.".into());
        }
        if scope.id != Some(id) && !self.on_pm_home() {
            return Err("Select the submitted Work or return to PM Home first.".into());
        }
        let session = AgentSession {
            core: Arc::clone(self),
            resource_loader_id: self.resource_loader_id.ok_or("Session unavailable.")?,
        };
        let header = session
            .work_engine()
            .status(id)
            .await
            .map_err(|error| error.to_string())?;
        self.check_scope(scope)?;
        if !header.is_writable_by(&scope.owner)
            || scope
                .uid
                .as_deref()
                .is_some_and(|uid| uid != header.work_uid)
        {
            return Err("This submission belongs to a different Work owner.".into());
        }
        // verify_work_run rechecks submission, exact tip and durable revision
        // after the lookup. It never accepts criteria or a verdict from the PM.
        let decision = session.verify_work_run(id, &RunId::new(&run_id)).await?;
        session.note_pm_delivery(id, decision.verdict != WorkVerdict::Accepted, false);
        let text = format!(
            "Independent host verification for Work {work_id}, Run {run_id}: {}. {}",
            decision.verdict.as_str(),
            decision.reasons.join(" ")
        );
        match decision.verdict {
            WorkVerdict::Accepted => Ok(text),
            WorkVerdict::Unverified | WorkVerdict::Rejected => Err(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_implementation_checks_default_to_final() {
        let base = json!({"acceptance_criteria":["tests_passed:npm test"]});
        let mut delivery = base.clone();
        set_delivery_default(&mut delivery);
        assert_eq!(delivery["final_submission"], true);
        for patch in [
            json!({"final_submission":false}),
            json!({"subagent_type":"reviewer"}),
            json!({"subagent_type":"explore"}),
            json!({"resumable":true}),
            json!({"sub_pm":{"worker":"general-purpose"}}),
            json!({"acceptance_criteria":["file:price.py exists"]}),
        ] {
            let mut args = base.clone();
            args.as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            let original = args.clone();
            set_delivery_default(&mut args);
            assert_eq!(args, original);
        }
    }
}
