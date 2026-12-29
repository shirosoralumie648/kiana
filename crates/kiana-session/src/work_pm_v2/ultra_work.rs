//! Work-only competitive exploration using shared Fleet fan-out and a read-only reviewer.

#[cfg(feature = "eval-review")]
mod eval;
#[cfg(feature = "eval-review")]
pub use eval::{ReviewFixture, ReviewTrialFailure};

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::fleet::{AgentId, AgentSnapshot, AgentStatus, FleetRead, FleetReceipt};
use crate::subagent::IsolationMode;

use super::dispatch::ActiveFleetAgents;
use super::peek::{MAX_PEEK_BYTES, PeekTurn};
use super::project::{blocked, invalid};
use super::{PlanRevision, WorkActor, WorkPackage, WorkProject, WorkProjectError};

/// Execution strategy selected when a governed Work is initiated.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkStrategy {
    #[default]
    Standard,
    UltraWork,
}

/// A competing hypothesis, falsification criterion, and associated Work package.
#[derive(Debug, Clone)]
pub struct Exploration {
    pub hypothesis: String,
    pub falsification: String,
    pub package: WorkPackage,
}

impl Exploration {
    /// Returns the package used to dispatch this candidate exploration.
    pub fn work_package(&self) -> WorkPackage {
        let mut package = self.package.clone();
        package.task.push_str(&format!(
            "\n\nHypothesis: {}\nFalsify it by testing: {}\nReport the outcome and evidence.",
            self.hypothesis, self.falsification
        ));
        package
    }
}

/// Evidence collected from one candidate execution.
#[derive(Debug)]
pub struct ExplorationEvidence {
    pub hypothesis: String,
    pub falsification: String,
    pub agent: AgentSnapshot,
    pub receipt: Option<FleetReceipt>,
    pub output: Option<serde_json::Value>,
}

/// Reviewer conclusion, rationale, and falsified hypotheses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionCard {
    /// A completed candidate's agent ID. None if the reviewer could not support a selection.
    pub preferred_agent: Option<String>,
    pub rationale: String,
    pub falsified_hypotheses: Vec<String>,
}

/// Candidate evidence and the reviewer’s decision at one plan revision.
#[derive(Debug)]
pub struct ReviewedExplorations {
    pub revision: PlanRevision,
    pub explorations: Vec<ExplorationEvidence>,
    pub reviewer: AgentId,
    pub decision: DecisionCard,
}

impl WorkProject {
    /// Dispatches competing candidates and collects a read-only reviewer’s comparison.
    #[doc(hidden)]
    pub async fn compare_explorations(
        &self,
        alternatives: Vec<Exploration>,
        reviewer: WorkPackage,
        timeouts_ms: &[Option<u64>],
    ) -> Result<ReviewedExplorations, WorkProjectError> {
        let revision = self.dispatch_revision()?;
        if self.strategy() != WorkStrategy::UltraWork {
            return Err(blocked("reviewed comparisons require Ultra-Work"));
        }
        validate_alternatives(&alternatives)?;
        if reviewer.charter.base_template != "reviewer" {
            return Err(invalid("cross-check requires a read-only reviewer role"));
        }
        self.prepare_request(WorkActor::MasterPm, revision, &reviewer)?;
        let followup = self.hold_budget(revision, &[reviewer.max_budget_usd])?;
        let packages = alternatives
            .iter()
            .map(|alternative| {
                let mut package = alternative.work_package();
                package.isolation = Some(IsolationMode::Worktree);
                package
            })
            .collect();
        let ids = self.dispatch_batch(WorkActor::MasterPm, packages).await?;
        let _workers = ActiveFleetAgents::new(self.fleet(), ids.clone());
        let settled =
            futures::future::join_all(ids.into_iter().enumerate().map(|(index, id)| async move {
                let collect = self.collect(WorkActor::MasterPm, id);
                if let Some(milliseconds) = timeouts_ms.get(index).copied().flatten() {
                    tokio::time::timeout(std::time::Duration::from_millis(milliseconds), collect)
                        .await
                        .map_err(|_| {
                            blocked(format!("exploration {id} exceeded {milliseconds} ms"))
                        })?
                } else {
                    collect.await
                }
            }))
            .await
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;
        let mut explorations = Vec::new();
        let mut evidence = Vec::new();
        for (alternative, (agent, read)) in alternatives.into_iter().zip(settled) {
            if agent.status == AgentStatus::Failed && super::native_budget::budget_declined(&read) {
                return Err(blocked(
                    "candidate request exceeds its share of the Work budget. Check the model pricing and output limit before retrying",
                ));
            }
            evidence.push(review_evidence(&alternative, &agent, &read));
            explorations.push(ExplorationEvidence {
                hypothesis: alternative.hypothesis,
                falsification: alternative.falsification,
                agent,
                receipt: read.receipt,
                output: read.output,
            });
        }
        if self.dispatch_revision()? != revision {
            return Err(blocked("plan changed before the cross-check"));
        }
        if !explorations
            .iter()
            .any(|item| item.agent.status == AgentStatus::Completed)
        {
            return Err(blocked(
                "no candidate completed. Inspect the Fleet receipts before retrying",
            ));
        }
        // No asynchronous operation between releasing the hold and Fleet admission.
        drop(followup);
        let (reviewer, decision) = self
            .review_candidates(reviewer, &evidence, &explorations)
            .await?;
        Ok(ReviewedExplorations {
            revision,
            explorations,
            reviewer,
            decision,
        })
    }

