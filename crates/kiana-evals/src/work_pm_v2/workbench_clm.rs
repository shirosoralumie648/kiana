//! Frozen contracts and bounded rolling notes for the Master PM's `workbench.md`.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;

use kiana_ai::utils::estimate::estimate_text_tokens;

use super::PmV2FeatureGate;
use super::sub_pm::ParallelContractGate;
use kiana_session::work_d0::intent::GoalContract;
use kiana_session::work_d0::{Digest, WorkRevision, WorkUid};

const MAX_WORKBENCH_TOKENS: u64 = 10_000;
const ZONE_B_HEADER: &str = "## Zone B · Rolling workbench\n";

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

/// Unicode scalar count and Kiana's model-independent token estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoneBBudget {
    pub max_chars: usize,
    pub max_tokens: u64,
}

impl Default for ZoneBBudget {
    fn default() -> Self {
        Self {
            max_chars: 25_000,
            max_tokens: 7_000,
        }
    }
}

impl ZoneBBudget {
    fn fits(self, cost: TextCost) -> bool {
        cost.chars <= self.max_chars && cost.tokens <= self.max_tokens
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtaskState {
    Pending,
    Running,
    Blocked,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZoneBItem {
    Subtask {
        state: SubtaskState,
        summary: String,
    },
    Artifact {
        pointer: String,
    },
    Finding {
        summary: String,
        falsification: String,
    },
    Observation {
        summary: String,
        receipt: Digest,
    },
}

impl ZoneBItem {
    fn to_row(&self, max_input_bytes: usize) -> Option<(Section, String)> {
        let valid = |text: &str| text.len() <= max_input_bytes && !text.trim().is_empty();
        match self {
            Self::Subtask { state, summary } if valid(summary) => {
                Some((Section::Subtasks, format!("[{state:?}] {summary:?}")))
            }
            Self::Artifact { pointer } if valid(pointer) => {
                Some((Section::Artifacts, format!("{pointer:?}")))
            }
            Self::Finding {
                summary,
                falsification,
            } if valid(summary) && valid(falsification) => Some((
                Section::Hypotheses,
                format!("[HYPOTHESIS] {summary:?} · falsify if {falsification:?}"),
            )),
            Self::Observation { summary, receipt } if valid(summary) && valid_receipt(receipt) => {
                Some((
                    Section::Observations,
                    format!("[OBSERVED] {summary:?} · receipt {receipt}"),
                ))
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Subtasks,
    Artifacts,
    Observations,
    Hypotheses,
    Retired,
}

impl Section {
    const ORDER: [Self; 5] = [
        Self::Subtasks,
        Self::Artifacts,
        Self::Observations,
        Self::Hypotheses,
        Self::Retired,
    ];

    fn heading(self) -> &'static str {
        match self {
            Self::Subtasks => "\n### Subtasks\n",
            Self::Artifacts => "\n### Artifact pointers\n",
            Self::Observations => "\n### Observations\n",
            Self::Hypotheses => "\n### Findings to verify\n",
            Self::Retired => "\n### Retired evidence\n",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TextCost {
    chars: usize,
    tokens: u64,
}

impl TextCost {
    fn of(text: &str) -> Self {
        Self {
            chars: text.chars().count(),
            tokens: estimate_text_tokens(text),
        }
    }

    fn add(&mut self, other: Self) {
        self.chars += other.chars;
        self.tokens += other.tokens;
    }

    fn subtract(&mut self, other: Self) {
        self.chars -= other.chars;
        self.tokens -= other.tokens;
    }
}

#[derive(Debug, Clone)]
struct RollingItem {
    id: String,
    section: Section,
    row: String,
    cost: TextCost,
}

#[derive(Debug, Clone)]
pub struct WorkbenchClm {
    zone_a: String,
    zone_a_hash: Digest,
    parallel_contract: Option<ParallelContractGate>,
    budget: ZoneBBudget,
    items: VecDeque<RollingItem>,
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
            budget,
            items: VecDeque::new(),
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

    /// Remove the least recently upserted items as needed. A row that cannot fit by itself
    /// is rejected without disturbing the existing workbench.
    pub fn upsert_item(&mut self, id: impl Into<String>, item: ZoneBItem) -> bool {
        let id = id.into();
        // Reject oversized inputs before allocating an escaped Markdown row.
        let max_input_bytes = self
            .budget
            .max_chars
            .min(self.budget.max_tokens.saturating_mul(4) as usize)
            .saturating_mul(4);
        if id.len() > max_input_bytes || id.trim().is_empty() {
            return false;
        }
        let Some((section, body)) = item.to_row(max_input_bytes) else {
            return false;
        };
        self.insert(id, section, &body)
    }

    pub fn deprecate_item(&mut self, id: &str) -> bool {
        let previous = self.items.len();
        self.items.retain(|item| item.id != id);
        self.items.len() != previous
    }

    /// Once the host reports drift, remove the observed text before retaining its marker.
    pub fn evict_stale(&mut self, id: &str) -> bool {
        self.retire(id, Section::Observations, "[EVICTED_STALE]")
    }

    /// Replace a hypothesis with a receipt from the independent verifier.
    pub fn refute_item(&mut self, id: &str, receipt: Digest) -> bool {
        if !valid_receipt(&receipt) {
            return false;
        }
        self.retire(
            id,
            Section::Hypotheses,
            &format!("[VERIFIER_REFUTATION] receipt {receipt}"),
        )
    }

    pub fn render_zone_b(&self) -> String {
        let mut text = String::new();
        if !self.budget.fits(TextCost::of(ZONE_B_HEADER)) {
            return text;
        }
        text.push_str(ZONE_B_HEADER);
        for section in Section::ORDER {
            let mut rows = self.items.iter().filter(|item| item.section == section);
            if let Some(first) = rows.next() {
                text.push_str(section.heading());
                text.push_str(&first.row);
                for item in rows {
                    text.push_str(&item.row);
                }
            }
        }
        text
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

    fn retire(&mut self, id: &str, section: Section, marker: &str) -> bool {
        if !self
            .items
            .iter()
            .any(|item| item.id == id && item.section == section)
        {
            return false;
        }
        self.deprecate_item(id);
        self.insert(id.to_owned(), Section::Retired, marker);
        true
    }

    fn insert(&mut self, id: String, section: Section, body: &str) -> bool {
        let row = format!("- {id:?} {body}\n");
        let cost = TextCost::of(&row);
        let mut standalone = TextCost::of(ZONE_B_HEADER);
        standalone.add(TextCost::of(section.heading()));
        standalone.add(cost);
        if !self.budget.fits(standalone) {
            return false;
        }
        self.deprecate_item(&id);
        self.items.push_back(RollingItem {
            id,
            section,
            row,
            cost,
        });
        self.prune();
        true
    }

    fn prune(&mut self) {
        let mut total = TextCost::of(ZONE_B_HEADER);
        let mut counts = [0; Section::ORDER.len()];
        for item in &self.items {
            let count = &mut counts[item.section as usize];
            if *count == 0 {
                total.add(TextCost::of(item.section.heading()));
            }
            *count += 1;
            total.add(item.cost);
        }
        // Summing each component's rounded estimate conservatively bounds the full render.
        while !self.budget.fits(total) {
            let Some(item) = self.items.pop_front() else {
                break;
            };
            let count = &mut counts[item.section as usize];
            *count -= 1;
            if *count == 0 {
                total.subtract(TextCost::of(item.section.heading()));
            }
            total.subtract(item.cost);
        }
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

fn valid_receipt(receipt: &Digest) -> bool {
    let text = receipt.as_str();
    text.len() == 64 && Digest::parse(text).is_ok()
}
