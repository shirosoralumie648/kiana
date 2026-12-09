//! Versions Work context checkpoints and verifies their binding to transcript entries.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::json_string;

/// Current validation policy version for Work context checkpoints.
pub const WORK_CHECKPOINT_POLICY_VERSION: u32 = 3;
/// Current schema for replayed recovery state.
pub const RECOVERY_REPLAY_SCHEMA_VERSION: u32 = 1;

/// Identifies a transcript record by ID and digest of its original bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptEntryFact {
    pub entry_id: String,
    /// SHA-256 of the recorded entry bytes.
    pub content_digest: String,
}

impl TranscriptEntryFact {
    /// Binds an entry ID to a digest calculated from its persisted bytes.
    pub fn from_bytes(entry_id: String, bytes: &[u8]) -> Self {
        Self {
            entry_id,
            content_digest: sha256_hex(bytes),
        }
    }
}

/// The hash covers ordered entry records containing their IDs and content digests.
pub fn covered_entries_digest(entries: &[TranscriptEntryFact]) -> String {
    sha256_hex(json_string(entries).as_bytes())
}

/// Version-three Work checkpoint bound to a covered transcript prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkContextCheckpointV3 {
    pub work_uid: String,
    pub work_id: String,
    pub run_id: String,
    pub base_entry_id: String,
    pub covered_entry_ids: Vec<String>,
    pub covered_digest: String,
    pub summary: String,
    pub created_at_ms: u64,
    pub policy_version: u32,
    pub replay_schema_version: u32,
}

impl WorkContextCheckpointV3 {
    /// Verifies a checkpoint against the expected identity and available transcript evidence.
    pub fn validates(
        &self,
        work_uid: &str,
        work_id: &str,
        entries: &[TranscriptEntryFact],
    ) -> bool {
        self.validates_index(work_uid, work_id, &TranscriptIndex::new(entries))
    }

    pub(super) fn validates_index(
        &self,
        work_uid: &str,
        work_id: &str,
        index: &TranscriptIndex<'_>,
    ) -> bool {
        self.work_uid == work_uid
            && self.work_id == work_id
            && self.policy_version == WORK_CHECKPOINT_POLICY_VERSION
            && self.replay_schema_version == RECOVERY_REPLAY_SCHEMA_VERSION
            && self.covered_entry_ids.first() == Some(&self.base_entry_id)
            && index
                .covered(&self.covered_entry_ids)
                .is_some_and(|covered| self.covered_digest == covered_entries_digest(&covered))
    }

    /// Serializes this checkpoint in its current wire format.
    pub fn to_json_string(&self) -> String {
        json_string(self)
    }
}

pub(super) struct TranscriptIndex<'a> {
    entries: HashMap<&'a str, (usize, &'a TranscriptEntryFact)>,
    unique: bool,
}

impl<'a> TranscriptIndex<'a> {
    pub(super) fn new(entries: &'a [TranscriptEntryFact]) -> Self {
        let by_id: HashMap<_, _> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| (entry.entry_id.as_str(), (index, entry)))
            .collect();
        Self {
            unique: by_id.len() == entries.len(),
            entries: by_id,
        }
    }

    pub(super) fn covered(&self, ids: &[String]) -> Option<Vec<TranscriptEntryFact>> {
        if !self.unique || ids.is_empty() {
            return None;
        }
        let mut previous = None;
        let mut covered = Vec::with_capacity(ids.len());
        for id in ids {
            let &(position, entry) = self.entries.get(id.as_str())?;
            if previous.is_some_and(|last| position <= last) {
                return None;
            }
            previous = Some(position);
            covered.push(entry.clone());
        }
        Some(covered)
    }

    pub(super) fn position(&self, id: &str) -> usize {
        self.entries[id].0
    }
}

/// Persisted version-two checkpoint accepted as an older recovery input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkContextCheckpointV2 {
    pub covered_entry_ids: Vec<String>,
    pub summary: String,
}

/// Legacy checkpoint metadata available for display or diagnostic use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnboundCheckpointHint {
    pub checkpoint: WorkContextCheckpointV2,
    pub unbound: bool,
}

