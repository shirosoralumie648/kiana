//! Read-only hybrid recall over host-supplied memory and source fingerprints.

use std::collections::{BTreeMap, BTreeSet};

use kiana_json::js_object::stringify;
use serde::Serialize;
use serde_json::json;

pub const MAX_MEMO_EXPAND_TOKENS: usize = 800;
pub const MAX_INLINE_MEMO_NOTE_LINES: usize = 3;
pub const EVICTED_STALE_CLAIM: &str = "[EVICTED_STALE]";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoRetrievalSource {
    ConversationArchive,
    LongTermMemory,
    WorkLedger,
    ObservationTrust,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FactFreshness {
    Fresh,
    EvictedStale,
    Unverified,
}

/// Assigned by the host from the item's provenance and carried through recall verbatim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustLabel {
    MechanicalReceipt,
    TrustedUser,
    UntrustedExternal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemoPointer {
    pub pointer_id: String,
    pub what_is_inside: String,
    pub trigger_keywords: Vec<String>,
    pub expand_token_cost: usize,
}

impl MemoPointer {
    fn is_complete(&self) -> bool {
        !self.pointer_id.trim().is_empty()
            && !self.what_is_inside.trim().is_empty()
            && !self.trigger_keywords.is_empty()
            && self
                .trigger_keywords
                .iter()
                .all(|keyword| !keyword.trim().is_empty())
            && self.expand_token_cost > 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoFact {
    pub id: String,
    pub claim: String,
    /// The evidence location, such as `turn#108` or `src/foo.rs:12-35`.
    pub source: String,
    pub freshness: FactFreshness,
    pub trust_label: TrustLabel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkbenchDeltaProposal {
    pub section: String,
    pub op: String,
    pub id: String,
    pub content: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoResponse {
    pub inline_critical_notes: Vec<String>,
    pub structured_pointers: Vec<MemoPointer>,
    pub facts: Vec<MemoFact>,
    pub workbench_delta_proposals: Vec<WorkbenchDeltaProposal>,
}

impl MemoResponse {
    /// Render the stable snake-case wire contract with the recall boundaries enforced.
    pub fn to_json(&self) -> String {
        let notes: Vec<_> = self
            .inline_critical_notes
            .iter()
            .map(|note| inline_note_prefix(note))
            .collect();
        let pointers: Vec<_> = self
            .structured_pointers
            .iter()
            .filter(|pointer| pointer.is_complete())
            .collect();
        let facts: Vec<_> = self.facts.iter().map(MemoFact::wire_value).collect();
        let blocked_ids = blocked_proposal_ids(&self.facts);
        let proposals: Vec<_> = self
            .workbench_delta_proposals
            .iter()
            .filter(|proposal| !blocked_ids.contains(proposal.id.as_str()))
            .collect();
        stringify(&json!({
            "inline_critical_notes": notes,
            "structured_pointers": pointers,
            "facts": facts,
            "workbench_delta_proposals": proposals,
        }))
    }
}

/// Host-supplied original file fingerprint for a fact, looked up by fact ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoFileVersion {
    pub path: String,
    pub sha: String,
}

/// Builds a read-only response from records already retrieved by the host.
pub struct MemoAgent;

impl MemoAgent {
    /// The host supplies trusted inline notes, typed facts with provenance, and
    /// structured pointers for longer material. File hashes use the same
    /// representation in both maps. Missing hashes leave file facts unverified.
    pub fn recall(
        mut response: MemoResponse,
        fact_versions: &BTreeMap<String, MemoFileVersion>,
        current_file_shas: &BTreeMap<String, String>,
    ) -> MemoResponse {
        for note in &mut response.inline_critical_notes {
            let keep_bytes = inline_note_prefix(note).len();
            note.truncate(keep_bytes);
        }
        response
            .structured_pointers
            .retain(MemoPointer::is_complete);
        for fact in &mut response.facts {
            if let Some(version) = fact_versions.get(&fact.id) {
                fact.check_version(version, current_file_shas.get(&version.path));
            }
            if fact.freshness == FactFreshness::EvictedStale {
                fact.claim = EVICTED_STALE_CLAIM.into();
            }
        }
        let blocked_ids = blocked_proposal_ids(&response.facts);
        response
            .workbench_delta_proposals
            .retain(|proposal| !blocked_ids.contains(proposal.id.as_str()));
        response
    }

    /// Combine the host's retrieval batches in stable source order before checking freshness.
    pub fn recall_sources(
        sources: BTreeMap<MemoRetrievalSource, MemoResponse>,
        fact_versions: &BTreeMap<String, MemoFileVersion>,
        current_file_shas: &BTreeMap<String, String>,
    ) -> MemoResponse {
        let mut response = MemoResponse::default();
        for batch in sources.into_values() {
            response
                .inline_critical_notes
                .extend(batch.inline_critical_notes);
            response
                .structured_pointers
                .extend(batch.structured_pointers);
            response.facts.extend(batch.facts);
            response
                .workbench_delta_proposals
                .extend(batch.workbench_delta_proposals);
        }
        Self::recall(response, fact_versions, current_file_shas)
    }
}

impl MemoFact {
    fn check_version(&mut self, version: &MemoFileVersion, current_sha: Option<&String>) {
        if self.freshness == FactFreshness::EvictedStale {
            return;
        }
        self.freshness = match current_sha.filter(|sha| !sha.is_empty() && !version.sha.is_empty())
        {
            Some(sha) if *sha == version.sha => FactFreshness::Fresh,
            Some(_) => FactFreshness::EvictedStale,
            None => FactFreshness::Unverified,
        };
    }

    fn wire_value(&self) -> serde_json::Value {
        let claim = if self.freshness == FactFreshness::EvictedStale {
            EVICTED_STALE_CLAIM
        } else {
            &self.claim
        };
        json!({
            "id": self.id,
            "claim": claim,
            "source": self.source,
            "freshness": self.freshness,
            "trust_label": self.trust_label,
        })
    }
}

fn blocked_proposal_ids(facts: &[MemoFact]) -> BTreeSet<&str> {
    // A linked proposal must not reintroduce a stale claim or restate external
    // content in a field without a trust label.
    facts
        .iter()
        .filter(|fact| {
            fact.freshness == FactFreshness::EvictedStale
                || fact.trust_label == TrustLabel::UntrustedExternal
        })
        .map(|fact| fact.id.as_str())
        .collect()
}

fn inline_note_prefix(note: &str) -> &str {
    let mut line_breaks = 0;
    for (index, separator) in note.match_indices([
        '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
    ]) {
        if separator == "\n" && index > 0 && note.as_bytes()[index - 1] == b'\r' {
            continue;
        }
        line_breaks += 1;
        if line_breaks == MAX_INLINE_MEMO_NOTE_LINES {
            return &note[..index];
        }
    }
    note
}

/// Bound an expansion at a UTF-8 character boundary. Charging one token per
/// UTF-8 byte is conservative for byte-based tokenizers and covers unbroken
/// text, regardless of the pointer's estimated cost.
pub fn expand_pointer<'a>(
    pointer: &MemoPointer,
    raw_content: &'a str,
    max_tokens: usize,
) -> &'a str {
    if !pointer.is_complete() {
        return "";
    }
    let byte_budget = max_tokens.min(MAX_MEMO_EXPAND_TOKENS);
    &raw_content[..raw_content.floor_char_boundary(byte_budget)]
}
