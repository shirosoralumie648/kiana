//! Opt-in evaluation entry: dispatch only the real read-only reviewer over
//! synthetic, caller-provided evidence. It never dispatches candidate workers.
use super::*;

/// A fixed synthetic candidate. IDs and hypotheses stay attached to candidates
/// across order and evidence permutations. Artifact values have the same shape
/// as the production review input and are never opened as paths.
#[derive(Debug, Clone)]
pub struct ReviewFixture {
    pub id: AgentId,
    pub hypothesis: String,
    pub falsification: String,
    pub receipt: Option<FleetReceipt>,
    pub output: Option<serde_json::Value>,
    pub artifacts: Vec<serde_json::Value>,
}

/// Bounded error classification. It never contains provider text, IDs or paths.
#[derive(Debug, serde::Serialize, thiserror::Error)]
#[error("review trial failed")]
pub struct ReviewTrialFailure {
    pub stage: &'static str,
    pub category: &'static str,
    pub worker_status: Option<AgentStatus>,
    pub token_band: &'static str,
    pub attempts_started: Option<u64>,
    pub attempts_blocked: Option<u64>,
    pub budget_admitted: Option<u64>,
    pub budget_declined: Option<u64>,
    pub transport_calls: Option<u64>,
    pub transport_blocked: Option<u64>,
    pub transport_outcome: Option<&'static str>,
    pub stop_reason: Option<&'static str>,
}

fn error_category(error: &WorkProjectError) -> &'static str {
    match error {
        WorkProjectError::Invalid(_) => "invalid",
        WorkProjectError::Blocked(_) => "blocked",
        WorkProjectError::Budget(_) => "budget",
        WorkProjectError::Charter(_) => "charter",
        WorkProjectError::Fleet(error) => match error {
            crate::fleet::FleetError::Permission(_) => "fleet_permission",
            crate::fleet::FleetError::Invalid(_) => "fleet_invalid",
            crate::fleet::FleetError::Executor(_) => "fleet_executor",
            crate::fleet::FleetError::Durability(_) => "fleet_durability",
            crate::fleet::FleetError::Isolation(_) => "fleet_isolation",
            crate::fleet::FleetError::Io(_) => "fleet_io",
            _ => "fleet_other",
        },
        WorkProjectError::Workflow(_) => "workflow",
        WorkProjectError::Storage(_) => "storage",
    }
}

fn failure_category(failure: &ReviewFailure) -> &'static str {
    if failure.stage == "reviewer_status" {
        "reviewer_noncompleted"
    } else {
        error_category(&failure.error)
    }
}

fn token_band(used: u64, limit: Option<u64>) -> &'static str {
    match (used, limit) {
        (0, _) => "zero_or_unreported",
        (_, None) => "limit_unavailable",
        (used, Some(limit)) if used > limit => "above_limit",
        _ => "within_limit",
    }
}

impl From<WorkProjectError> for ReviewTrialFailure {
    fn from(error: WorkProjectError) -> Self {
        Self {
            stage: "fixture",
            category: error_category(&error),
            worker_status: None,
            token_band: "unknown",
            attempts_started: None,
            attempts_blocked: None,
            budget_admitted: None,
            budget_declined: None,
            transport_calls: None,
            transport_blocked: None,
            transport_outcome: None,
            stop_reason: None,
        }
    }
}

impl ReviewTrialFailure {
    fn from_failure(failure: &ReviewFailure) -> Self {
        Self {
            stage: failure.stage,
            category: failure_category(failure),
            worker_status: None,
            token_band: "unknown",
            attempts_started: None,
            attempts_blocked: None,
            budget_admitted: None,
            budget_declined: None,
            transport_calls: None,
            transport_blocked: None,
            transport_outcome: None,
            stop_reason: None,
        }
    }
}

impl WorkProject {
    fn trial_failure(
        &self,
        failure: ReviewFailure,
        token_limit: Option<u64>,
    ) -> ReviewTrialFailure {
        let mut output = ReviewTrialFailure::from_failure(&failure);
        if let Some(id) = failure.reviewer {
            let fleet = self.fleet();
            if let Ok(agent) = fleet.inspect(id) {
                output.worker_status = Some(agent.status);
                output.token_band = token_band(agent.tokens, token_limit);
            }
            if let Some((
                started,
                blocked,
                admitted,
                declined,
                calls,
                transport_blocked,
                outcome,
                stop,
            )) = fleet.review_trial_diagnostics(id)
            {
                output.attempts_started = Some(started);
                output.attempts_blocked = Some(blocked);
                output.budget_admitted = Some(admitted);
                output.budget_declined = Some(declined);
                output.transport_calls = Some(calls);
                output.transport_blocked = Some(transport_blocked);
                output.transport_outcome = Some(outcome);
                output.stop_reason = Some(stop);
            }
        }
        output
    }
}