/// How the recovered Work context was selected and validated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "source")]
pub enum ContextSource {
    CheckpointV3 {
        checkpoint: WorkContextCheckpointV3,
    },
    ScopedTranscript {
        entry_ids: Vec<String>,
        v2_hint: Option<UnboundCheckpointHint>,
    },
}

/// Expected identities and digests used to validate a resumed Work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeBinding {
    pub profile_hash: String,
    pub tool_schema_hash: String,
    pub binary_version: Option<String>,
    pub contract_sha256: Option<String>,
}

/// A mismatch between the checkpoint binding and current recovery inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeDrift {
    ProfileHash,
    ToolSchemaHash,
    BinaryVersion,
    ContractSha256,
    MissingBinding,
}

/// Recorded and current binding values to compare before resuming.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeBindingCheck {
    pub recorded: ResumeBinding,
    pub current: ResumeBinding,
}

impl ResumeBindingCheck {
    /// Returns all detected differences between the recorded and current resume bindings.
    pub fn drift(&self) -> Vec<ResumeDrift> {
        use ResumeDrift::*;

        let mut drift = Vec::new();
        let recorded = &self.recorded;
        let current = &self.current;
        if recorded.profile_hash != current.profile_hash {
            drift.push(ProfileHash);
        }
        if recorded.tool_schema_hash != current.tool_schema_hash {
            drift.push(ToolSchemaHash);
        }
        if recorded.binary_version != current.binary_version {
            drift.push(BinaryVersion);
        }
        if recorded.contract_sha256 != current.contract_sha256 {
            drift.push(ContractSha256);
        }
        if [recorded, current].iter().any(|binding| {
            binding.profile_hash.is_empty()
                || binding.tool_schema_hash.is_empty()
                || [
                    binding.binary_version.as_deref(),
                    binding.contract_sha256.as_deref(),
                ]
                .into_iter()
                .flatten()
                .all(str::is_empty)
        }) {
            drift.push(MissingBinding);
        }
        drift
    }
}

/// Evidence explaining why a recorded recovery state cannot be replayed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreplayable {
    pub replay_schema_version: u32,
    pub missing_event_ids: Vec<String>,
}

/// Resolve a debug replay from recorded output only, in requested order.
pub fn debug_replay<'a, T>(
    replay_schema_version: u32,
    required: &[String],
    recorded: &'a HashMap<String, T>,
) -> Result<Vec<&'a T>, Unreplayable> {
    let missing_event_ids: Vec<_> = required
        .iter()
        .filter(|id| !recorded.contains_key(*id))
        .cloned()
        .collect();
    if replay_schema_version != RECOVERY_REPLAY_SCHEMA_VERSION || !missing_event_ids.is_empty() {
        return Err(Unreplayable {
            replay_schema_version,
            missing_event_ids,
        });
    }
    Ok(required.iter().map(|id| &recorded[id]).collect())
}

/// RFC 6234 SHA-256. Only the final one or two blocks need padding.
pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;

    #[rustfmt::skip]
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let (blocks, tail) = bytes.as_chunks::<64>();
    let mut padding = [0; 128];
    padding[..tail.len()].copy_from_slice(tail);
    padding[tail.len()] = 0x80;
    let end = if tail.len() < 56 { 64 } else { 128 };
    padding[end - 8..end].copy_from_slice(&(bytes.len() as u64).wrapping_mul(8).to_be_bytes());
    for block in blocks.iter().chain(padding[..end].as_chunks::<64>().0) {
        let mut words = [0u32; 64];
        for (word, chunk) in words.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let x = words[i - 15];
            let y = words[i - 2];
            let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
            let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
            words[i] = words[i - 16]
                .wrapping_add(s0)
                .wrapping_add(words[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for (word, k) in words.into_iter().zip(K) {
            let sum1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(sum1)
                .wrapping_add(choose)
                .wrapping_add(k)
                .wrapping_add(word);
            let sum0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let t2 = sum0.wrapping_add(majority);
            [a, b, c, d, e, f, g, h] = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
        }
        for (slot, word) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(word);
        }
    }
    state
        .iter()
        .fold(String::with_capacity(64), |mut hex, word| {
            write!(hex, "{word:08x}").expect("String writes are infallible");
            hex
        })
}
