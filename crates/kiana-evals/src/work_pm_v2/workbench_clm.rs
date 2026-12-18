//! Frozen contracts and bounded rolling notes for the Master PM's `workbench.md`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use kiana_ai::utils::estimate::estimate_text_tokens;

use super::PmV2FeatureGate;
use super::sub_pm::ParallelContractGate;
use kiana_session::work_d0::intent::GoalContract;
use kiana_session::work_d0::{Digest, WorkRevision, WorkUid};

use kiana_session::work_pm_v2::notes::{MAX_WORKBENCH_TOKENS, WorkbenchNotes};
pub use kiana_session::work_pm_v2::notes::{SubtaskState, ZoneBBudget, ZoneBItem};

/// The host supplies current authoritative inputs when freezing a workbench.
pub struct ZoneAInput<'a> {
    pub work: &'a WorkUid,
    pub objective: &'a str,
    pub goal: &'a GoalContract,
    pub hard_constraints: &'a [String],
    pub locked_facts: &'a BTreeMap<String, LockedFact>,
    pub decision_hashes: &'a BTreeMap<String, Digest>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedFact {
    pub statement: String,
    pub receipt: Digest,
}

#[derive(Debug, Clone)]
pub struct WorkbenchClm {
    zone_a: String,
    zone_a_hash: Digest,
    parallel_contract: Option<ParallelContractGate>,
    notes: WorkbenchNotes,
}

impl WorkbenchClm {
    /// Materialize Zone A once. A changed contract starts a new workbench.
    pub fn freeze(input: ZoneAInput<'_>, budget: ZoneBBudget) -> Result<Self, WorkbenchError> {
        Self::from_frozen_zone(render_zone_a(input), None, budget)
    }

    /// Include the same contract that will be used at dispatch and merge in the Zone A hash.
    pub fn freeze_with_parallel_contract(
        input: ZoneAInput<'_>,
        budget: ZoneBBudget,
        contract: ParallelContractGate,
    ) -> Result<Self, WorkbenchError> {
        let mut zone_a = render_zone_a(input);
        if let Some(symbols) = contract.frozen_symbol_entries() {
            zone_a.push_str("### Frozen symbol manifest\n");
            for (name, signature) in symbols {
                let _ = writeln!(zone_a, "- {name:?} · {signature:?}");
            }
        } else {
            zone_a.push_str("### Frozen executable contracts\n");
            for smoke_test in contract.executable_tests() {
                let _ = writeln!(zone_a, "- {:?}", smoke_test.command());
            }
        }
        zone_a.push('\n');
        Self::from_frozen_zone(zone_a, Some(contract), budget)
    }

    fn from_frozen_zone(
        zone_a: String,
        parallel_contract: Option<ParallelContractGate>,
        mut budget: ZoneBBudget,
    ) -> Result<Self, WorkbenchError> {
        let tokens = estimate_text_tokens(&zone_a);
        if tokens > MAX_WORKBENCH_TOKENS {
            return Err(WorkbenchError::ZoneAOverBudget { tokens });
        }
        budget.max_tokens = budget.max_tokens.min(MAX_WORKBENCH_TOKENS - tokens);
        Ok(Self {
            zone_a_hash: Digest::from_bytes(zone_a.as_bytes()),
            zone_a,
            parallel_contract,
            notes: WorkbenchNotes::new(budget),
        })
    }

    pub fn zone_a(&self) -> &str {
        &self.zone_a
    }

    pub fn zone_a_hash(&self) -> &Digest {
        &self.zone_a_hash
    }

    pub fn parallel_contract_gate(&self, mode: PmV2FeatureGate) -> Option<&ParallelContractGate> {
        self.parallel_contract
            .as_ref()
            .filter(|_| mode.sub_pm_enabled())
    }

    pub fn upsert_item(&mut self, id: impl Into<String>, item: ZoneBItem) -> bool {
        self.notes.upsert_item(id, item)
    }

    pub fn deprecate_item(&mut self, id: &str) -> bool {
        self.notes.deprecate_item(id)
    }

    pub fn evict_stale(&mut self, id: &str) -> bool {
        self.notes.evict_stale(id)
    }

    pub fn refute_item(&mut self, id: &str, receipt: Digest) -> bool {
        self.notes.refute_item(id, receipt)
    }

    pub fn render_zone_b(&self) -> String {
        self.notes.render_zone_b()
    }