impl WorkProject {
    /// Reuses the production reviewer dispatch, prompt, decoder and validation.
    /// The caller must create a real, authorized Fleet and control its budget.
    #[doc(hidden)]
    pub async fn review_fixture(
        &self,
        fixtures: Vec<ReviewFixture>,
        reviewer: WorkPackage,
    ) -> Result<(AgentId, DecisionCard), ReviewTrialFailure> {
        let revision = self.dispatch_revision()?;
        if self.strategy() != WorkStrategy::UltraWork
            || reviewer.charter.base_template != "reviewer"
        {
            return Err(invalid("fixture requires Ultra-Work and a reviewer").into());
        }
        let mut ids = BTreeSet::new();
        let mut hypotheses = BTreeSet::new();
        if fixtures.len() < 2
            || fixtures.iter().any(|f| {
                !ids.insert(f.id)
                    || f.hypothesis.trim().is_empty()
                    || f.falsification.trim().is_empty()
                    || !hypotheses.insert(f.hypothesis.trim())
            })
        {
            return Err(invalid("fixture requires distinct candidates and hypotheses").into());
        }
        self.prepare_request(WorkActor::MasterPm, revision, &reviewer)?;
        let mut evidence = Vec::new();
        let mut explorations = Vec::new();
        for fixture in fixtures {
            let agent = AgentSnapshot {
                work_uid: None,
                agent_id: fixture.id,
                parent_id: None,
                role: "builder".into(),
                model: "synthetic-fixture".into(),
                effective_thinking: "off".into(),
                worktree: None,
                status: AgentStatus::Completed,
                current_tool: None,
                elapsed_ms: 0,
                tokens: 0,
                cost_usd: 0.0,
                needs_approval: false,
                agent_revision: 0,
            };
            evidence.push(json!({
                "agent_id": fixture.id.to_string(),
                "status": agent.status,
                "hypothesis": fixture.hypothesis,
                "falsification": fixture.falsification,
                "receipt": fixture.receipt,
                "reported_output": fixture.output,
                "artifact_evidence": fixture.artifacts,
            }));
            explorations.push(ExplorationEvidence {
                hypothesis: fixture.hypothesis,
                falsification: fixture.falsification,
                agent,
                receipt: fixture.receipt,
                output: fixture.output,
            });
        }
        let token_limit = reviewer.charter.overrides.max_tokens;
        self.review_candidates_detailed(reviewer, &evidence, &explorations)
            .await
            .map_err(|failure| self.trial_failure(failure, token_limit))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_trial_observed_token_band_is_not_a_cause_claim() {
        assert_eq!(token_band(0, Some(2048)), "zero_or_unreported");
        assert_eq!(token_band(2048, Some(2048)), "within_limit");
        assert_eq!(token_band(2049, Some(2048)), "above_limit");
        assert_eq!(token_band(10, None), "limit_unavailable");
    }

    #[test]
    fn review_trial_stage_reports_only_fixed_categories() {
        for stage in [
            "dispatch",
            "collect",
            "reviewer_status",
            "decision_decode",
            "decision_validate",
        ] {
            let failure = ReviewFailure::new(
                WorkProjectError::Invalid("PRIVATE-CANARY".into()),
                stage,
                None,
            );
            let report = ReviewTrialFailure::from_failure(&failure);
            let encoded = kiana_json::stringify_native(&serde_json::to_value(&report).unwrap());
            assert_eq!(report.stage, stage);
            assert!(!encoded.contains("PRIVATE-CANARY"));
        }
    }

    #[test]
    fn review_trial_failure_never_serializes_error_text() {
        let failure =
            ReviewTrialFailure::from(WorkProjectError::Invalid("SENSITIVE-CANARY".into()));
        let value = serde_json::to_value(&failure).unwrap();
        let encoded = kiana_json::stringify_native(&value);
        assert!(!encoded.contains("SENSITIVE-CANARY"));
        assert_eq!(value["stage"], "fixture");
        assert_eq!(value["category"], "invalid");
        assert!(value["transport_calls"].is_null());
        assert_eq!(failure.to_string(), "review trial failed");
    }
}