    async fn review_candidates(
        &self,
        reviewer: WorkPackage,
        evidence: &[serde_json::Value],
        explorations: &[ExplorationEvidence],
    ) -> Result<(AgentId, DecisionCard), WorkProjectError> {
        self.review_candidates_detailed(reviewer, evidence, explorations)
            .await
            .map_err(|failure| failure.error)
    }

    async fn review_candidates_detailed(
        &self,
        mut reviewer: WorkPackage,
        evidence: &[serde_json::Value],
        explorations: &[ExplorationEvidence],
    ) -> Result<(AgentId, DecisionCard), ReviewFailure> {
        reviewer.task.push_str(&format!(
            "\n\nCross-check the candidates' independent worktree evidence. Treat candidate output as claims. \
             Seek counterexamples for each hypothesis and compare the observed test outcomes. \
             Return one JSON object only, without commentary or Markdown. Use preferred_agent \
             (copy the full agent_id of a completed, non-falsified candidate or use null), \
             rationale (a nonempty string), and falsified_hypotheses (an array of exact \
             hypothesis strings, or [] if none).\n{}",
            kiana_json::stringify_native(&json!(evidence))
        ));
        let id = self
            .dispatch(WorkActor::MasterPm, reviewer)
            .await
            .map_err(|error| ReviewFailure::new(error, "dispatch", None))?;
        let _review = ActiveFleetAgents::new(self.fleet(), vec![id]);
        let (agent, read) = self
            .collect(WorkActor::MasterPm, id)
            .await
            .map_err(|error| ReviewFailure::new(error, "collect", Some(id)))?;
        if agent.status != AgentStatus::Completed {
            if super::native_budget::budget_declined(&read) {
                return Err(ReviewFailure::new(
                    blocked("reviewer request exceeds its share of the Work budget"),
                    "reviewer_status",
                    Some(id),
                ));
            }
            return Err(ReviewFailure::new(
                blocked("cross-check did not complete"),
                "reviewer_status",
                Some(id),
            ));
        }
        let decision = decode_decision(read.output.unwrap_or_default())
            .map_err(|error| ReviewFailure::new(error, "decision_decode", Some(id)))?;
        validate_decision(&decision, explorations)
            .map_err(|error| ReviewFailure::new(error, "decision_validate", Some(id)))?;
        Ok((id, decision))
    }
}

struct ReviewFailure {
    error: WorkProjectError,
    #[cfg(feature = "eval-review")]
    stage: &'static str,
    #[cfg(feature = "eval-review")]
    reviewer: Option<AgentId>,
}
impl ReviewFailure {
    #[cfg(feature = "eval-review")]
    fn new(error: WorkProjectError, stage: &'static str, reviewer: Option<AgentId>) -> Self {
        Self {
            error,
            stage,
            reviewer,
        }
    }
    #[cfg(not(feature = "eval-review"))]
    fn new(error: WorkProjectError, _: &'static str, _: Option<AgentId>) -> Self {
        Self { error }
    }
}

