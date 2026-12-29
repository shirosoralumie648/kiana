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

impl WorkProject {
    /// Reuses the production reviewer dispatch, prompt, decoder and validation.
    /// The caller must create a real, authorized Fleet and control its budget.
    #[doc(hidden)]
    pub async fn review_fixture(
        &self,
        fixtures: Vec<ReviewFixture>,
        reviewer: WorkPackage,
    ) -> Result<(AgentId, DecisionCard), WorkProjectError> {
        let revision = self.dispatch_revision()?;
        if self.strategy() != WorkStrategy::UltraWork
            || reviewer.charter.base_template != "reviewer"
        {
            return Err(invalid("fixture requires Ultra-Work and a reviewer"));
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
            return Err(invalid(
                "fixture requires distinct candidates and hypotheses",
            ));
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
        self.review_candidates(reviewer, &evidence, &explorations)
            .await
    }
}