    pub fn compile(
        &self,
        ledger_revision: WorkRevision,
        mode: PmV2FeatureGate,
    ) -> Result<CompiledWorkbench, WorkbenchError> {
        if !mode.workbench_enabled() {
            return Err(WorkbenchError::ModeDisabled);
        }
        let mut markdown = self.zone_a.clone();
        markdown.push_str(&self.render_zone_b());
        Ok(CompiledWorkbench {
            markdown,
            attestation: RequestAttestation {
                zone_a_hash: self.zone_a_hash.clone(),
                ledger_revision,
                mode,
            },
        })
    }

    pub fn verify_attestation(
        &self,
        attestation: &RequestAttestation,
        current_revision: WorkRevision,
        current_mode: PmV2FeatureGate,
    ) -> Result<(), AttestationError> {
        if !current_mode.workbench_enabled() || attestation.mode != current_mode {
            return Err(AttestationError::CompilationMode);
        }
        if attestation.ledger_revision != current_revision {
            return Err(AttestationError::LedgerRevision);
        }
        if attestation.zone_a_hash != self.zone_a_hash {
            return Err(AttestationError::ZoneAHash);
        }
        Ok(())
    }
}

/// A signature-free provenance record. The host rechecks it against current authoritative state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestAttestation {
    pub zone_a_hash: Digest,
    pub ledger_revision: WorkRevision,
    pub mode: PmV2FeatureGate,
}

#[derive(Debug, Clone)]
pub struct CompiledWorkbench {
    markdown: String,
    attestation: RequestAttestation,
}

impl CompiledWorkbench {
    pub fn markdown(&self) -> &str {
        &self.markdown
    }

    pub fn attestation(&self) -> &RequestAttestation {
        &self.attestation
    }

    /// Recheck the attestation and enter the host's dispatch callback with these exact bytes.
    pub fn with_attestation<T>(
        &self,
        current: &WorkbenchClm,
        current_revision: WorkRevision,
        current_mode: PmV2FeatureGate,
        dispatch: impl FnOnce(&str) -> T,
    ) -> Result<T, AttestationError> {
        current.verify_attestation(&self.attestation, current_revision, current_mode)?;
        Ok(dispatch(&self.markdown))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorkbenchError {
    #[error("immutable workbench exceeds its token budget: estimated {tokens}")]
    ZoneAOverBudget { tokens: u64 },
    #[error("workbench compilation requires M1WorkbenchClm mode")]
    ModeDisabled,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AttestationError {
    #[error("workbench attestation compilation mode is stale")]
    CompilationMode,
    #[error("workbench attestation ledger revision is stale")]
    LedgerRevision,
    #[error("workbench attestation immutable prefix hash is stale")]
    ZoneAHash,
}

fn render_zone_a(input: ZoneAInput<'_>) -> String {
    let mut text = format!(
        "# KIANA MASTER PM WORKBENCH\n\n## Zone A · Frozen contract and decisions\n\n\
         Work {:?} · intent revision {}\n",
        input.work.as_str(),
        input.goal.revision().0,
    );
    text.push_str("\n### Objective\n");
    push_verbatim(&mut text, input.objective);
    text.push_str("\n### Hard constraints\n");
    for (id, clause) in input.goal.clauses() {
        let _ = writeln!(text, "- Clause {:?}", id.as_str());
        push_verbatim(&mut text, &clause.text);
    }
    for constraint in input.hard_constraints {
        push_verbatim(&mut text, constraint);
    }
    text.push_str("\n### must_not\n");
    for (id, constraint) in input.goal.must_not() {
        let _ = writeln!(text, "- Clause {:?}", id.as_str());
        push_verbatim(&mut text, constraint.text());
    }
    text.push_str("\n### Locked facts\n");
    for (id, fact) in input.locked_facts {
        let _ = writeln!(text, "- {id:?} · receipt {}", fact.receipt);
        push_verbatim(&mut text, &fact.statement);
    }
    text.push_str("\n### Decision hashes\n");
    for (id, digest) in input.decision_hashes {
        let _ = writeln!(text, "- {id:?} · {digest}");
    }
    text.push('\n');
    text
}

fn push_verbatim(out: &mut String, text: &str) {
    // Use a fence that cannot close inside a contract clause. The original bytes remain intact.
    let mut longest = 0;
    let mut run = 0;
    for byte in text.bytes() {
        if byte == b'`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(3.max(longest + 1));
    let _ = writeln!(out, "{fence}\n{text}\n{fence}");
}