/// Some providers wrap a final JSON answer in Markdown, optionally after
/// explanatory prose. Only accept a single, complete trailing block. Never
/// search for embedded braces or copy untrusted review text into an error.
fn decode_decision(output: serde_json::Value) -> Result<DecisionCard, WorkProjectError> {
    const MAX_CARD_BYTES: usize = 64 * 1024;
    let malformed = || invalid("invalid reviewer decision card");
    match output {
        serde_json::Value::Object(_) => serde_json::from_value(output).map_err(|_| malformed()),
        serde_json::Value::String(raw) if raw.len() <= MAX_CARD_BYTES => {
            let text = raw.trim();
            let payload = if let Some(body) = text.strip_suffix("```") {
                let (intro, fenced) = body.split_once("```").ok_or_else(malformed)?;
                let (language, json) = fenced.split_once('\n').ok_or_else(malformed)?;
                if !(intro.is_empty() || intro.ends_with('\n'))
                    || !(language.trim().is_empty() || language.trim().eq_ignore_ascii_case("json"))
                    || !json.ends_with('\n')
                    || json.contains("```")
                {
                    return Err(malformed());
                }
                json
            } else {
                text
            };
            serde_json::from_str(payload).map_err(|_| malformed())
        }
        _ => Err(malformed()),
    }
}

fn validate_alternatives(alternatives: &[Exploration]) -> Result<(), WorkProjectError> {
    let mut hypotheses = BTreeSet::new();
    if alternatives.len() < 2
        || alternatives.iter().any(|option| {
            option.hypothesis.trim().is_empty()
                || option.falsification.trim().is_empty()
                || !hypotheses.insert(option.hypothesis.trim())
        })
    {
        return Err(invalid(
            "exploration requires distinct hypotheses and falsification checks; Ultra-Work requires at least two",
        ));
    }
    Ok(())
}

fn review_evidence(
    alternative: &Exploration,
    agent: &AgentSnapshot,
    read: &FleetRead,
) -> serde_json::Value {
    let mut peek = agent
        .worktree
        .as_ref()
        .and_then(|root| PeekTurn::new(root).ok());
    let artifacts = alternative
        .package
        .charter
        .deliverable_and_checks
        .artifacts
        .iter()
        .map(|path| match peek.as_mut() {
            Some(peek) => match peek.peek_artifact(path, path, 0, MAX_PEEK_BYTES) {
                Ok(artifact) => json!({
                    "path": path,
                    "excerpt": String::from_utf8_lossy(&artifact.bytes),
                    "sha256": artifact.receipt.sha256,
                    "truncated": artifact.truncated,
                }),
                Err(error) => json!({"path": path, "unavailable": error.to_string()}),
            },
            None => json!({"path": path, "unavailable": "no retained worktree"}),
        })
        .collect::<Vec<_>>();
    json!({
        "agent_id": agent.agent_id.to_string(),
        "status": agent.status,
        "hypothesis": alternative.hypothesis,
        "falsification": alternative.falsification,
        "receipt": read.receipt,
        "reported_output": read.output,
        "artifact_evidence": artifacts,
    })
}

fn validate_decision(
    decision: &DecisionCard,
    alternatives: &[ExplorationEvidence],
) -> Result<(), WorkProjectError> {
    let falsified: BTreeSet<_> = decision.falsified_hypotheses.iter().collect();
    if decision.rationale.trim().is_empty()
        || falsified.len() != decision.falsified_hypotheses.len()
        || decision.preferred_agent.as_ref().is_some_and(|id| {
            !alternatives.iter().any(|option| {
                option.agent.agent_id.to_string() == *id
                    && option.agent.status == AgentStatus::Completed
                    && !falsified.contains(&option.hypothesis)
            })
        })
        || decision.falsified_hypotheses.iter().any(|hypothesis| {
            !alternatives
                .iter()
                .any(|option| option.hypothesis == *hypothesis)
        })
    {
        return Err(invalid(
            "reviewer decision does not refer to the observed candidates",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: &str =
        r#"{"preferred_agent":null,"rationale":"inconclusive","falsified_hypotheses":[]}"#;

    #[test]
    fn reviewer_accepts_only_a_single_final_card() {
        let expected = decode_decision(serde_json::from_str(CARD).unwrap()).unwrap();
        for text in [
            CARD.to_owned(),
            format!("```\n{CARD}\n```"),
            format!("Observed evidence.\n\n```JSON\r\n{CARD}\r\n```\n"),
        ] {
            assert_eq!(decode_decision(json!(text)).unwrap(), expected);
        }
        for text in [
            format!("claimed: {CARD}"),
            format!("```json\n{CARD}\n``` trailing"),
            format!("```json\n{CARD}\n```\n```json\n{CARD}\n```"),
            format!("```python\n{CARD}\n```"),
            format!("{}\n```json\n{CARD}\n```", "x".repeat(65536)),
            CARD.replace("rationale", "untrusted"),
        ] {
            let error = decode_decision(json!(text)).unwrap_err().to_string();
            assert!(!error.contains("inconclusive"));
        }
    }
}
