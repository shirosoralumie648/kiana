//! Bounded, incrementally edited workbench notes. Both the live PM and the
//! evaluation harness use this renderer. No edit can change the ledger prefix.

use crate::work_d0::Digest;
use kiana_ai::utils::estimate::estimate_text_tokens;
use std::collections::VecDeque;

pub const MAX_WORKBENCH_TOKENS: u64 = 10_000;
const ZONE_B_HEADER: &str = "## Zone B · Rolling workbench\n";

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
pub struct WorkbenchNotes {
    budget: ZoneBBudget,
    items: VecDeque<RollingItem>,
}

impl WorkbenchNotes {
    pub fn new(budget: ZoneBBudget) -> Self {
        Self {
            budget,
            items: VecDeque::new(),
        }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.items
            .iter()
            .any(|item| item.id == id && item.section != Section::Retired)
    }

    /// Replay a durable retirement without reviving the old hypothesis text.
    pub(crate) fn mark_refuted(&mut self, id: &str, receipt: Digest) -> bool {
        valid_receipt(&receipt)
            && self.insert(
                id.to_owned(),
                Section::Retired,
                &format!("[VERIFIER_REFUTATION] receipt {receipt}"),
            )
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

fn valid_receipt(receipt: &Digest) -> bool {
    let text = receipt.as_str();
    text.len() == 64 && Digest::parse(text).is_ok()
}
